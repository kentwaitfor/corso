//! One tunnel: all connections that a client has over one WebSocket.
//!
//! Each side may send only as many bytes as the other one has asked for, for each connection and for all together. So
//! a slow connection holds up neither the others nor the memory.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::num::{NonZeroU16, NonZeroU32};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use corso_tunnel_frames::{Frame, LARGEST, Reason, StreamId, Told};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

use super::connection::{self, News, Work, reason_of, said};

/// More credit than this is a mistake of the client.
const MOST_CREDIT: usize = 0x7fff_ffff;
/// How long the last frames may take before the farewell.
const LAST_FRAMES: Duration = Duration::from_secs(1);

/// How a tunnel behaves. The usual values are Paseo's.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// How many connections there can be at the same time.
    pub connections: usize,
    /// How many bytes each side may send of a connection before the other asks for more.
    pub window: u32,
    /// The same for all connections together.
    pub whole_window: u32,
    /// How long it may take to connect.
    pub patience: Duration,
    /// How long a client may say nothing.
    pub silence: Duration,
    /// How often somebody looks at that.
    pub look: Duration,
    /// How many bytes can wait for a client that takes nothing.
    pub waiting: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: 256,
            window: 512 * 1024,
            whole_window: 4 * 1024 * 1024,
            patience: Duration::from_secs(15),
            silence: Duration::from_secs(45),
            look: Duration::from_secs(15),
            waiting: 64 * 1024 * 1024,
        }
    }
}

impl Limits {
    /// The most that one frame carries of a connection.
    pub const LARGEST_FRAME: usize = LARGEST;
}

/// How the daemon ends a tunnel, as the client hears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Close {
    pub code: u16,
    pub reason: String,
    /// What the log says about it, if that is more than usual.
    pub note: Option<&'static str>,
}

impl Close {
    pub fn new(code: u16, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            code,
            reason,
            note: None,
        }
    }

    fn noted(self, note: &'static str) -> Self {
        Self {
            note: Some(note),
            ..self
        }
    }
}

/// How a tunnel ended.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The client is gone.
    Gone,
    /// The client took nothing for too long, so it would not hear a farewell.
    Full,
    /// The client has to hear this.
    Closed(Close),
}

/// A connection of the client.
struct Connection {
    /// The client can use its number again later.
    key: u64,
    /// `None` until it is open.
    tcp: Option<Arc<TcpStream>>,
    /// Runs it. All of it ends when the connection is forgotten.
    task: AbortHandle,
    more: Arc<Notify>,
    /// `None` once the client sends nothing more.
    to_wait: Option<mpsc::UnboundedSender<Vec<u8>>>,
    /// How many bytes the client still takes, and how many it may still send.
    out: usize,
    into: usize,
    /// What went out since the client last heard that it may send more.
    uncredited: usize,
    /// What the client sent and the other side did not take yet.
    unwritten: usize,
    /// What the client does not take yet.
    came: VecDeque<Vec<u8>>,
    /// The other side sends nothing more, and whether the client knows.
    has_ended: bool,
    has_told: bool,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a connection tells, with its number and key.
type Letter = (StreamId, u64, News);

/// What goes to the client.
struct Outgoing {
    queue: mpsc::UnboundedSender<Vec<u8>>,
    held: Arc<AtomicUsize>,
    most: usize,
}

impl Outgoing {
    fn tell(&self, told: &Told) -> Result<(), End> {
        let bytes = told.write();
        let held = self.held.fetch_add(bytes.len(), Ordering::Relaxed);
        if held + bytes.len() > self.most {
            return Err(End::Full);
        }
        self.queue.send(bytes).map_err(|_| End::Gone)
    }

