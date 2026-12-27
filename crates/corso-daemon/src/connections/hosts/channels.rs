//! Clients that another daemon brings over its one connection. Each has a channel, which this daemon serves like a
//! connection of its own.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use axum::Error;
use axum::body::Bytes;
use axum::extract::ws::Message;
use corso_protocol::{
    ClientFrame, HostsLinkAck, HostsLinkOpenRequest, HostsLinkOpenResponse,
    HostsLinkOpenResponsePayload, HostsRouteCloseRequest, HostsRouteFrame, HostsRouteFramePayload,
    SessionOutboundMessage, decode, encode,
};
use futures_util::future::BoxFuture;
use futures_util::task::AtomicWaker;
use futures_util::{Sink, Stream, sink};
use serde_json::{Map, Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use uuid::Uuid;

use super::frames::{self, Passed};
use super::{Fault, closed, hashed};
use crate::connections::outbox::Outbox;
use crate::connections::server_info::session;
use crate::connections::sessions::Proof;
use crate::connections::wire;
use crate::connections::{CutOff, Daemon, Origin, Via, marks, serve};

/// How many channels one connection can have.
const MOST: usize = 128;
/// How much may be on its way to the client behind a channel, in bytes and in messages.
const WINDOW: usize = 32 * 1024 * 1024;
const MESSAGES: usize = 4096;
/// How many bytes of all channels may wait for the connection. More would count as a client that is too slow.
const ROOM: usize = 48 * 1024 * 1024;

pub struct Channels(Arc<Shared>);

struct Shared {
    all: Mutex<HashMap<String, Channel>>,
    outbox: Outbox,
    room: Arc<Semaphore>,
}

struct Channel {
    /// The other daemon's name for it.
    name: String,
    /// The channel ends when this is dropped.
    feed: mpsc::UnboundedSender<Message>,
    greeted: bool,
    window: Option<Arc<Window>>,
    turns: Arc<Turns>,
}

/// Keeps the messages of all channels and of the connection itself in the order in which they came. A channel gets its
/// turn for each message, and the connection goes on when the channel has done all that it can do without waiting.
#[derive(Default)]
struct Turns {
    asked: AtomicU64,
    channel: AtomicWaker,
    done: watch::Sender<u64>,
}

impl Turns {
    /// Returns when the channel had its turn, or when it is over.
    async fn give(self: Arc<Self>) {
        let turn = self.asked.fetch_add(1, Ordering::AcqRel) + 1;
        let mut done = self.done.subscribe();
        self.channel.wake();
        // The sender is here, so this always works.
        let _ = done.wait_for(|done| *done >= turn).await;
    }

    /// Works for the channel. Nobody waits for it once it is over.
    async fn take(&self, work: impl Future<Output = ()>) {
        let _over = Over(self);
        let mut work = std::pin::pin!(work);
        std::future::poll_fn(|context| {
            self.channel.register(context.waker());
            let turn = self.asked.load(Ordering::Acquire);
            let worked = work.as_mut().poll(context);
            self.done.send_replace(turn);
            worked
        })
        .await;
    }
}

/// Also when a channel ends in a panic.
struct Over<'a>(&'a Turns);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.done.send_replace(u64::MAX);
    }
}

/// What the client behind the other daemon did not take yet.
struct Window {
    bytes: Arc<Semaphore>,
    messages: Arc<Semaphore>,
    /// By their numbers.
    going: Mutex<HashMap<i64, Going>>,
}

/// A message on its way to the client.
struct Going {
    _message: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
    /// Dropped once it is there.
    _there: oneshot::Sender<()>,
}

/// Ends one channel.
#[derive(Clone)]
pub struct End {
    shared: Arc<Shared>,
    id: String,
}

impl End {
    /// Tells the other daemon why, unless the channel ended already.
    pub async fn now(&self, code: u16, reason: &str) {
        if self.shared.all().remove(&self.id).is_none() {
            return;
        }
        let code = match code {
            1009 => "resource_limit",
            1008 => "permission_denied",
            _ => "host_offline",
        };
        let closed = closed(&self.id, Fault::new(code, reason));
        self.shared.outbox.send(closed).await;
    }

