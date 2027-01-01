//! The port of this computer where the pages of one host go in.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared, ready};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{sleep, timeout};

use crate::owner::Owner;
use crate::socks::{self, Reply, Turned};
use crate::tunnel::{Patience, Tunnel, Way};

/// How long a browser may take to say where it goes.
const GREETING: Duration = Duration::from_secs(10);
/// How long to wait when the system has no connection to give.
const PAUSE: Duration = Duration::from_millis(100);

/// How it goes with the tunnel of a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Nobody needed it yet.
    Idle,
    Connecting,
    Up,
    /// It was up before. The next page that needs it opens it again.
    Lost,
    /// Why there is none. For people.
    Failed(String),
}

/// Takes connections of the pages of one host for as long as it lives. The port stays the same, whatever happens to
/// the tunnel.
pub struct Proxy {
    link: Arc<dyn Link>,
    port: NonZeroU16,
    status: watch::Receiver<Status>,
    taking: AbortHandle,
}

/// What every tunnel can do, whatever [`Way`] leads to it.
trait Link: Send + Sync {
    fn tunnel(self: Arc<Self>) -> BoxFuture<'static, Result<Tunnel, String>>;
    fn reset(&self);
    fn close(&self);
}

type Opening = Shared<BoxFuture<'static, Result<Tunnel, String>>>;

struct Tunnels<W> {
    way: W,
    status: watch::Sender<Status>,
    current: Mutex<Current>,
}

enum Current {
    Down,
    /// All who need it wait for the same one.
    Opening(Opening, AbortHandle),
    Up(Tunnel),
    /// The proxy is gone.
    Over,
}

impl Proxy {
    /// Needs a Tokio runtime around it. The tunnel opens later, when somebody needs it.
    pub async fn start(way: impl Way, owner: impl Owner) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = NonZeroU16::new(listener.local_addr()?.port());
        let port = port.ok_or(io::ErrorKind::AddrNotAvailable)?;
        let (status, told) = watch::channel(Status::Idle);
        let link = Arc::new(Tunnels {
            way,
            status,
            current: Mutex::new(Current::Down),
        });
        let taking = tokio::spawn(take(listener, port, owner, link.clone())).abort_handle();
        Ok(Self {
            link,
            port,
            status: told,
            taking,
        })
    }

    pub fn port(&self) -> NonZeroU16 {
        self.port
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// Opens the tunnel, unless it is open. All who ask meanwhile wait for the same one.
    pub async fn connect(&self) -> Result<(), String> {
        self.link.clone().tunnel().await.map(drop)
    }

    /// Ends the tunnel and what goes through it, because the host has moved or was away. The next one is new.
    pub fn reset(&self) {
        self.link.reset();
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.taking.abort();
        self.link.close();
    }
}

impl<W: Way> Tunnels<W> {
    fn current(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn open(self: Arc<Self>) -> Result<Tunnel, String> {
        let opened = self.way.open().await;
        let mut current = self.current();
        if let Current::Over = *current {
            return Err("The proxy is gone".into());
        }
        let wire = opened.inspect_err(|why| {
            *current = Current::Down;
            self.status.send_replace(Status::Failed(why.clone()));
        })?;
        let (tunnel, running) = Tunnel::new(wire, Patience::default());
        *current = Current::Up(tunnel.clone());
        self.status.send_replace(Status::Up);
        drop(current);
        let mine = tunnel.clone();
        tokio::spawn(async move {
            running.await;
            let mut current = self.current();
            if matches!(&*current, Current::Up(tunnel) if tunnel.is(&mine)) {
                *current = Current::Down;
                self.status.send_replace(Status::Lost);
            }
        });
        Ok(tunnel)
    }
}

impl<W: Way> Link for Tunnels<W> {
    fn tunnel(self: Arc<Self>) -> BoxFuture<'static, Result<Tunnel, String>> {
        let mut current = self.current();
        match &*current {
            Current::Opening(opening, _) => return opening.clone().boxed(),
            Current::Up(tunnel) if !tunnel.has_ended() => return ready(Ok(tunnel.clone())).boxed(),
            Current::Up(_) | Current::Down => {}
            Current::Over => return ready(Err("The proxy is gone".into())).boxed(),
        }
        let was_up = matches!(*self.status.borrow(), Status::Up | Status::Lost);
        self.status.send_replace(match was_up {
            true => Status::Lost,
            false => Status::Connecting,
        });
        // It runs by itself, so that it goes on when the page that asked for it is gone.
        let opening = tokio::spawn(self.clone().open());
        let handle = opening.abort_handle();
        let opening = async { opening.await.unwrap_or_else(|why| Err(why.to_string())) };
        let opening = opening.boxed().shared();
        *current = Current::Opening(opening.clone(), handle);
        drop(current);
        opening.boxed()
    }

    fn reset(&self) {
        let mut current = self.current();
        // One that is still opening goes on, as in Paseo.
        if let Current::Up(tunnel) = &*current {
            let tunnel = tunnel.clone();
            *current = Current::Down;
            self.status.send_replace(Status::Lost);
            drop(current);
            tunnel.end();
        }
    }

    fn close(&self) {
        match std::mem::replace(&mut *self.current(), Current::Over) {
            Current::Opening(_, handle) => handle.abort(),
            Current::Up(tunnel) => tunnel.end(),
            Current::Down | Current::Over => {}
        }
    }
}

async fn take(listener: TcpListener, port: NonZeroU16, owner: impl Owner, link: Arc<dyn Link>) {
    let owner = Arc::new(owner);
    let here = SocketAddr::from((Ipv4Addr::LOCALHOST, port.get()));
    // All connections end with this.
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            came = listener.accept() => match came {
                Ok((browser, from)) => {
                    let (owner, link) = (Arc::clone(&owner), Arc::clone(&link));
                    open.spawn(async move {
                        if from.ip() == here.ip() && owner.may_enter(from, here).await {
                            serve(browser, link).await;
                        } else {
                            eprintln!("The proxy of the browser refused a connection from port {}", from.port());
                        }
                    });
                }
                Err(_) => sleep(PAUSE).await,
            },
            Some(_) = open.join_next() => {}
        }
    }
}

async fn serve(mut browser: TcpStream, link: Arc<dyn Link>) {
    // It only makes answers quicker.
    let _ = browser.set_nodelay(true);
    let to = match timeout(GREETING, socks::greet(&mut browser)).await {
        Ok(Ok(to)) => to,
        Ok(Err(Turned::Down(_))) => {
            let _ = browser.shutdown().await;
            return;
        }
        Ok(Err(Turned::Away)) | Err(_) => return,
    };
    let connection = match link.tunnel().await {
        Ok(tunnel) => tunnel.open(&to).await.map_err(Reply::from),
        Err(_) => Err(Reply::NoNetwork),
    };
    match connection {
        Ok(connection) => {
            if Reply::Granted.send(&mut browser).await.is_ok() {
                connection.carry(browser).await;
            }
        }
        Err(reply) => {
            if reply.send(&mut browser).await.is_ok() {
                let _ = browser.shutdown().await;
            }
        }
    }
}
