//! One connection of a client, from the lookup of its name to its end.

use std::io;
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;

use corso_tunnel_frames::{LARGEST, Reason};
use rustix::net::{Shutdown, shutdown};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, timeout};

use super::destination::resolve;

/// The least time that the last addresses of a name get.
const LAST_CHANCE: Duration = Duration::from_millis(100);

/// What happens to a connection.
#[derive(Debug)]
pub enum News {
    Opened(Arc<TcpStream>),
    /// The other side sent this. More is read only when the [`Work::more`] says so.
    Came(Vec<u8>),
    /// The other side sends nothing more.
    Ended,
    /// So many of the bytes went out that had to wait.
    Went(usize),
    /// It is over.
    Failed {
        reason: Reason,
        message: String,
    },
}

/// What a connection works with.
pub struct Work {
    /// What could not go out at once. The connection sends nothing more after the last of it.
    pub waiting: mpsc::UnboundedReceiver<Vec<u8>>,
    pub more: Arc<Notify>,
    /// How long it may take to connect.
    pub patience: Duration,
}

/// Runs until both sides are done, or until it is dropped.
pub async fn run(host: String, port: NonZeroU16, work: Work, tell: impl Fn(News)) {
    let failed = |reason, message| News::Failed { reason, message };
    let addresses = match resolve(&host, port).await {
        Ok(addresses) => addresses,
        Err(refused) => return tell(failed(refused.reason(), refused.to_string())),
    };
    let tcp = match connect(&addresses, work.patience).await {
        Ok(tcp) => Arc::new(tcp),
        Err((reason, message)) => return tell(failed(reason, message)),
    };
    // Without it, small messages only wait a little longer.
    let _ = tcp.set_nodelay(true);
    tell(News::Opened(Arc::clone(&tcp)));
    let carried = tokio::try_join!(
        read(&tcp, &work.more, &tell),
        write(&tcp, work.waiting, &tell)
    );
    if let Err((doing, error)) = carried {
        tell(failed(reason_of(&error), said(doing, &error)));
    }
}

/// Tries one address after the other. They share the time.
async fn connect(
    addresses: &[SocketAddr],
    patience: Duration,
) -> Result<TcpStream, (Reason, String)> {
    let until = Instant::now() + patience;
    let mut last = (Reason::InternalError, "No addresses to dial".to_owned());
    for address in addresses {
        let left = until.saturating_duration_since(Instant::now());
        // Paseo counts whole milliseconds.
        let left = left.max(LAST_CHANCE).as_millis();
        let left = u64::try_from(left).unwrap_or(u64::MAX);
        let connected = timeout(Duration::from_millis(left), TcpStream::connect(address)).await;
        last = match connected {
            Ok(Ok(tcp)) => return Ok(tcp),
            Ok(Err(error)) => {
                let message = said("connect", &error);
                let (ip, port) = (address.ip(), address.port());
                (reason_of(&error), format!("{message} {ip}:{port}"))
            }
            Err(_) => {
                let message = format!("TCP connect timed out after {left}ms");
                (Reason::Timeout, message)
            }
        };
    }
    Err(last)
}

type Step = Result<(), (&'static str, io::Error)>;

async fn read(tcp: &TcpStream, more: &Notify, tell: &impl Fn(News)) -> Step {
    let failed = |error| ("read", error);
    loop {
        tcp.readable().await.map_err(failed)?;
        // Not kept while it waits, because a client can have many connections that do nothing.
        let mut bytes = vec![0; LARGEST];
        match tcp.try_read(&mut bytes) {
            Ok(0) => {
                tell(News::Ended);
                return Ok(());
            }
            Ok(count) => {
                bytes.truncate(count);
                bytes.shrink_to_fit();
                tell(News::Came(bytes));
                more.notified().await;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(failed(error)),
        }
    }
}

async fn write(
    tcp: &TcpStream,
    mut waiting: mpsc::UnboundedReceiver<Vec<u8>>,
    tell: &impl Fn(News),
) -> Step {
    let failed = |error| ("write", error);
    while let Some(bytes) = waiting.recv().await {
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            tcp.writable().await.map_err(failed)?;
            match tcp.try_write(rest) {
                Ok(count) => rest = &rest[count..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(failed(error)),
            }
        }
        tell(News::Went(bytes.len()));
    }
    // It fails only if the other side is gone, and then reading ends too.
    let _ = shutdown(tcp, Shutdown::Write);
    Ok(())
}

pub fn reason_of(error: &io::Error) -> Reason {
    use io::ErrorKind as Kind;
    match error.kind() {
        Kind::ConnectionRefused => Reason::ConnectRefused,
        Kind::HostUnreachable | Kind::NetworkUnreachable | Kind::AddrNotAvailable => {
            Reason::HostUnreachable
        }
        Kind::TimedOut => Reason::Timeout,
        Kind::ConnectionReset | Kind::BrokenPipe => Reason::Reset,
        _ => Reason::InternalError,
    }
}

/// An error as Node says it, such as `connect ECONNREFUSED`.
pub fn said(doing: &str, error: &io::Error) -> String {
    use io::ErrorKind as Kind;
    let code = match error.kind() {
        Kind::ConnectionRefused => "ECONNREFUSED",
        Kind::HostUnreachable => "EHOSTUNREACH",
        Kind::NetworkUnreachable => "ENETUNREACH",
        Kind::AddrNotAvailable => "EADDRNOTAVAIL",
        Kind::TimedOut => "ETIMEDOUT",
        Kind::ConnectionReset => "ECONNRESET",
        Kind::BrokenPipe => "EPIPE",
        _ => return format!("{doing} {error}"),
    };
    format!("{doing} {code}")
}
