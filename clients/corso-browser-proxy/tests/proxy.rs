//! A browser, the proxy, and a stand-in for the daemon at the other end of the tunnel.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Mutex;
use std::time::Duration;

use corso_browser_proxy::owner::{Owner, SameUser};
use corso_browser_proxy::tunnel::{Limits, Way, Wire};
use corso_browser_proxy::{Proxy, Status};
use corso_tunnel_frames::{Frame, Reason, StreamId, Told};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::time::timeout;

const LIMITS: Limits = Limits {
    largest_frame: 64 * 1024,
    window: 512 * 1024,
    whole_window: 4 * 1024 * 1024,
};

/// The daemon's end of a tunnel.
struct Daemon {
    says: UnboundedSender<Vec<u8>>,
    hears: UnboundedReceiver<Vec<u8>>,
}

/// Gives the test the other end of each tunnel, or fails with what the test says.
struct Tunnels {
    limits: Limits,
    opened: UnboundedSender<Daemon>,
    fails: Mutex<Vec<&'static str>>,
}

impl Way for Tunnels {
    async fn open(&self) -> Result<Wire, String> {
        if let Some(why) = self.fails.lock().unwrap().pop() {
            return Err(why.into());
        }
        let (to, hears) = unbounded_channel();
        let (says, from) = unbounded_channel();
        let _ = self.opened.send(Daemon { says, hears });
        let limits = self.limits;
        Ok(Wire { limits, to, from })
    }
}

struct Nobody;

impl Owner for Nobody {
    async fn may_enter(&self, _: SocketAddr, _: SocketAddr) -> bool {
        false
    }
}

async fn soon<T>(what: impl Future<Output = T>) -> T {
    let waited = timeout(Duration::from_secs(5), what).await;
    waited.expect("it comes soon")
}

