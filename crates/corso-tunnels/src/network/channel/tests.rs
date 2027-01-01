use std::convert::Infallible;

use futures_util::{sink, stream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::*;

/// The front of each frame.
const HEADER: usize = 16;

fn id(number: u32) -> StreamId {
    StreamId(NonZeroU32::new(number).unwrap())
}

fn frame(frame: Frame) -> Vec<u8> {
    frame.write().expect("a client may say it")
}

fn open(stream: u32, host: &str, port: u16) -> Vec<u8> {
    let (stream, port) = (id(stream), NonZeroU16::new(port).unwrap());
    frame(Frame::Open { stream, host, port })
}

fn ping(bytes: &[u8]) -> Vec<u8> {
    frame(Frame::Ping(bytes))
}

fn data(stream: u32, data: &[u8]) -> Vec<u8> {
    let stream = id(stream);
    frame(Frame::Data { stream, data })
}

fn credit(stream: u32, bytes: u32) -> Vec<u8> {
    let stream = NonZeroU32::new(stream).map(StreamId);
    let bytes = NonZeroU32::new(bytes).unwrap();
    frame(Frame::Credit { stream, bytes })
}

fn half_close(stream: u32) -> Vec<u8> {
    frame(Frame::HalfClose(id(stream)))
}

fn close(stream: u32) -> Vec<u8> {
    let (stream, reason) = (id(stream), Reason::Normal);
    frame(Frame::Close { stream, reason })
}

/// A client of a tunnel.
struct Client {
    /// `None` is a message that is no frame.
    says: mpsc::UnboundedSender<Option<Vec<u8>>>,
    hears: mpsc::Receiver<Vec<u8>>,
    leaves: Option<oneshot::Sender<Close>>,
    tunnel: JoinHandle<End>,
}

impl Client {
    fn new(limits: Limits) -> Self {
        Self::taking(limits, 10_000)
    }

    /// Takes so many frames before it looks at one.
    fn taking(limits: Limits, frames: usize) -> Self {
        let (says, from) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
        let (to, hears) = mpsc::channel(frames);
        let (leaves, left) = oneshot::channel();
        let from = stream::unfold(from, async |mut from| Some((from.recv().await?, from)));
        let to = sink::unfold(to, async |to: mpsc::Sender<_>, bytes| {
            let _ = to.send(bytes).await;
            Ok::<_, Infallible>(to)
        });
        let ends = async {
            match left.await {
                Ok(close) => close,
                Err(_) => std::future::pending().await,
            }
        };
        let tunnel = tokio::spawn(serve(from, to, limits, ends));
        Self {
            says,
            hears,
            leaves: Some(leaves),
            tunnel,
        }
    }

    fn say(&self, frame: Vec<u8>) {
        self.says.send(Some(frame)).unwrap();
    }

    async fn hear(&mut self) -> Vec<u8> {
        let heard = timeout(Duration::from_secs(5), self.hears.recv()).await;
        heard.expect("the daemon says something").expect("it lives")
    }

    async fn expect(&mut self, told: Told<'_>) {
        assert_eq!(self.hear().await, told.write());
    }

    async fn expect_close(&mut self, stream: u32, reason: Reason, message: &str) {
        let (stream, message) = (id(stream), Some(message));
        self.expect(Told::Close {
            stream,
            reason,
            message,
        })
        .await;
    }

    async fn open(&mut self, stream: u32, port: u16, window: u32) {
        self.say(open(stream, "127.0.0.1", port));
        let stream = id(stream);
        self.expect(Told::Opened { stream, window }).await;
    }

    /// Collects so many bytes of a connection, or all of them.
    async fn collect(&mut self, stream: u32, most: usize) -> Vec<u8> {
        let mut all = Vec::new();
        while all.len() < most {
            let frame = self.hear().await;
            if frame == half_close(stream) {
                break;
            }
            let bytes = frame[HEADER..].to_vec();
            assert_eq!(frame, data(stream, &bytes), "only data comes");
            all.extend(bytes);
        }
        all
    }

    async fn end(self) -> End {
        let end = timeout(Duration::from_secs(5), self.tunnel).await;
        match end.expect("the tunnel ends").unwrap() {
            // The log is the caller's part.
            End::Closed(close) => End::Closed(Close {
                note: None,
                ..close
            }),
            end => end,
        }
    }
}

async fn target() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn small() -> Limits {
    Limits {
        window: 8 * 1024,
        whole_window: 8 * 1024,
        ..Limits::default()
    }
}

fn pattern(length: usize) -> Vec<u8> {
    (0..=250).cycle().take(length).collect()
}

/// Nothing comes for a moment.
async fn is_quiet(client: &mut Client) -> bool {
    let heard = timeout(Duration::from_millis(100), client.hears.recv()).await;
    heard.is_err()
}

#[tokio::test]
async fn carries_both_directions_and_the_end_of_each() {
    let (listener, port) = target().await;
    let echo = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut all = b"echo:".to_vec();
        tcp.read_to_end(&mut all).await.unwrap();
        tcp.write_all(&all).await.unwrap();
    });
    let mut client = Client::new(Limits::default());
    client.say(ping(&[1, 2, 3, 4]));
    client.expect(Told::Pong(&[1, 2, 3, 4])).await;
    client.open(1, port, 512 * 1024).await;
    client.say(data(1, b"hello half-close"));
    client.say(half_close(1));
    let all = client.collect(1, usize::MAX).await;
    assert_eq!(all, b"echo:hello half-close");
    echo.await.unwrap();

    // The connection is forgotten now, so its number is free.
    let (_listener, port) = target().await;
    client.open(1, port, 512 * 1024).await;
}

