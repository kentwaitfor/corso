//! The browser's end of the tunnel. Many connections go over one [`Wire`], and each side may send only as much as the
//! other one asked for, so that a slow connection does not hold up the others.

use std::collections::BTreeMap;
use std::io;
use std::num::NonZeroU32;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use corso_tunnel_frames::{Frame, LARGEST, Reason, StreamId, Told};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

use crate::socks::Destination;

/// How many bytes the daemon takes and sends.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub largest_frame: u32,
    /// Of one connection, before the other side asks for more.
    pub window: u32,
    /// Of all connections together.
    pub whole_window: u32,
}

/// A connection to the daemon that is ready for frames.
pub struct Wire {
    pub limits: Limits,
    /// It ends the wire when it is dropped.
    pub to: mpsc::UnboundedSender<Vec<u8>>,
    /// It ends with the wire.
    pub from: mpsc::UnboundedReceiver<Vec<u8>>,
}

/// Opens tunnels to one daemon. It knows the address, also when it changes.
pub trait Way: Send + Sync + 'static {
    /// The error is for people.
    fn open(&self) -> impl Future<Output = Result<Wire, String>> + Send;
}

/// How long to wait for the daemon.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Patience {
    pub open: Duration,
    pub between_pings: Duration,
    /// How long the daemon may say nothing.
    pub silence: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            open: Duration::from_secs(15),
            between_pings: Duration::from_secs(15),
            silence: Duration::from_secs(30),
        }
    }
}

/// An open tunnel.
#[derive(Clone)]
pub(crate) struct Tunnel(Arc<Shared>);

struct Shared {
    limits: Limits,
    patience: Patience,
    state: Mutex<State>,
    /// How much the daemon takes, of all connections together.
    out: Semaphore,
    ends: Notify,
}

struct State {
    /// `None` once the tunnel has ended.
    to: Option<mpsc::UnboundedSender<Vec<u8>>>,
    streams: BTreeMap<StreamId, Stream>,
    last: u32,
    /// How many frames came, and when the last one did.
    heard: u64,
    heard_at: Instant,
    /// What the browser took since the daemon last heard that it may send more.
    uncredited: usize,
}

enum Stream {
    Opening(oneshot::Sender<Result<Open, Reason>>),
    Open {
        out: Arc<Semaphore>,
        /// Ends when the daemon sends nothing more.
        came: Option<mpsc::UnboundedSender<Came>>,
        breaks: oneshot::Sender<()>,
    },
}

struct Open {
    out: Arc<Semaphore>,
    came: mpsc::UnboundedReceiver<Came>,
    breaks: oneshot::Receiver<()>,
}

/// Bytes for the browser. The daemon may send as many again once they are gone, whatever became of them.
struct Came {
    bytes: Vec<u8>,
    tunnel: Tunnel,
}

impl Drop for Came {
    fn drop(&mut self) {
        let mut state = self.tunnel.state();
        state.uncredited += self.bytes.len();
        if let Some(bytes) = due(&mut state.uncredited, self.tunnel.0.limits.whole_window) {
            let stream = None;
            state.tell(&Frame::Credit { stream, bytes });
        }
    }
}

/// Asks for as much again once half of the window is used up.
fn due(uncredited: &mut usize, window: u32) -> Option<NonZeroU32> {
    let is_due = *uncredited >= (size(window) / 2).max(1);
    let bytes = is_due.then(|| std::mem::take(uncredited))?;
    NonZeroU32::new(u32::try_from(bytes).unwrap_or(u32::MAX))
}

fn size(window: u32) -> usize {
    usize::try_from(window).unwrap_or(usize::MAX)
}

/// Waits until some bytes may go out, and takes as many of them as there are, up to `most`.
async fn take(credit: &Semaphore, most: usize) -> usize {
    match credit.acquire().await {
        Ok(first) => first.forget(),
        // The stream is over.
        Err(_) => return 0,
    }
    1 + credit.forget_permits(most.saturating_sub(1))
}

fn more(credit: &Semaphore, bytes: u32) {
    // More than it can count is no limit.
    let room = Semaphore::MAX_PERMITS - credit.available_permits();
    credit.add_permits(size(bytes).min(room));
}