    pub async fn is_full(&self) {
        self.now(1009, "Host channel output limit reached").await;
    }
}

impl Channels {
    pub fn new(outbox: Outbox) -> Self {
        Self(Arc::new(Shared {
            all: Mutex::default(),
            outbox,
            room: Arc::new(Semaphore::new(ROOM)),
        }))
    }

    pub fn has(&self, request: &HostsRouteCloseRequest) -> bool {
        let all = self.0.all();
        let by_id = request
            .route_id
            .as_ref()
            .is_some_and(|id| all.contains_key(id));
        let named = |name: &String| all.values().any(|channel| channel.name == *name);
        by_id || request.scope_id.as_ref().is_some_and(named)
    }

    pub async fn open(
        &self,
        daemon: &Arc<Daemon>,
        request: HostsLinkOpenRequest,
    ) -> Result<(), Fault> {
        let outbox = &self.0.outbox;
        if outbox.session.is_routed() {
            let error = "Connected hosts support one hop";
            return Err(Fault::new("unsupported_capability", error));
        }
        let counts = request.flow_control == Some(true);
        let window = counts.then(|| Arc::new(Window::new()));
        let (feed, comes) = mpsc::unbounded_channel();
        let turns = Arc::new(Turns::default());
        let id = Uuid::new_v4().to_string();
        {
            let mut all = self.0.all();
            if all.len() >= MOST {
                return Err(Fault::new("resource_limit", "Too many host channels"));
            }
            let channel = Channel {
                name: request.channel_id,
                feed,
                greeted: false,
                window: window.clone(),
                turns: Arc::clone(&turns),
            };
            all.insert(id.clone(), channel);
        }
        daemon.sessions.brings_others(&outbox.session);
        let end = End {
            shared: Arc::clone(&self.0),
            id: id.clone(),
        };
        let (visit, _) = outbox.session.seen();
        let via = Via {
            session: outbox.session.id.clone(),
            most: visit.rights,
            end: end.clone(),
        };
        let socket = ChannelSocket::new(comes, end, window);
        let work = attend(Arc::clone(daemon), socket, via, visit.proof);
        tokio::spawn(async move { turns.take(work).await });
        let answer = HostsLinkOpenResponse {
            r#type: Default::default(),
            payload: HostsLinkOpenResponsePayload {
                request_id: request.request_id,
                route_id: id,
                flow_control: counts.then_some(true),
            },
        };
        let answer = SessionOutboundMessage::HostsLinkOpenResponse(Box::new(answer));
        outbox.send(answer).await;
        Ok(())
    }

    /// Takes a message for a channel. Gives it back if there is no such channel.
    pub async fn take(&self, id: &str, passed: Passed) -> Result<(), Passed> {
        let taken = {
            let mut all = self.0.all();
            let Some(channel) = all.get_mut(id) else {
                return Err(passed);
            };
            let message = match (channel.greeted, passed) {
                (true, Passed::Text(text)) => Ok(Message::Text(text.into())),
                (true, Passed::Bytes(bytes)) => Ok(Message::Binary(bytes)),
                (false, Passed::Bytes(_)) => Err("Expected hello"),
                (false, Passed::Text(text)) => match self.greeting(text) {
                    Some(hello) => Ok(Message::Text(hello.into())),
                    None => Err("Invalid hello"),
                },
            };
            channel.greeted = true;
            match message {
                Ok(message) => {
                    let _ = channel.feed.send(message);
                    Ok(Arc::clone(&channel.turns))
                }
                Err(wrong) => Err(wrong),
            }
        };
        match taken {
            Ok(turns) => turns.give().await,
            Err(wrong) => self.end(id).now(1008, wrong).await,
        }
        Ok(())
    }

    /// The hello with a name that no other client can have. `None` if it is no hello.
    fn greeting(&self, text: String) -> Option<String> {
        if let Ok(decoded) = decode::<ClientFrame>(&text)
            && let ClientFrame::TunnelHello(_) = decoded.message
        {
            return Some(text);
        }
        let mut hello: Map<String, Value> = serde_json::from_str(&text).ok()?;
        let client = hello.get("clientId")?.as_str()?;
        if hello.get("type")? != "hello" {
            return None;
        }
        let parent = json!(["owner", self.0.outbox.session.client]).to_string();
        let client = format!("link-{}", hashed(&json!([parent, client])));
        hello.insert("clientId".into(), client.into());
        hello.insert("routed".into(), true.into());
        hello.remove("auth");
        Some(Value::Object(hello).to_string())
    }