    fn close(&self, stream: StreamId, reason: Reason, message: &str) -> Result<(), End> {
        self.tell(&Told::Close {
            stream,
            reason,
            message: Some(message).filter(|message| !message.is_empty()),
        })
    }
}

struct Tunnel {
    limits: Limits,
    connections: BTreeMap<StreamId, Connection>,
    keys: u64,
    letters: mpsc::UnboundedSender<Letter>,
    outgoing: Outgoing,
    /// The same as in each connection, for all together.
    out: usize,
    into: usize,
    uncredited: usize,
}

/// Carries connections until the client leaves, breaks a rule or has to go. `from` gives what the client sends, with
/// `None` for what is no frame. The client has been told the [`Limits`] before.
pub async fn serve<E>(
    from: impl Stream<Item = Option<impl AsRef<[u8]>>>,
    to: impl Sink<Vec<u8>, Error = E>,
    limits: Limits,
    ends: impl Future<Output = Close>,
) -> End {
    let (letters, mut news) = mpsc::unbounded_channel();
    let (queue, mut waiting) = mpsc::unbounded_channel::<Vec<u8>>();
    let held = Arc::new(AtomicUsize::new(0));
    let mut tunnel = Tunnel {
        limits,
        connections: BTreeMap::new(),
        keys: 0,
        letters,
        outgoing: Outgoing {
            queue,
            held: Arc::clone(&held),
            most: limits.waiting,
        },
        out: size(limits.whole_window),
        into: size(limits.whole_window),
        uncredited: 0,
    };
    let writing = async {
        let mut to = pin!(to);
        while let Some(bytes) = waiting.recv().await {
            let length = bytes.len();
            if to.send(bytes).await.is_err() {
                return;
            }
            held.fetch_sub(length, Ordering::Relaxed);
        }
    };
    let (mut from, mut ends, mut writing) = (pin!(from), pin!(ends), pin!(writing));
    let mut heard = Instant::now();
    let mut looks = interval(limits.look);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let step = tokio::select! {
            close = &mut ends => Err(End::Closed(close)),
            () = &mut writing => Err(End::Gone),
            message = from.next() => match message {
                None => Err(End::Gone),
                Some(None) => {
                    let note = "Received non-binary frame on active tunnel socket; closing";
                    let why = Close::new(1002, "Expected binary tunnel frame");
                    Err(End::Closed(why.noted(note)))
                }
                Some(Some(bytes)) => match Frame::read(bytes.as_ref()) {
                    Ok(frame) => {
                        heard = Instant::now();
                        tunnel.take(frame)
                    }
                    Err(error) => {
                        let why = Close::new(1002, error.to_string());
                        let note = "Malformed tunnel frame; closing tunnel";
                        Err(End::Closed(why.noted(note)))
                    }
                },
            },
            // The tunnel holds a sender, so there is always another one.
            Some((stream, key, news)) = news.recv() => tunnel.hear(stream, key, news),
            _ = looks.tick() => match heard.elapsed() >= limits.silence {
                true => {
                    let why = Close::new(1001, "Tunnel liveness timeout");
                    let note = "Closing idle network tunnel session after liveness timeout";
                    Err(End::Closed(why.noted(note)))
                }
                false => Ok(()),
            },
        };
        if let Err(end) = step {
            // All connections end here.
            drop(tunnel);
            if let End::Closed(_) = end {
                // What was said before still goes out, unless the client takes nothing.
                let _ = timeout(LAST_FRAMES, writing).await;
            }
            return end;
        }
    }
}

fn size(window: u32) -> usize {
    usize::try_from(window).unwrap_or(usize::MAX)
}

/// Asks for as much again once a quarter of the window is used up.
fn due(uncredited: &mut usize, window: u32) -> Option<u32> {
    let is_due = *uncredited >= (size(window) / 4).max(1);
    is_due.then(|| u32::try_from(std::mem::take(uncredited)).unwrap_or(u32::MAX))
}

impl Tunnel {
    fn take(&mut self, frame: Frame) -> Result<(), End> {
        match frame {
            Frame::Ping(bytes) => self.outgoing.tell(&Told::Pong(bytes)),
            Frame::Pong(_) => Ok(()),
            Frame::Open { stream, host, port } => self.open(stream, host.to_owned(), port),
            Frame::Data { stream, data } => self.data(stream, data),
            Frame::Credit { stream, bytes } => self.credit(stream, bytes),
            Frame::HalfClose(stream) => {
                self.half_close(stream);
                Ok(())
            }
            Frame::Close { stream, .. } => self.forget(stream),
            Frame::Opened => {
                let why = "Unexpected Opened frame from client";
                Err(End::Closed(Close::new(1002, why)))
            }
        }
    }

