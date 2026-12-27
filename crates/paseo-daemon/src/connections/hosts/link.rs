//! The one connection to a daemon on another machine. All clients that work there share it, each on a route of its own.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::ws::Message;
use futures_util::future::Either;
use futures_util::{SinkExt, StreamExt};
use paseo_core::hosts::{HostKey, Target, Trouble};
use paseo_protocol::{
    ClientFrame, DaemonPermission, HostsLinkAck, HostsLinkOpenRequest,
    HostsLinkOpenResponsePayload, HostsRouteCloseRequest, HostsRouteClosedPayload,
    HostsRouteFramePayload, HostsRouteFrameRequest, RpcErrorMessagePayload, SessionInboundMessage,
    WSSessionInbound, encode,
};
use paseo_relay::MachineKeys;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until};
use uuid::Uuid;

use super::Fault;
use super::budget::{Budget, Share};
use super::frames::{self, Passed};
use super::keyed::{self, Sealed};
use crate::adapters::host_lines::{Dialed, HostSocket, dial};
use crate::connections::server_info::PASEO_VERSION;
use crate::connections::wire::{self, Incoming, Wire};

/// How long it may take until the other daemon says who it is.
const GREETING: Duration = Duration::from_secs(10);
/// How often this side asks whether the other one is still there.
const ASKS_EVERY: Duration = Duration::from_secs(10);
/// By then two questions had no answer.
const SILENCE: Duration = Duration::from_secs(40);
/// How many bytes may wait for one daemon.
const HELD: usize = 128 * 1024 * 1024;

/// How this daemon shows itself on the other machine.
pub struct Card {
    pub client: String,
    pub label: String,
    pub keys: MachineKeys,
}

/// A connection in the open or an encrypted one.
type Line = Either<HostSocket, Sealed<HostSocket>>;

/// What the other daemon says about itself.
#[derive(Debug, Clone)]
pub struct Info {
    pub server: String,
    pub version: Option<String>,
    pub permissions: Option<Vec<DaemonPermission>>,
    /// Whether it takes clients of other daemons.
    pub able: bool,
    wire: Wire,
}

/// A connection whose other side said who it is.
pub struct Met {
    pub info: Info,
    /// The key that the other side showed. `None` if it cannot show one.
    pub key: Option<HostKey>,
    socket: Line,
}

/// Connects and says hello. Once the `key` of the other daemon is known, no other one will do.
pub async fn meet(
    target: &Target,
    key: Option<&HostKey>,
    home: &Path,
    card: &Card,
) -> Result<Met, Trouble> {
    let met = tokio::time::timeout(GREETING, async {
        let dialed = dial(target, home, wire::LARGEST).await;
        let Dialed { socket, has_keys } = dialed.map_err(|error| {
            tracing::debug!("cannot reach a host: {error:#}");
            Trouble::Unreachable
        })?;
        let (mut socket, key, password): (Line, _, _) = match (has_keys, key) {
            (true, key) => {
                let called = keyed::call(socket, &card.keys, key, &card.label, target).await;
                let (socket, key) = called?;
                (Either::Right(socket), Some(key), None)
            }
            (false, Some(_)) => return Err(Trouble::OtherDaemon),
            (false, None) => (Either::Left(socket), None, target.password.as_deref()),
        };
        let hello = hello(target, card, password).to_string();
        let hello = Message::Text(hello.into());
        socket.send(hello).await.map_err(|_| Trouble::Unreachable)?;
        let mut incoming = Incoming::new(Wire::of_daemon(true, true));
        while let Some(Ok(message)) = socket.next().await {
            let message = incoming.take(message).await;
            match message.map_err(|_| Trouble::Unreachable)? {
                Some(Message::Text(text)) => {
                    if let Some(mut info) = said(&text)? {
                        if target.is_near() {
                            // This side did not offer it.
                            info.wire = info.wire.uncompressed();
                        }
                        return Ok(Met { info, key, socket });
                    }
                }
                Some(Message::Close(frame)) => {
                    let reason = frame.as_ref().map(|frame| frame.reason.as_str());
                    return Err(ended(reason));
                }
                _ => {}
            }
        }
        Err(Trouble::Unreachable)
    });
    met.await.unwrap_or(Err(Trouble::Unreachable))
}

/// Why the other side closed the connection.
fn ended(reason: Option<&str>) -> Trouble {
    match reason {
        Some("Password required" | "Incorrect password" | "Incompatible protocol version") => {
            Trouble::Refused
        }
        _ => Trouble::Unreachable,
    }
}