    /// A message is with the client, so another one can go.
    pub fn took(&self, ack: &HostsLinkAck) {
        let all = self.0.all();
        let channel = all.get(&ack.route_id);
        if let Some(window) = channel.and_then(|channel| channel.window.as_ref()) {
            window.going().remove(&ack.sequence);
        }
    }

    pub async fn close(&self, request: &HostsRouteCloseRequest) {
        let ids: Vec<_> = {
            let all = self.0.all();
            let is_meant = |(id, channel): &(&String, &Channel)| {
                request.route_id.as_ref() == Some(*id)
                    || request.scope_id.as_ref() == Some(&channel.name)
            };
            all.iter()
                .filter(is_meant)
                .map(|(id, _)| id.clone())
                .collect()
        };
        for id in ids {
            self.end(&id).now(1000, "Host channel closed").await;
        }
    }

    /// The other daemon came again, and may have other rights now.
    pub async fn revoke(&self) {
        let ids: Vec<_> = self.0.all().keys().cloned().collect();
        for id in ids {
            let reason = "Physical link authority or connection changed";
            self.end(&id).now(1008, reason).await;
        }
    }

    fn end(&self, id: &str) -> End {
        End {
            shared: Arc::clone(&self.0),
            id: id.into(),
        }
    }
}

impl Drop for Channels {
    fn drop(&mut self) {
        self.0.all().clear();
    }
}

impl Shared {
    fn all(&self) -> MutexGuard<'_, HashMap<String, Channel>> {
        // Every change is a single step, so the list is whole after a panic.
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Serves the client behind a channel. The type is written out, because serving one client can lead here again.
fn attend(
    daemon: Arc<Daemon>,
    socket: ChannelSocket,
    via: Via,
    proof: Proof,
) -> BoxFuture<'static, ()> {
    Box::pin(async move {
        let end = via.end.clone();
        let peer = end.shared.outbox.session.peer();
        let origin = Origin {
            peer,
            address: None,
            over_relay: false,
            user_agent: None,
            via: Some(via),
            mark: marks::channel(),
        };
        let stopping = daemon.stopping.follow();
        // A new password ends the connection, and so all of its channels.
        let served = serve(
            &daemon,
            socket,
            origin,
            Some(proof),
            CutOff::never(),
            stopping,
        );
        if let Err(error) = served.await {
            tracing::debug!(%error, "a channel of another daemon is lost");
        }
        end.now(1000, "Host channel closed").await;
    })
}

impl Window {
    fn new() -> Self {
        Self {
            bytes: Arc::new(Semaphore::new(WINDOW)),
            messages: Arc::new(Semaphore::new(MESSAGES)),
            going: Mutex::default(),
        }
    }

    fn going(&self) -> MutexGuard<'_, HashMap<i64, Going>> {
        self.going.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the client took enough of what came before. What it returns ends when the client has this message.
    async fn enter(&self, number: i64, size: u32) -> Result<oneshot::Receiver<()>, Error> {
        let message = Arc::clone(&self.messages).acquire_owned().await;
        let bytes = Arc::clone(&self.bytes).acquire_many_owned(size).await;
        let (there, arrived) = oneshot::channel();
        let going = Going {
            _message: message.map_err(Error::new)?,
            _bytes: bytes.map_err(Error::new)?,
            _there: there,
        };
        self.going().insert(number, going);
        Ok(arrived)
    }
}

/// A channel in the form of a connection.
pub struct ChannelSocket {
    comes: mpsc::UnboundedReceiver<Message>,
    out: Pin<Box<dyn Sink<Message, Error = Error> + Send>>,
}

/// Says what this daemon sends into a channel.
struct Mouth {
    end: End,
    window: Option<Arc<Window>>,
    count: i64,
    /// The part of a large message that went last. The next one goes when the client has it.
    part: Option<oneshot::Receiver<()>>,
}