impl State {
    fn tell(&self, frame: &Frame) {
        if let Some((to, bytes)) = self.to.as_ref().zip(frame.write()) {
            // If nobody takes it, the wire has ended, and that is heard as well.
            let _ = to.send(bytes);
        }
    }

    /// Says something of a stream, unless it is over.
    fn tell_of(&self, stream: StreamId, frame: &Frame) {
        if self.streams.contains_key(&stream) {
            self.tell(frame);
        }
    }

    fn new_id(&mut self) -> StreamId {
        loop {
            self.last = self.last.wrapping_add(1);
            let id = NonZeroU32::new(self.last).map(StreamId);
            if let Some(id) = id.filter(|id| !self.streams.contains_key(id)) {
                return id;
            }
        }
    }
}

impl Tunnel {
    /// The tunnel works only while the future runs. That ends with the tunnel.
    pub fn new(wire: Wire, patience: Patience) -> (Self, impl Future<Output = ()> + Send) {
        let limits = Limits {
            largest_frame: wire.limits.largest_frame.max(1),
            window: wire.limits.window.max(1),
            whole_window: wire.limits.whole_window.max(1),
        };
        let tunnel = Self(Arc::new(Shared {
            limits,
            patience,
            state: Mutex::new(State {
                to: Some(wire.to),
                streams: BTreeMap::new(),
                last: 0,
                heard: 0,
                heard_at: Instant::now(),
                uncredited: 0,
            }),
            out: Semaphore::new(size(limits.whole_window)),
            ends: Notify::new(),
        }));
        (tunnel.clone(), tunnel.run(wire.from))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn has_ended(&self) -> bool {
        self.state().to.is_none()
    }

    /// Breaks all connections.
    pub fn end(&self) {
        let mut state = self.state();
        state.to = None;
        let streams = std::mem::take(&mut state.streams);
        drop(state);
        for stream in streams.into_values() {
            stream.break_off();
        }
        self.0.ends.notify_one();
    }

    async fn run(self, mut from: mpsc::UnboundedReceiver<Vec<u8>>) {
        let mut pings = interval(self.0.patience.between_pings);
        pings.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // The first one comes at once.
        pings.tick().await;
        loop {
            tokio::select! {
                () = self.0.ends.notified() => return,
                bytes = from.recv() => {
                    let Some(bytes) = bytes else { break };
                    let mut state = self.state();
                    state.heard += 1;
                    state.heard_at = Instant::now();
                    drop(state);
                    match Told::read(&bytes) {
                        Ok(told) => self.hear(told),
                        Err(_) => break,
                    }
                }
                _ = pings.tick() => {
                    let state = self.state();
                    if state.heard_at.elapsed() >= self.0.patience.silence {
                        break;
                    }
                    state.tell(&Frame::Ping(&[]));
                }
            }
        }
        self.end();
    }

    fn hear(&self, told: Told) {
        match told {
            Told::Ping(bytes) => self.state().tell(&Frame::Pong(bytes)),
            Told::Opened { stream, window } => self.opened(stream, window),
            Told::Data { stream, data } => self.came(stream, data),
            Told::Credit { stream, bytes } => self.credit(stream, bytes),
            Told::HalfClose(stream) => {
                if let Some(Stream::Open { came, .. }) = self.state().streams.get_mut(&stream) {
                    *came = None;
                }
            }
            Told::Close { stream, reason, .. } => {
                let stream = self.state().streams.remove(&stream);
                match (stream, reason) {
                    (Some(Stream::Opening(waits)), _) => {
                        let _ = waits.send(Err(reason));
                    }
                    // What came before still goes to the browser.
                    (Some(Stream::Open { out, .. }), Reason::Normal) => out.close(),
                    (None, _) => {}
                    (Some(stream), _) => stream.break_off(),
                }
            }
            Told::Pong(_) | Told::Open => {}
        }
    }

    fn opened(&self, id: StreamId, window: u32) {
        let out = Arc::new(Semaphore::new(size(window)));
        let (send, came) = mpsc::unbounded_channel();
        let (breaks, broken) = oneshot::channel();
        let open = Stream::Open {
            out: Arc::clone(&out),
            came: Some(send),
            breaks,
        };
        let mut state = self.state();
        let Some(stream @ Stream::Opening(_)) = state.streams.get_mut(&id) else {
            return;
        };
        let before = std::mem::replace(stream, open);
        drop(state);
        if let Stream::Opening(waits) = before {
            let breaks = broken;
            // If nobody waits any more, the stream is closed from there.
            let _ = waits.send(Ok(Open { out, came, breaks }));
        }
    }

    fn came(&self, stream: StreamId, data: &[u8]) {
        let state = self.state();
        // As in Paseo, what comes too late is not made up for in the window of all connections.
        let Some(Stream::Open {
            came: Some(came), ..
        }) = state.streams.get(&stream)
        else {
            return;
        };
        let came = came.clone();
        drop(state);
        let (bytes, tunnel) = (data.to_vec(), self.clone());
        let _ = came.send(Came { bytes, tunnel });
    }

    fn credit(&self, stream: Option<StreamId>, bytes: u32) {
        match stream {
            None => more(&self.0.out, bytes),
            Some(stream) => {
                if let Some(Stream::Open { out, .. }) = self.state().streams.get(&stream) {
                    more(out, bytes);
                }
            }
        }
    }

    /// Opens a connection to somewhere, as seen from the daemon.
    pub async fn open(&self, to: &Destination) -> Result<Connection, Reason> {
        let (waits, opened) = oneshot::channel();
        let (id, heard) = {
            let mut state = self.state();
            if state.to.is_none() {
                return Err(Reason::HostUnreachable);
            }
            let id = state.new_id();
            state.streams.insert(id, Stream::Opening(waits));
            state.tell(&Frame::Open {
                stream: id,
                host: &to.host,
                port: to.port,
            });
            (id, state.heard)
        };
        let tunnel = self.clone();
        let mut kept = Kept { id, tunnel };
        match timeout(self.0.patience.open, opened).await {
            Ok(Ok(Ok(open))) => Ok(Connection { kept, open }),
            Ok(Ok(Err(reason))) => Err(reason),
            Ok(Err(_)) => Err(Reason::HostUnreachable),
            Err(_) => {
                kept.close(Reason::Timeout);
                let is_dead = self.state().heard == heard;
                if is_dead {
                    // The next one gets a new tunnel.
                    self.end();
                }
                Err(Reason::Timeout)
            }
        }
    }
}

impl Stream {
    fn break_off(self) {
        match self {
            // Whoever waits hears that nobody is there any more.
            Self::Opening(_) => {}
            Self::Open { breaks, .. } => {
                let _ = breaks.send(());
            }
        }
    }
}

/// Tells the daemon when a connection is over, unless that came from there.
struct Kept {
    id: StreamId,
    tunnel: Tunnel,
}

impl Kept {
    /// The browser has said everything.
    fn end(&mut self) {
        let state = self.tunnel.state();
        let stream = state.streams.get(&self.id);
        let has_both = matches!(stream, Some(Stream::Open { came: None, .. }));
        drop(state);
        self.close(if has_both {
            Reason::Normal
        } else {
            Reason::Reset
        });
    }