fn hello(target: &Target, card: &Card, password: Option<&str>) -> Value {
    let (platform, system) = match cfg!(target_os = "macos") {
        true => ("macos", "macOS"),
        false => ("linux", "Linux"),
    };
    let mut able = json!({
        "hello_rejection": true,
        "evolvable_hello_rejection": true,
        "explicit_event_subscriptions": true,
        "owned_subscriptions": true,
        "binary_chunking_v1": true,
    });
    if !target.is_near() {
        able["frame_codecs"] = json!([wire::CODEC]);
    }
    let mut hello = json!({
        "type": "hello",
        "clientId": card.client,
        "clientType": "cli",
        "protocolVersion": paseo_core::access::PROTOCOL_VERSION,
        "appVersion": PASEO_VERSION,
        "clientInfo": {
            "name": card.label,
            "appKind": "daemon",
            "platform": platform,
            "osName": system,
        },
        "hostLink": true,
        "capabilities": able,
    });
    if let Some(password) = password {
        hello["auth"] = json!({ "kind": "password", "password": password });
    }
    hello
}

/// What a message before the first request says about the other daemon. `None` if it says nothing.
fn said(text: &str) -> Result<Option<Info>, Trouble> {
    let message: Value = serde_json::from_str(text).unwrap_or_default();
    if message["type"] == "hello.rejected" {
        return Err(Trouble::Refused);
    }
    let info = &message["message"]["payload"];
    if info["status"] != "server_info" {
        return Ok(None);
    }
    let Some(server) = info["serverId"].as_str() else {
        return Ok(None);
    };
    let features = &info["features"];
    let has = |name: &str| features[name] == true;
    let codecs = features["frameCodecs"].as_array();
    let compresses = codecs.is_some_and(|codecs| codecs.iter().any(|codec| codec == wire::CODEC));
    Ok(Some(Info {
        server: server.into(),
        version: info["version"].as_str().map(str::to_owned),
        permissions: Deserialize::deserialize(&info["permissions"]).ok(),
        able: has("connectedHosts") && has("hostMultiplexing"),
        wire: Wire::of_daemon(has("binaryChunkingV1"), compresses),
    }))
}

/// What comes on a route from the other daemon.
#[derive(Debug)]
pub enum Came {
    Passed(Passed),
    /// The other daemon ended the route.
    Closed,
}

/// A route that the other daemon opened.
pub struct Opened {
    pub route: String,
    /// It wants to hear when each message is out.
    pub counts: bool,
    pub coming: mpsc::UnboundedReceiver<Came>,
}

pub struct Link {
    queue: mpsc::UnboundedSender<Queued>,
    held: Arc<Budget>,
    /// The same for all hosts together.
    shared: Arc<Budget>,
    routes: Mutex<Routes>,
}

#[derive(Default)]
struct Routes {
    /// By the id of the request. Without an answer it was refused.
    asked: HashMap<String, oneshot::Sender<Opened>>,
    open: HashMap<String, mpsc::UnboundedSender<Came>>,
    /// Why there are no more routes.
    over: Option<Fault>,
}

struct Queued {
    message: Message,
    _held: (Share, Share),
}

/// The end of a link that does the work.
pub struct Work {
    socket: Line,
    wire: Wire,
    queue: mpsc::UnboundedReceiver<Queued>,
}

impl Link {
    pub fn new(met: Met, shared: Arc<Budget>) -> (Arc<Self>, Work) {
        let (queue, waiting) = mpsc::unbounded_channel();
        let link = Self {
            queue,
            held: Budget::new(HELD),
            shared,
            routes: Mutex::default(),
        };
        let work = Work {
            socket: met.socket,
            wire: met.info.wire,
            queue: waiting,
        };
        (Arc::new(link), work)
    }

    /// Asks the other daemon for a route.
    pub async fn open(self: &Arc<Self>) -> Result<Opened, Fault> {
        let asking = Asking {
            link: Arc::clone(self),
            request: Uuid::new_v4().to_string(),
            channel: Uuid::new_v4().to_string(),
            is_done: false,
        };
        asking.answer().await
    }