impl ChannelSocket {
    fn new(comes: mpsc::UnboundedReceiver<Message>, end: End, window: Option<Arc<Window>>) -> Self {
        let mouth = Mouth {
            end,
            window,
            count: 0,
            part: None,
        };
        let out = sink::unfold(mouth, |mut mouth, message| async move {
            mouth.say(message).await?;
            Ok(mouth)
        });
        Self {
            comes,
            out: Box::pin(out),
        }
    }
}

impl Mouth {
    async fn say(&mut self, message: Message) -> Result<(), Error> {
        if let Some(part) = self.part.take() {
            // An error is how this ends.
            let _ = part.await;
        }
        let is_part = matches!(&message, Message::Binary(bytes) if wire::is_unfinished(bytes));
        let (frame, size) = match message {
            Message::Text(text) => {
                let text = self.wrap(text.as_str().into())?;
                let size = text.len();
                (Message::Text(text.into()), size)
            }
            Message::Binary(bytes) => self.wrap_bytes(&bytes)?,
            Message::Close(frame) => {
                let (code, reason) = match &frame {
                    Some(frame) => (frame.code, frame.reason.as_str()),
                    None => (1000, "Host channel closed"),
                };
                self.end.now(code, reason).await;
                return Ok(());
            }
            Message::Ping(_) | Message::Pong(_) => return Ok(()),
        };
        let shared = &self.end.shared;
        if let Some(window) = &self.window {
            let Some(size) = u32::try_from(size).ok().filter(|_| size <= WINDOW) else {
                self.end.is_full().await;
                return Err(Error::new(TooLong));
            };
            self.count += 1;
            let arrived = window.enter(self.count, size).await?;
            self.part = is_part.then_some(arrived);
        }
        // One that is larger than the room goes alone.
        let size = u32::try_from(size.min(ROOM)).unwrap_or(u32::MAX);
        let room = Arc::clone(&shared.room).acquire_many_owned(size).await;
        let room = room.map_err(Error::new)?;
        let done = Box::new(move || drop(room));
        shared.outbox.pass(frame, done).await;
        Ok(())
    }

    fn wrap(&self, data: String) -> Result<String, Error> {
        let frame = HostsRouteFrame {
            r#type: Default::default(),
            payload: HostsRouteFramePayload {
                subscription_id: self.end.id.clone(),
                data,
                binary: Default::default(),
            },
        };
        let frame = session(SessionOutboundMessage::HostsRouteFrame(Box::new(frame)));
        encode(&frame).map_err(Error::new)
    }

    fn wrap_bytes(&self, bytes: &Bytes) -> Result<(Message, usize), Error> {
        let frame = frames::write(&self.end.id, bytes).ok_or_else(|| Error::new(TooLong))?;
        Ok((frame, bytes.len() + self.end.id.len()))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("a message is too long for a channel")]
struct TooLong;

impl Stream for ChannelSocket {
    type Item = Result<Message, Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Option<Self::Item>> {
        let message = self.comes.poll_recv(context);
        message.map(|message| message.map(Ok))
    }
}

impl Sink<Message> for ChannelSocket {
    type Error = Error;

    fn poll_ready(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.out.as_mut().poll_ready(context)
    }

    fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), Error> {
        self.out.as_mut().start_send(message)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.out.as_mut().poll_flush(context)
    }

    fn poll_close(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.out.as_mut().poll_close(context)
    }
}

#[cfg(test)]
mod tests {
    use corso_protocol::DaemonPermission as Permission;
    use futures_util::{FutureExt, SinkExt};

    use super::*;
    use crate::adapters::files::TestFolder;
    use crate::connections::lists::tests::daemon;
    use crate::connections::outbox::{Inbox, Outgoing};
    use crate::connections::provider_requests::Form;
    use crate::connections::sessions::{Session, Visit};

    fn channels(session: Arc<Session>) -> (Channels, Inbox) {
        let updates = crate::updates::Updates::default();
        let (outbox, inbox) = Outbox::new(&updates, session, Form::default());
        (Channels::new(outbox), inbox)
    }