#[tokio::test]
async fn sends_no_more_than_the_client_takes() {
    let (listener, port) = target().await;
    let expected = pattern(24 * 1024);
    let sent = expected.clone();
    tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(&sent).await.unwrap();
    });
    let mut client = Client::new(small());
    client.open(1, port, 8 * 1024).await;
    let mut all = client.collect(1, 8 * 1024).await;
    assert_eq!(all.len(), 8 * 1024);
    assert!(is_quiet(&mut client).await);
    client.say(credit(0, 16 * 1024));
    assert!(is_quiet(&mut client).await, "this connection has no credit");
    client.say(credit(1, 16 * 1024));
    all.extend(client.collect(1, usize::MAX).await);
    assert!(all == expected);
}

#[tokio::test]
async fn asks_for_more_once_the_other_side_took_it() {
    let (listener, port) = target().await;
    let taken = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut all = Vec::new();
        tcp.read_to_end(&mut all).await.unwrap();
        all
    });
    let mut client = Client::new(small());
    client.open(1, port, 8 * 1024).await;
    let all = pattern(32 * 1024);
    for part in all.chunks(4 * 1024) {
        client.say(data(1, part));
        let bytes = 4 * 1024;
        let stream = Some(id(1));
        client.expect(Told::Credit { stream, bytes }).await;
        let stream = None;
        client.expect(Told::Credit { stream, bytes }).await;
    }
    client.say(half_close(1));
    assert!(taken.await.unwrap() == all);
}

#[tokio::test]
async fn what_had_to_wait_still_arrives_before_the_end() {
    let (listener, port) = target().await;
    let mut client = Client::new(Limits::default());
    client.open(1, port, 512 * 1024).await;
    let (mut tcp, _) = listener.accept().await.unwrap();
    // More than the system holds for a side that does not read.
    let part = pattern(64 * 1024);
    let mut sent = 0;
    let mut allowed = 512 * 1024;
    while sent + part.len() <= allowed {
        client.say(data(1, &part));
        sent += part.len();
        while let Ok(Some(frame)) = timeout(Duration::from_millis(30), client.hears.recv()).await {
            if frame[4..8] == [0, 0, 0, 1] {
                let bytes = frame[HEADER..].try_into().unwrap();
                allowed += usize::try_from(u32::from_be_bytes(bytes)).unwrap();
            }
        }
        // It holds more on some systems than on others.
        if sent > 64 * 1024 * 1024 {
            break;
        }
    }
    client.say(half_close(1));
    let mut all = Vec::new();
    tcp.read_to_end(&mut all).await.unwrap();
    assert_eq!(all.len(), sent);
    assert!(all.chunks(part.len()).all(|one| one == part));
}

#[tokio::test]
async fn too_much_at_once_ends_the_connection_or_the_tunnel() {
    let (_listener, port) = target().await;
    let limits = Limits {
        window: 1024,
        ..small()
    };
    let mut client = Client::new(limits);
    client.open(1, port, 1024).await;
    client.say(data(1, &[0; 1025]));
    let message = "Stream 1 receive window exceeded";
    client
        .expect_close(1, Reason::FlowControlError, message)
        .await;
    client.open(2, port, 1024).await;
    client.say(data(2, &[0; 8 * 1024 + 1]));
    let expected = Close::new(1008, "Connection receive window exceeded");
    assert_eq!(client.end().await, End::Closed(expected));

    let mut client = Client::new(limits);
    client.open(1, port, 1024).await;
    client.say(credit(1, 0x7fff_ffff));
    let message = "Stream 1 send window overflow";
    client
        .expect_close(1, Reason::FlowControlError, message)
        .await;
    client.say(credit(0, 0x7fff_ffff));
    let expected = Close::new(1008, "Connection send window overflow");
    assert_eq!(client.end().await, End::Closed(expected));
}