    /// `false` if too much waits already.
    pub fn pass(&self, route: &str, passed: Passed) -> bool {
        match passed {
            Passed::Text(data) => self.ask(SessionInboundMessage::HostsRouteFrameRequest(
                Box::new(HostsRouteFrameRequest {
                    r#type: Default::default(),
                    route_id: route.into(),
                    data,
                    binary: Default::default(),
                }),
            )),
            Passed::Bytes(bytes) => {
                frames::write(route, &bytes).is_some_and(|frame| self.put(frame))
            }
        }
    }

    /// Says that a message of a route is out. They count from 1.
    pub fn took(&self, route: &str, sequence: i64) {
        self.ask(SessionInboundMessage::HostsLinkAckRequest(Box::new(
            HostsLinkAck {
                r#type: Default::default(),
                route_id: route.into(),
                sequence,
            },
        )));
    }

    pub fn leave(&self, route: &str) {
        self.routes().open.remove(route);
        self.close(Some(route), None);
    }

    fn close(&self, route: Option<&str>, channel: Option<&str>) {
        self.ask(SessionInboundMessage::HostsRouteCloseRequest(Box::new(
            HostsRouteCloseRequest {
                r#type: Default::default(),
                route_id: route.map(Into::into),
                scope_id: channel.map(Into::into),
            },
        )));
    }

    fn ask(&self, message: SessionInboundMessage) -> bool {
        let frame = ClientFrame::Session(Box::new(WSSessionInbound {
            r#type: Default::default(),
            message,
        }));
        // All of these fit the protocol.
        encode(&frame).is_ok_and(|text| self.put(Message::Text(text.into())))
    }

    fn put(&self, message: Message) -> bool {
        let size = match &message {
            Message::Text(text) => text.len(),
            Message::Binary(bytes) => bytes.len(),
            _ => 0,
        };
        let Some(held) = self.held.take(size).zip(self.shared.take(size)) else {
            return false;
        };
        let queued = Queued {
            message,
            _held: held,
        };
        self.queue.send(queued).is_ok()
    }

    /// Ends all routes. The first reason counts.
    pub fn end(&self, why: Fault) {
        let mut routes = self.routes();
        routes.over.get_or_insert(why);
        routes.asked.clear();
        routes.open.clear();
    }

    /// Why the routes ended, if the other daemon did not end them.
    pub fn why(&self) -> Option<Fault> {
        self.routes().over.clone()
    }

    fn routes(&self) -> MutexGuard<'_, Routes> {
        // Every change is a single step, so the lists are whole after a panic.
        self.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a message of the other daemon.
    fn take(&self, message: Message) {
        match message {
            Message::Text(text) => {
                #[derive(Deserialize)]
                struct Envelope {
                    message: Said,
                }
                // This side asked for nothing else.
                if let Ok(Envelope { message }) = serde_json::from_str(&text) {
                    self.hear(message);
                }
            }
            Message::Binary(frame) => {
                if let Some((route, bytes)) = frames::read(&frame) {
                    self.bring(route, Came::Passed(Passed::Bytes(bytes)));
                }
            }
            _ => {}
        }
    }

    fn hear(&self, said: Said) {
        match said {
            Said::Frame(frame) => {
                self.bring(
                    &frame.subscription_id,
                    Came::Passed(Passed::Text(frame.data)),
                );
            }
            Said::Closed(closed) => {
                self.bring(&closed.subscription_id, Came::Closed);
                self.routes().open.remove(&closed.subscription_id);
            }
            Said::Opened(opened) => {
                let mut routes = self.routes();
                // Whoever gave up said so already.
                if let Some(asked) = routes.asked.remove(&opened.request_id) {
                    let (sender, coming) = mpsc::unbounded_channel();
                    routes.open.insert(opened.route_id.clone(), sender);
                    let _ = asked.send(Opened {
                        route: opened.route_id,
                        counts: opened.flow_control == Some(true),
                        coming,
                    });
                }
            }
            Said::Refused(refused) => {
                self.routes().asked.remove(&refused.request_id);
            }
        }
    }