    fn close(&mut self, reason: Reason) {
        let mut state = self.tunnel.state();
        let known = state.streams.remove(&self.id);
        if known.is_some() {
            let stream = self.id;
            state.tell(&Frame::Close { stream, reason });
        }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.close(Reason::Reset);
    }
}

/// An open connection to somewhere.
pub(crate) struct Connection {
    kept: Kept,
    open: Open,
}

impl Connection {
    /// Carries everything between it and the browser until one of them ends.
    pub async fn carry(self, browser: impl AsyncRead + AsyncWrite + Unpin) {
        let Self { mut kept, open } = self;
        let Open {
            out,
            mut came,
            breaks,
        } = open;
        let (id, tunnel) = (kept.id, kept.tunnel.clone());
        let limits = tunnel.0.limits;
        let (mut from, mut to) = tokio::io::split(browser);
        let largest = size(limits.largest_frame).min(LARGEST);
        let going = async {
            let mut bytes = vec![0; LARGEST];
            loop {
                let count = from.read(&mut bytes).await?;
                if count == 0 {
                    tunnel.state().tell_of(id, &Frame::HalfClose(id));
                    return io::Result::Ok(());
                }
                let mut rest = &bytes[..count];
                while !rest.is_empty() {
                    let mine = take(&out, rest.len().min(largest)).await;
                    if mine == 0 {
                        // The other side is gone, and only the browser's end is left to wait for.
                        break;
                    }
                    let count = take(&tunnel.0.out, mine).await;
                    out.add_permits(mine - count);
                    let (data, after) = rest.split_at(count);
                    let stream = id;
                    tunnel.state().tell_of(id, &Frame::Data { stream, data });
                    rest = after;
                }
            }
        };
        let coming = async {
            let mut uncredited = 0;
            while let Some(news) = came.recv().await {
                to.write_all(&news.bytes).await?;
                uncredited += news.bytes.len();
                drop(news);
                if let Some(bytes) = due(&mut uncredited, limits.window) {
                    let stream = Some(id);
                    tunnel.state().tell_of(id, &Frame::Credit { stream, bytes });
                }
            }
            to.shutdown().await
        };
        let carried = async {
            let (mut going, mut coming) = (pin!(going), pin!(coming));
            tokio::select! {
                sent = &mut going => {
                    if sent.is_ok() {
                        // A browser that says nothing more does not listen either. It only gets what came already.
                        kept.end();
                        let _ = coming.await;
                    }
                }
                written = &mut coming => {
                    if written.is_ok() && going.await.is_ok() {
                        kept.end();
                    }
                }
            }
        };
        let broken = async {
            if breaks.await.is_err() {
                // It ended well, and the rest is on its way.
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            () = broken => {}
            () = carried => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::*;

    type Ends = (
        mpsc::UnboundedSender<Vec<u8>>,
        mpsc::UnboundedReceiver<Vec<u8>>,
    );

    fn start() -> (Tunnel, Ends) {
        let (to, hears) = mpsc::unbounded_channel();
        let (says, from) = mpsc::unbounded_channel();
        let limits = Limits {
            largest_frame: 1000,
            window: 1000,
            whole_window: 1000,
        };
        let (tunnel, running) = Tunnel::new(Wire { limits, to, from }, Patience::default());
        tokio::spawn(running);
        (tunnel, (says, hears))
    }

    fn somewhere() -> Destination {
        let (host, port) = ("localhost".into(), NonZeroU16::new(80).unwrap());
        Destination { host, port }
    }

    #[tokio::test(start_paused = true)]
    async fn a_daemon_that_says_nothing_is_gone() {
        let (tunnel, (says, mut hears)) = start();
        let started = Instant::now();
        let ping = Frame::Ping(&[]).write();
        assert_eq!(hears.recv().await, ping);
        assert_eq!(started.elapsed(), Duration::from_secs(15));
        says.send(Told::Pong(&[]).write()).unwrap();
        assert_eq!(hears.recv().await, ping);
        assert_eq!(hears.recv().await, None);
        assert_eq!(started.elapsed(), Duration::from_secs(45));
        assert!(tunnel.has_ended());
        let refused = tunnel.open(&somewhere()).await.err();
        assert_eq!(refused, Some(Reason::HostUnreachable));
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_does_not_open_is_given_up() {
        let (tunnel, (says, mut hears)) = start();
        let somewhere = somewhere();
        let opening = tunnel.open(&somewhere);
        // The daemon still says something, so only this connection has a problem.
        let talking = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            says.send(Told::Pong(&[]).write()).unwrap();
        };
        let (opened, ()) = tokio::join!(opening, talking);
        assert_eq!(opened.err(), Some(Reason::Timeout));
        assert!(!tunnel.has_ended());
        let (stream, reason) = (StreamId(NonZeroU32::MIN), Reason::Timeout);
        let close = Frame::Close { stream, reason }.write();
        while hears.recv().await != close {}

        let opened = tunnel.open(&somewhere).await;
        assert_eq!(opened.err(), Some(Reason::Timeout));
        assert!(tunnel.has_ended(), "the daemon said nothing at all");
    }
}