    fn open(&mut self, stream: StreamId, host: String, port: NonZeroU16) -> Result<(), End> {
        if self.connections.contains_key(&stream) {
            let why = format!("Duplicate streamId {stream}");
            return self.outgoing.close(stream, Reason::ProtocolError, &why);
        }
        let most = self.limits.connections;
        if self.connections.len() >= most {
            let why = format!("Max concurrent streams ({most}) exceeded");
            let reason = Reason::StreamLimitExceeded;
            return self.outgoing.close(stream, reason, &why);
        }
        self.keys += 1;
        let (key, letters) = (self.keys, self.letters.clone());
        let (to_wait, waiting) = mpsc::unbounded_channel();
        let more = Arc::<Notify>::default();
        let work = Work {
            waiting,
            more: Arc::clone(&more),
            patience: self.limits.patience,
        };
        let tell = move |news| {
            // Nobody hears it once the tunnel is gone.
            let _ = letters.send((stream, key, news));
        };
        let task = tokio::spawn(connection::run(host, port, work, tell)).abort_handle();
        let window = size(self.limits.window);
        let new = Connection {
            key,
            tcp: None,
            task,
            more,
            to_wait: Some(to_wait),
            out: window,
            into: window,
            uncredited: 0,
            unwritten: 0,
            came: VecDeque::new(),
            has_ended: false,
            has_told: false,
        };
        self.connections.insert(stream, new);
        Ok(())
    }

    /// Takes news of a connection, unless it is forgotten already.
    fn hear(&mut self, stream: StreamId, key: u64, news: News) -> Result<(), End> {
        let known = self.connections.get_mut(&stream);
        let Some(connection) = known.filter(|connection| connection.key == key) else {
            return Ok(());
        };
        match news {
            News::Opened(tcp) => {
                connection.tcp = Some(tcp);
                let window = self.limits.window;
                self.outgoing.tell(&Told::Opened { stream, window })
            }
            News::Came(bytes) => {
                connection.came.push_back(bytes);
                self.flush(stream)
            }
            News::Ended => {
                connection.has_ended = true;
                self.flush(stream)
            }
            News::Went(count) => {
                connection.unwritten -= count;
                self.went_out(stream, count)?;
                self.finish(stream);
                Ok(())
            }
            News::Failed { reason, message } => {
                self.forget(stream)?;
                self.outgoing.close(stream, reason, &message)
            }
        }
    }

    /// Sends the client what it takes.
    fn flush(&mut self, stream: StreamId) -> Result<(), End> {
        let Some(connection) = self.connections.get_mut(&stream) else {
            return Ok(());
        };
        while let Some(bytes) = connection.came.front_mut() {
            let most = LARGEST.min(connection.out).min(self.out);
            if most == 0 {
                return Ok(());
            }
            let count = bytes.len().min(most);
            let data = &bytes[..count];
            self.outgoing.tell(&Told::Data { stream, data })?;
            connection.out -= count;
            self.out -= count;
            match count == bytes.len() {
                true => {
                    connection.came.pop_front();
                    connection.more.notify_one();
                }
                false => {
                    bytes.drain(..count);
                }
            }
        }
        if connection.has_ended && !connection.has_told {
            connection.has_told = true;
            self.outgoing.tell(&Told::HalfClose(stream))?;
            self.finish(stream);
        }
        Ok(())
    }