async fn start(limits: Limits, fails: &[&'static str]) -> (Proxy, UnboundedReceiver<Daemon>) {
    let (opened, daemons) = unbounded_channel();
    let fails = Mutex::new(fails.to_vec());
    let way = Tunnels {
        limits,
        opened,
        fails,
    };
    (Proxy::start(way, SameUser).await.unwrap(), daemons)
}

fn id(number: u32) -> StreamId {
    StreamId(NonZeroU32::new(number).unwrap())
}

impl Daemon {
    fn say(&self, told: Told) {
        self.says.send(told.write()).unwrap();
    }

    async fn hear(&mut self) -> Vec<u8> {
        soon(self.hears.recv()).await.expect("the tunnel is open")
    }

    async fn expect(&mut self, frame: Frame<'_>) {
        assert_eq!(Frame::read(&self.hear().await).unwrap(), frame);
    }

    /// Takes the next connection, and says how it went.
    async fn open(&mut self, number: u32, window: u32) {
        let bytes = self.hear().await;
        let port = NonZeroU16::new(8080).unwrap();
        let stream = id(number);
        let host = "localhost";
        assert_eq!(
            Frame::read(&bytes).unwrap(),
            Frame::Open { stream, host, port }
        );
        self.say(Told::Opened { stream, window });
    }

    /// Everything of one connection until it has so many bytes.
    async fn data(&mut self, count: usize) -> Vec<u8> {
        let mut all = Vec::new();
        while all.len() < count {
            let bytes = self.hear().await;
            match Frame::read(&bytes).unwrap() {
                Frame::Data { data, .. } => all.extend_from_slice(data),
                other => panic!("no data but {other:?}"),
            }
        }
        all
    }

    fn is_quiet(&mut self) -> bool {
        self.hears.try_recv().is_err()
    }
}

/// Asks the proxy for `localhost:8080`, like Chromium does.
async fn ask(proxy: &Proxy) -> TcpStream {
    let port = proxy.port().get();
    let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    browser.write_all(&[5, 1, 0]).await.unwrap();
    let wish = [&[5, 1, 0, 3, 9][..], b"localhost", &8080_u16.to_be_bytes()];
    browser.write_all(&wish.concat()).await.unwrap();
    browser
}

async fn read(browser: &mut TcpStream, count: usize) -> Vec<u8> {
    let mut bytes = vec![0; count];
    soon(browser.read_exact(&mut bytes)).await.unwrap();
    bytes
}

/// What the browser hears about its wish.
async fn reply(browser: &mut TcpStream) -> u8 {
    let heard = read(browser, 12).await;
    assert_eq!(heard[..3], [5, 0, 5]);
    assert_eq!(heard[4..], [0, 1, 0, 0, 0, 0, 0, 0]);
    heard[3]
}

async fn until(status: &mut watch::Receiver<Status>, wanted: Status) {
    let came = soon(status.wait_for(|status| *status == wanted)).await;
    came.unwrap();
}

#[tokio::test]
async fn a_page_reaches_the_other_computer() {
    let (proxy, mut daemons) = start(LIMITS, &[]).await;
    assert_eq!(*proxy.status().borrow(), Status::Idle);
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    assert_eq!(*proxy.status().borrow(), Status::Up);
    browser.write_all(b"GET /").await.unwrap();
    assert_eq!(daemon.data(5).await, b"GET /");
    let (stream, data) = (id(1), &b"hello"[..]);
    daemon.say(Told::Data { stream, data });
    daemon.say(Told::HalfClose(stream));
    let mut all = Vec::new();
    soon(browser.read_to_end(&mut all)).await.unwrap();
    assert_eq!(all, b"hello");
    drop(browser);
    daemon.expect(Frame::HalfClose(stream)).await;
    let reason = Reason::Normal;
    daemon.expect(Frame::Close { stream, reason }).await;

    // The next one goes through the same tunnel.
    let mut browser = ask(&proxy).await;
    daemon.open(2, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    assert!(daemons.try_recv().is_err());
}

#[tokio::test]
async fn a_browser_that_leaves_ends_its_connection() {
    let (proxy, mut daemons) = start(LIMITS, &[]).await;
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    drop(browser);
    let (stream, reason) = (id(1), Reason::Reset);
    daemon.expect(Frame::HalfClose(stream)).await;
    daemon.expect(Frame::Close { stream, reason }).await;
}

#[tokio::test]
async fn an_end_from_there_reaches_the_browser() {
    let (proxy, mut daemons) = start(LIMITS, &[]).await;
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    let close = |stream, reason| Told::Close {
        stream,
        reason,
        message: None,
    };
    // What came before a good end still arrives.
    let (stream, data) = (id(1), vec![7; 64 * 1024]);
    for _ in 0..8 {
        daemon.say(Told::Data {
            stream,
            data: &data,
        });
    }
    daemon.say(close(stream, Reason::Normal));
    let mut all = Vec::new();
    soon(browser.read_to_end(&mut all)).await.unwrap();
    assert_eq!(all.len(), 8 * data.len());
    let mut browser = ask(&proxy).await;
    while !matches!(Frame::read(&daemon.hear().await), Ok(Frame::Open { .. })) {}
    let (stream, window) = (id(2), LIMITS.window);
    daemon.say(Told::Opened { stream, window });
    assert_eq!(reply(&mut browser).await, 0);
    daemon.say(close(stream, Reason::Reset));
    assert_eq!(soon(browser.read(&mut [0; 8])).await.unwrap_or(0), 0);
}

#[tokio::test]
async fn the_browser_hears_why_there_is_no_connection() {
    let (proxy, mut daemons) = start(LIMITS, &["the host is away"]).await;
    let mut status = proxy.status();
    let mut browser = ask(&proxy).await;
    assert_eq!(reply(&mut browser).await, 3);
    until(&mut status, Status::Failed("the host is away".into())).await;
    let cases = [
        (Reason::ConnectRefused, 5),
        (Reason::PolicyDenied, 2),
        (Reason::HostUnreachable, 3),
        (Reason::DnsFailed, 4),
        (Reason::Timeout, 4),
        (Reason::StreamLimitExceeded, 1),
    ];
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    for (number, (reason, expected)) in (1..).zip(cases) {
        let bytes = daemon.hear().await;
        assert!(matches!(Frame::read(&bytes), Ok(Frame::Open { .. })));
        let (stream, message) = (id(number), Some("no"));
        daemon.say(Told::Close {
            stream,
            reason,
            message,
        });
        assert_eq!(reply(&mut browser).await, expected, "{reason:?}");
        assert_eq!(soon(browser.read(&mut [0; 8])).await.unwrap(), 0);
        browser = ask(&proxy).await;
    }
}

#[tokio::test]
async fn sends_no_more_than_the_daemon_takes() {
    let limits = Limits {
        largest_frame: 1000,
        window: 512 * 1024,
        whole_window: 5000,
    };
    let (proxy, mut daemons) = start(limits, &[]).await;
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, 3500).await;
    assert_eq!(reply(&mut browser).await, 0);
    let sent: Vec<u8> = (0..=u8::MAX).cycle().take(9000).collect();
    browser.write_all(&sent).await.unwrap();
    let mut all = daemon.data(3500).await;
    assert_eq!(all.len(), 3500);
    // Give it time to do something wrong.
    let pause = || tokio::time::sleep(Duration::from_millis(50));
    pause().await;
    assert!(daemon.is_quiet());
    let bytes = 100_000;
    let stream = Some(id(1));
    daemon.say(Told::Credit { stream, bytes });
    all.extend(daemon.data(1500).await);
    assert_eq!(all.len(), 5000);
    pause().await;
    assert!(daemon.is_quiet(), "all connections together have a limit");
    let stream = None;
    daemon.say(Told::Credit { stream, bytes });
    all.extend(daemon.data(4000).await);
    assert_eq!(all, sent);
}

#[tokio::test]
async fn asks_for_more_once_the_browser_took_it() {
    let limits = Limits {
        largest_frame: 1000,
        window: 1000,
        whole_window: 1500,
    };
    let (proxy, mut daemons) = start(limits, &[]).await;
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, limits.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    let stream = id(1);
    let credit = |stream, bytes| Frame::Credit {
        stream,
        bytes: NonZeroU32::new(bytes).unwrap(),
    };
    daemon.say(Told::Data {
        stream,
        data: &[1; 499],
    });
    read(&mut browser, 499).await;
    assert!(daemon.is_quiet());
    daemon.say(Told::Data {
        stream,
        data: &[1; 300],
    });
    daemon.expect(credit(None, 799)).await;
    daemon.expect(credit(Some(stream), 799)).await;
}

#[tokio::test]
async fn a_lost_tunnel_opens_again_at_the_same_port() {
    let (proxy, mut daemons) = start(LIMITS, &[]).await;
    let mut status = proxy.status();
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    drop(daemon);
    assert_eq!(soon(browser.read(&mut [0; 8])).await.unwrap_or(0), 0);
    until(&mut status, Status::Lost).await;
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    until(&mut status, Status::Up).await;
    // The host has moved.
    proxy.reset();
    until(&mut status, Status::Lost).await;
    assert_eq!(soon(browser.read(&mut [0; 8])).await.unwrap_or(0), 0);
    assert!(soon(daemon.hears.recv()).await.is_none(), "it is closed");
    proxy.connect().await.unwrap();
    until(&mut status, Status::Up).await;
    soon(daemons.recv()).await.unwrap();
}

#[tokio::test]
async fn nonsense_from_the_daemon_ends_the_tunnel() {
    let (proxy, mut daemons) = start(LIMITS, &[]).await;
    let mut status = proxy.status();
    proxy.connect().await.unwrap();
    let daemon = soon(daemons.recv()).await.unwrap();
    daemon.says.send(b"what?".to_vec()).unwrap();
    until(&mut status, Status::Lost).await;
}

#[tokio::test]
async fn nobody_else_gets_in() {
    let (opened, mut daemons) = unbounded_channel();
    let way = Tunnels {
        limits: LIMITS,
        opened,
        fails: Mutex::default(),
    };
    let proxy = Proxy::start(way, Nobody).await.unwrap();
    let mut browser = ask(&proxy).await;
    let mut all = Vec::new();
    // Not even a word of SOCKS.
    let _ = soon(browser.read_to_end(&mut all)).await;
    assert_eq!(all, []);
    assert!(daemons.try_recv().is_err());
}

/// An address of this computer that others reach, if it has one.
fn outside() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // Nothing is sent. The system only chooses the way.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(own) if !own.is_loopback() => Some(own),
        _ => None,
    }
}