    fn request(name: &str) -> HostsLinkOpenRequest {
        HostsLinkOpenRequest {
            r#type: Default::default(),
            request_id: "r".into(),
            channel_id: name.into(),
            flow_control: Some(true),
        }
    }

    fn close(name: &str) -> HostsRouteCloseRequest {
        HostsRouteCloseRequest {
            r#type: Default::default(),
            route_id: None,
            scope_id: Some(name.into()),
        }
    }

    /// The next message to the other daemon.
    async fn heard(inbox: &mut Inbox) -> Value {
        match inbox.queue.recv().await.unwrap() {
            Outgoing::Text(mut text) => serde_json::from_str(&text.take()).unwrap(),
            Outgoing::Passed(mut message, _) => {
                let Some(Message::Text(text)) = message.take() else {
                    panic!("no text");
                };
                serde_json::from_str(&text).unwrap()
            }
            _ => panic!("no message for the other daemon"),
        }
    }

    async fn opened(channels: &Channels, daemon: &Arc<Daemon>, inbox: &mut Inbox) -> String {
        channels.open(daemon, request("one")).await.unwrap();
        let answer = heard(inbox).await;
        assert_eq!(answer["message"]["type"], "hosts.link.open.response");
        let id = &answer["message"]["payload"]["routeId"];
        id.as_str().unwrap().to_owned()
    }