    fn bring(&self, route: &str, came: Came) {
        if let Some(open) = self.routes().open.get(route) {
            let _ = open.send(came);
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "payload")]
enum Said {
    #[serde(rename = "hosts.route.frame")]
    Frame(HostsRouteFramePayload),
    #[serde(rename = "hosts.route.closed")]
    Closed(HostsRouteClosedPayload),
    #[serde(rename = "hosts.link.open.response")]
    Opened(HostsLinkOpenResponsePayload),
    #[serde(rename = "rpc_error")]
    Refused(RpcErrorMessagePayload),
}

/// A request for a route. The other daemon hears of it when nobody waits for the answer any more.
struct Asking {
    link: Arc<Link>,
    request: String,
    channel: String,
    is_done: bool,
}

impl Asking {
    async fn answer(mut self) -> Result<Opened, Fault> {
        let (sender, answer) = oneshot::channel();
        {
            let mut routes = self.link.routes();
            if let Some(over) = &routes.over {
                return Err(over.clone());
            }
            routes.asked.insert(self.request.clone(), sender);
        }
        let request = HostsLinkOpenRequest {
            r#type: Default::default(),
            request_id: self.request.clone(),
            channel_id: self.channel.clone(),
            flow_control: Some(true),
        };
        let request = SessionInboundMessage::HostsLinkOpenRequest(Box::new(request));
        if !self.link.ask(request) {
            return Err(Fault::broken_line());
        }
        let answer = answer.await;
        self.is_done = true;
        answer.map_err(|_| self.link.why().unwrap_or_else(Fault::broken_line))
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        if !self.is_done {
            self.link.routes().asked.remove(&self.request);
            self.link.close(None, Some(&self.channel));
        }
    }
}

impl Work {
    /// Keeps the connection going, and returns why it ended.
    pub async fn run(self, link: &Link) -> Trouble {
        let Self {
            socket,
            wire,
            mut queue,
        } = self;
        let (mut out, mut from) = socket.split();
        let writing = async {
            while let Some(queued) = queue.recv().await {
                for frame in wire.pack(queued.message).await? {
                    out.send(frame.map_err(axum::Error::new)?).await?;
                }
            }
            Ok::<_, axum::Error>(())
        };
        let heard = Mutex::new(Instant::now());
        let last = || *heard.lock().unwrap_or_else(PoisonError::into_inner);
        let reading = async {
            let mut incoming = Incoming::new(wire);
            while let Some(Ok(message)) = from.next().await {
                *heard.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
                match incoming.take(message).await {
                    Ok(Some(Message::Close(frame))) => {
                        return ended(frame.as_ref().map(|frame| frame.reason.as_str()));
                    }
                    Ok(Some(message)) => link.take(message),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            Trouble::Unreachable
        };
        let asking = async {
            let ping = json!({ "type": "ping" }).to_string();
            while last().elapsed() < SILENCE {
                sleep_until(Instant::now() + ASKS_EVERY).await;
                // It goes out in turn. A full queue says that something moves, or that nothing does.
                link.put(Message::Text(ping.clone().into()));
            }
        };
        tokio::select! {
            trouble = reading => trouble,
            // Why the other side went is in what it said last.
            _ = writing => Trouble::Unreachable,
            () = asking => Trouble::Unreachable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_daemon_says_who_it_is() {
        let info = |payload: Value| {
            let message = json!({ "type": "session", "message": {
                "type": "status", "payload": payload,
            } });
            said(&message.to_string())
        };
        assert!(matches!(info(json!({ "status": "other" })), Ok(None)));
        let features = json!({ "connectedHosts": true, "hostMultiplexing": true });
        let whole = json!({
            "status": "server_info", "serverId": "srv_b", "version": "1",
            "permissions": ["daemon.read"], "features": features,
        });
        let known = info(whole).unwrap().unwrap();
        assert_eq!((&*known.server, known.able), ("srv_b", true));
        assert_eq!(known.permissions, Some(vec![DaemonPermission::DaemonRead]));
        let old = json!({ "status": "server_info", "serverId": "srv_b" });
        let old = info(old).unwrap().unwrap();
        assert_eq!(
            (old.able, old.permissions, old.version),
            (false, None, None)
        );
        let rejected = said(r#"{"type":"hello.rejected","reason":"x"}"#);
        assert_eq!(rejected.err(), Some(Trouble::Refused));
    }

    #[test]
    fn a_password_is_only_in_the_hello() {
        let card = Card {
            client: "c".into(),
            label: "l".into(),
            keys: MachineKeys::make(rand::fill),
        };
        let hello = |address, password| hello(&Target::read(address).unwrap(), &card, password);
        let far = hello("tcp://b:1?password=p", Some("p"));
        assert_eq!(far["auth"], json!({ "kind": "password", "password": "p" }));
        assert_eq!(far["capabilities"]["frame_codecs"], json!(["deflate-raw"]));
        let near = hello("tcp://127.0.0.1:1", None);
        assert!(near.get("auth").is_none());
        assert!(near["capabilities"].get("frame_codecs").is_none());
    }
}