    fn data(&mut self, stream: StreamId, data: &[u8]) -> Result<(), End> {
        let known = self.connections.get_mut(&stream);
        let open = known.and_then(|it| Some((it.tcp.clone()?, it)));
        let Some((tcp, connection)) = open else {
            let why = format!("Data for unknown or unopened stream {stream}");
            return self.outgoing.close(stream, Reason::ProtocolError, &why);
        };
        let Some(to_wait) = &connection.to_wait else {
            self.forget(stream)?;
            let why = format!("Data received after HalfClose on stream {stream}");
            return self.outgoing.close(stream, Reason::ProtocolError, &why);
        };
        if data.len() > self.into {
            let why = "Connection receive window exceeded";
            return Err(End::Closed(Close::new(1008, why)));
        }
        if data.len() > connection.into {
            self.forget(stream)?;
            let why = format!("Stream {stream} receive window exceeded");
            return self.outgoing.close(stream, Reason::FlowControlError, &why);
        }
        connection.into -= data.len();
        self.into -= data.len();
        // What fits goes out at once, so that it is on its way also if the client closes right after it.
        let mut went = 0;
        while went < data.len() && connection.unwritten == 0 {
            match tcp.try_write(&data[went..]) {
                Ok(count) => went += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    self.forget(stream)?;
                    let message = said("write", &error);
                    return self.outgoing.close(stream, reason_of(&error), &message);
                }
            }
        }
        let rest = &data[went..];
        if !rest.is_empty() {
            connection.unwritten += rest.len();
            // If its task is over, news of that is on the way.
            let _ = to_wait.send(rest.to_vec());
        }
        self.went_out(stream, went)
    }

    /// Asks the client for more once enough of what it sent went out.
    fn went_out(&mut self, stream: StreamId, count: usize) -> Result<(), End> {
        self.uncredited += count;
        if let Some(connection) = self.connections.get_mut(&stream) {
            connection.uncredited += count;
            if let Some(bytes) = due(&mut connection.uncredited, self.limits.window) {
                connection.into += size(bytes);
                let stream = Some(stream);
                self.outgoing.tell(&Told::Credit { stream, bytes })?;
            }
        }
        if let Some(bytes) = due(&mut self.uncredited, self.limits.whole_window) {
            self.into += size(bytes);
            let stream = None;
            self.outgoing.tell(&Told::Credit { stream, bytes })?;
        }
        Ok(())
    }

    fn credit(&mut self, stream: Option<StreamId>, bytes: NonZeroU32) -> Result<(), End> {
        let bytes = size(bytes.get());
        let Some(stream) = stream else {
            self.out += bytes;
            if self.out > MOST_CREDIT {
                let why = "Connection send window overflow";
                return Err(End::Closed(Close::new(1008, why)));
            }
            let all: Vec<_> = self.connections.keys().copied().collect();
            for stream in all {
                if self.out == 0 {
                    break;
                }
                self.flush(stream)?;
            }
            return Ok(());
        };
        let known = self.connections.get_mut(&stream);
        let Some(connection) = known.filter(|connection| connection.tcp.is_some()) else {
            // It is gone in the meantime.
            return Ok(());
        };
        connection.out += bytes;
        if connection.out > MOST_CREDIT {
            self.forget(stream)?;
            let why = format!("Stream {stream} send window overflow");
            return self.outgoing.close(stream, Reason::FlowControlError, &why);
        }
        self.flush(stream)
    }

    fn half_close(&mut self, stream: StreamId) {
        let known = self.connections.get_mut(&stream);
        let Some(connection) = known.filter(|connection| connection.tcp.is_some()) else {
            return;
        };
        connection.to_wait = None;
        self.finish(stream);
    }

    /// Forgets a connection on which both sides are done.
    fn finish(&mut self, stream: StreamId) {
        let is_done = |it: &Connection| it.to_wait.is_none() && it.has_told && it.unwritten == 0;
        if self.connections.get(&stream).is_some_and(is_done) {
            self.connections.remove(&stream);
        }
    }

    fn forget(&mut self, stream: StreamId) -> Result<(), End> {
        let Some(connection) = self.connections.remove(&stream) else {
            return Ok(());
        };
        // What was still on its way does not count against the others.
        self.went_out(stream, connection.unwritten)
    }
}

#[cfg(test)]
mod tests;