    fn end(message: &Value) -> (&str, &str) {
        assert_eq!(message["message"]["type"], "hosts.route.closed");
        let end = &message["message"]["payload"];
        (
            end["code"].as_str().unwrap(),
            end["message"].as_str().unwrap(),
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_behind_another_daemon_has_no_more_rights_than_that_daemon() {
        let folder = TestFolder::new();
        let daemon = Arc::new(daemon(&folder).await);
        let mut visit = Visit::of_owner();
        visit.rights = visit.rights.limited_to(&[Permission::DaemonRead]);
        let (channels, mut inbox) = channels(Session::with("link", visit));
        let id = opened(&channels, &daemon, &mut inbox).await;
        let hello = json!({
            "type": "hello", "clientId": "c", "clientType": "cli", "protocolVersion": 1,
            "sessionPermissions": ["daemon.read", "workspace.write"],
            "producer": { "serverId": "srv_a", "sourceId": "owner" },
        });
        let hello = Passed::Text(hello.to_string());
        assert_eq!(channels.take(&id, hello).await, Ok(()));
        let frame = heard(&mut inbox).await;
        let data = frame["message"]["payload"]["data"].as_str().unwrap();
        let info: Value = serde_json::from_str(data).unwrap();
        let info = &info["message"]["payload"];
        assert_eq!(info["permissions"], json!(["daemon.read"]));
        assert_eq!(info["sourceId"], "route:owner:srv_a:owner");
        let all = daemon.sessions.all();
        let names = all.iter().filter(|one| one.client.starts_with("link-"));
        assert_eq!(names.count(), 1);

        assert!(channels.has(&close("one")) && !channels.has(&close("two")));
        channels.close(&close("one")).await;
        let last = heard(&mut inbox).await;
        assert_eq!(end(&last), ("host_offline", "Host channel closed"));
        let late = Passed::Text("late".into());
        assert_eq!(channels.take(&id, late.clone()).await, Err(late));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_channel_begins_with_a_hello_and_goes_no_further_than_here() {
        let folder = TestFolder::new();
        let daemon = Arc::new(daemon(&folder).await);
        let (channels_of_link, mut inbox) = channels(Session::of("link"));
        for (first, reason) in [
            (Passed::Bytes(Bytes::from_static(b"1")), "Expected hello"),
            (Passed::Text("{}".into()), "Invalid hello"),
        ] {
            let id = opened(&channels_of_link, &daemon, &mut inbox).await;
            channels_of_link.take(&id, first).await.unwrap();
            let last = heard(&mut inbox).await;
            assert_eq!(end(&last), ("permission_denied", reason));
        }
        let mut visit = Visit::of_owner();
        visit.routed = true;
        let (routed, _inbox) = channels(Session::with("routed", visit));
        let refused = routed.open(&daemon, request("one")).await.unwrap_err();
        assert_eq!(refused.code, "unsupported_capability");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_comes_first_is_answered_first() {
        let folder = TestFolder::new();
        let daemon = Arc::new(daemon(&folder).await);
        let (channels, mut inbox) = channels(Session::of("link"));
        let id = opened(&channels, &daemon, &mut inbox).await;
        let hello = json!({
            "type": "hello", "clientId": "c", "clientType": "cli", "protocolVersion": 1,
        });
        channels
            .take(&id, Passed::Text(hello.to_string()))
            .await
            .unwrap();
        heard(&mut inbox).await;
        for round in 0..100 {
            let ping = Passed::Text(r#"{"type":"ping"}"#.into());
            channels.take(&id, ping).await.unwrap();
            // The answer is there before the connection gets to its next message.
            let answer = heard(&mut inbox).now_or_never();
            let answer = answer.unwrap_or_else(|| panic!("{round}"));
            let data = &answer["message"]["payload"]["data"];
            assert_eq!(*data, r#"{"type":"pong"}"#);
        }
        channels.close(&close("one")).await;
    }

    #[tokio::test]
    async fn a_channel_that_waits_or_ends_holds_nobody_up() {
        let turns = Arc::new(Turns::default());
        let channel = Arc::clone(&turns);
        let (end, ended) = oneshot::channel::<()>();
        let working = tokio::spawn(async move {
            channel
                .take(async {
                    let _ = ended.await;
                })
                .await;
        });
        Arc::clone(&turns).give().await;
        Arc::clone(&turns).give().await;
        end.send(()).unwrap();
        working.await.unwrap();
        turns.give().await;
    }

    /// A channel without the daemon behind it.
    fn bare(channels: &Channels, id: &str) -> ChannelSocket {
        let (feed, comes) = mpsc::unbounded_channel();
        let window = Some(Arc::new(Window::new()));
        let channel = Channel {
            name: id.into(),
            feed,
            greeted: true,
            window: window.clone(),
            turns: Arc::default(),
        };
        channels.0.all().insert(id.into(), channel);
        ChannelSocket::new(comes, channels.end(id), window)
    }

    fn ack(id: &str, sequence: i64) -> HostsLinkAck {
        HostsLinkAck {
            r#type: Default::default(),
            route_id: id.into(),
            sequence,
        }
    }

    #[tokio::test]
    async fn a_slow_client_holds_up_only_itself() {
        let (channels, mut inbox) = channels(Session::of("link"));
        let mut slow = bare(&channels, "slow");
        for _ in 0..MESSAGES {
            slow.send(Message::text("1")).await.unwrap();
            heard(&mut inbox).await;
        }
        let mut more = slow.send(Message::text("2"));
        assert!((&mut more).now_or_never().is_none());
        let mut other = bare(&channels, "other");
        other.send(Message::text("3")).await.unwrap();
        assert_eq!(heard(&mut inbox).await["message"]["payload"]["data"], "3");
        channels.took(&ack("slow", 5));
        more.await.unwrap();
        assert_eq!(heard(&mut inbox).await["message"]["payload"]["data"], "2");

        // Each part of a large message waits until the one before it is there.
        let part = |flags| Message::Binary(vec![0x31, 1, 1, flags, 7].into());
        other.send(part(1)).await.unwrap();
        let mut last = other.send(part(2));
        assert!((&mut last).now_or_never().is_none());
        channels.took(&ack("other", 2));
        last.await.unwrap();
    }

    #[tokio::test]
    async fn a_message_that_is_too_long_ends_only_its_channel() {
        let (channels, mut inbox) = channels(Session::of("link"));
        let (mut one, mut other) = (bare(&channels, "one"), bare(&channels, "other"));
        // It gets longer on its way.
        let long = "\"".repeat(WINDOW / 2);
        assert!(one.send(Message::text(long)).await.is_err());
        let last = heard(&mut inbox).await;
        let reason = "Host channel output limit reached";
        assert_eq!(end(&last), ("resource_limit", reason));
        other.send(Message::text("1")).await.unwrap();
        assert_eq!(heard(&mut inbox).await["message"]["payload"]["data"], "1");
    }
}