#[tokio::test]
async fn refuses_what_does_not_fit() {
    let (_listener, port) = target().await;
    let limits = Limits {
        connections: 2,
        ..Limits::default()
    };
    let mut client = Client::new(limits);
    client.say(open(99, "169.254.169.254", 80));
    let message = "Destination address is blocked by daemon tunnel policy: 169.254.169.254";
    client.expect_close(99, Reason::PolicyDenied, message).await;
    client.open(1, port, limits.window).await;
    client.open(2, port, limits.window).await;
    client.say(open(3, "127.0.0.1", port));
    let message = "Max concurrent streams (2) exceeded";
    client
        .expect_close(3, Reason::StreamLimitExceeded, message)
        .await;
    client.say(open(2, "127.0.0.1", port));
    client
        .expect_close(2, Reason::ProtocolError, "Duplicate streamId 2")
        .await;
    client.say(data(7, b"a"));
    let message = "Data for unknown or unopened stream 7";
    client.expect_close(7, Reason::ProtocolError, message).await;
    client.say(half_close(1));
    client.say(data(1, b"a"));
    let message = "Data received after HalfClose on stream 1";
    client.expect_close(1, Reason::ProtocolError, message).await;
    // These come when a connection is gone already.
    client.say(credit(7, 1));
    client.say(half_close(7));
    client.say(close(7));
    assert!(is_quiet(&mut client).await);
}

#[tokio::test]
async fn says_why_there_is_no_connection() {
    // It is taken but nobody listens there, so no other test can do so meanwhile.
    let held = TcpSocket::new_v4().unwrap();
    held.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let port = held.local_addr().unwrap().port();
    let mut client = Client::new(Limits::default());
    client.say(open(1, "127.0.0.1", port));
    let message = format!("connect ECONNREFUSED 127.0.0.1:{port}");
    client
        .expect_close(1, Reason::ConnectRefused, &message)
        .await;
}

#[tokio::test]
async fn a_broken_rule_ends_the_tunnel() {
    let opened = Told::Opened {
        stream: id(1),
        window: 1,
    };
    let cases = [
        (None, "Expected binary tunnel frame"),
        (Some(vec![1]), "Expected at least 16 bytes, got 1"),
        (Some(opened.write()), "Unexpected Opened frame from client"),
    ];
    for (message, reason) in cases {
        let client = Client::new(Limits::default());
        client.says.send(message).unwrap();
        assert_eq!(client.end().await, End::Closed(Close::new(1002, reason)));
    }
}

#[tokio::test]
async fn a_silent_client_loses_its_connections() {
    let (listener, port) = target().await;
    let limits = Limits {
        silence: Duration::from_millis(400),
        look: Duration::from_millis(20),
        ..Limits::default()
    };
    let mut client = Client::new(limits);
    client.open(1, port, limits.window).await;
    let (mut tcp, _) = listener.accept().await.unwrap();
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        client.say(ping(b""));
        client.expect(Told::Pong(b"")).await;
    }
    let expected = Close::new(1001, "Tunnel liveness timeout");
    assert_eq!(client.end().await, End::Closed(expected));
    assert_eq!(tcp.read(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn the_connections_end_with_the_tunnel() {
    let (listener, port) = target().await;
    let mut client = Client::new(Limits::default());
    client.open(1, port, 512 * 1024).await;
    let (mut tcp, _) = listener.accept().await.unwrap();
    let close = Close::new(1001, "Server shutting down");
    client.leaves.take().unwrap().send(close.clone()).unwrap();
    assert_eq!(client.end().await, End::Closed(close));
    assert_eq!(tcp.read(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn a_client_that_takes_nothing_is_let_go() {
    let limits = Limits {
        waiting: 1000,
        ..Limits::default()
    };
    let client = Client::taking(limits, 1);
    for _ in 0..100 {
        client.say(ping(&[0; 64]));
    }
    // Kept, because the client is still there.
    let Client { hears, tunnel, .. } = client;
    let end = timeout(Duration::from_secs(5), tunnel).await;
    assert_eq!(end.unwrap().unwrap(), End::Full);
    drop(hears);
}