#[tokio::test]
async fn no_other_computer_reaches_it() {
    let (proxy, _daemons) = start(LIMITS, &[]).await;
    let port = proxy.port().get();
    // Linux also answers at all other addresses that start like this one.
    let near = cfg!(target_os = "linux").then_some(Ipv4Addr::new(127, 0, 0, 2));
    let all: Vec<_> = outside().into_iter().chain(near).collect();
    assert!(!all.is_empty(), "this computer has no network");
    for address in all {
        let came = soon(TcpStream::connect((address, port))).await;
        assert!(came.is_err(), "{address}");
    }
    soon(TcpStream::connect((Ipv4Addr::LOCALHOST, port)))
        .await
        .unwrap();
}

#[tokio::test]
async fn everything_ends_with_the_proxy() {
    let (proxy, mut daemons) = start(LIMITS, &[]).await;
    let mut browser = ask(&proxy).await;
    let mut daemon = soon(daemons.recv()).await.unwrap();
    daemon.open(1, LIMITS.window).await;
    assert_eq!(reply(&mut browser).await, 0);
    let port = proxy.port().get();
    drop(proxy);
    assert_eq!(soon(browser.read(&mut [0; 8])).await.unwrap_or(0), 0);
    while soon(daemon.hears.recv()).await.is_some() {}
    let again = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await;
    assert!(again.is_err(), "the port is free again");
}
