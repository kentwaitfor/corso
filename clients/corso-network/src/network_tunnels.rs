//! The way to a daemon for connections that belong to neither the app nor a session: the network tunnel.
//!
//! It goes over a WebSocket of its own to the same address. The usual connection gets a ticket for it, so nobody
//! opens one who is not connected already.

use std::time::Duration;

use corso_client::address::Address;
use corso_client::connection::{SocketId, State};
use corso_client::frames::Frame;
use corso_client::hello::Password;
use corso_protocol::{
    NetworkTunnelCreateTicketRequest, TunnelReply, WSTunnelHelloMessage, WSTunnelReadyMessage,
    decode, encode,
};
use tokio::sync::mpsc::{
    UnboundedReceiver, UnboundedSender, WeakUnboundedSender, unbounded_channel,
};
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout};

use crate::client::{Client, Order, Reply, Status};
use crate::native::{Native, NativeSocket};
use crate::network::{Network, Report, Reports, Socket};
use crate::tunnel::{Steps, Tunnel};

/// How long each step may take.
const TICKET: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_secs(15);

/// Opens network tunnels to the daemon of a [`Client`], wherever it is by then. It does not keep the client
/// connected.
#[derive(Clone)]
pub struct NetworkTunnels {
    orders: WeakUnboundedSender<Order>,
    status: watch::Receiver<Status>,
    address: watch::Receiver<Address>,
    password: Option<Password>,
    /// When it was last asked for a [`Turn`].
    was_online: bool,
}

/// An open network tunnel. What goes in and out are its frames.
#[derive(Debug)]
pub struct NetworkTunnel {
    /// What the daemon takes.
    pub ready: WSTunnelReadyMessage,
    /// It closes the tunnel when it is dropped.
    pub to: UnboundedSender<Vec<u8>>,
    /// It ends with the tunnel.
    pub from: UnboundedReceiver<Vec<u8>>,
}

/// Why a tunnel is of no use any more, even if it does not know yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// The client was away from the daemon, and is back.
    Back,
    /// It goes another way to the daemon now.
    Moved,
}

fn is_online(status: &Status) -> bool {
    status.state == State::Connected
}

impl Client {
    pub fn network_tunnels(&self) -> NetworkTunnels {
        NetworkTunnels {
            orders: self.orders.downgrade(),
            status: self.status.clone(),
            address: self.address.clone(),
            password: self.password.clone(),
            was_online: is_online(&self.status.borrow()),
        }
    }
}

impl NetworkTunnels {
    /// The error is Paseo's text, for people.
    pub async fn open(&self) -> Result<NetworkTunnel, String> {
        let ticket = self.ticket().await?;
        let address = self.address.borrow().clone();
        let mut wire = Wire::new(&address, self.password.as_ref());
        wire.opens().await?;
        let hello = WSTunnelHelloMessage {
            r#type: Default::default(),
            ticket,
        };
        let hello = encode(&hello).map_err(|error| error.to_string())?;
        wire.send(Frame::Text(hello));
        let ready = wire.welcome().await?;
        let (to, sent) = unbounded_channel();
        let (came, from) = unbounded_channel();
        tokio::spawn(wire.carry(sent, came));
        Ok(NetworkTunnel { ready, to, from })
    }

    pub fn is_online(&self) -> bool {
        is_online(&self.status.borrow())
    }

    /// Waits until open tunnels are of no use any more. `None` once the client is gone.
    pub async fn turn(&mut self) -> Option<Turn> {
        loop {
            let is_online = is_online(&self.status.borrow_and_update());
            if !std::mem::replace(&mut self.was_online, is_online) && is_online {
                return Some(Turn::Back);
            }
            tokio::select! {
                changed = self.address.changed() => return changed.ok().map(|()| Turn::Moved),
                changed = self.status.changed() => changed.ok()?,
            }
        }
    }

    async fn ticket(&self) -> Result<String, String> {
        let away = || "Host is not connected".to_owned();
        let (is_online, server) = {
            let status = self.status.borrow();
            (is_online(&status), status.server.clone())
        };
        if !is_online {
            return Err(away());
        }
        if !server.is_some_and(|server| server.can("networkTunnel")) {
            return Err("Update the daemon to use the network tunnel".into());
        }
        let question = NetworkTunnelCreateTicketRequest {
            r#type: Default::default(),
            request_id: String::new(),
        };
        let (answered, answer) = oneshot::channel();
        let orders = self.orders.upgrade().ok_or_else(away)?;
        let _ = orders.send(Order::Ask(question.into(), answered));
        drop(orders);
        let answer = timeout(TICKET, answer).await;
        let answer = answer.map_err(|_| "Timed out requesting network tunnel ticket")?;
        let answer = answer.map_err(|_| away())?;
        let answer = answer.map_err(|failure| failure.to_string())?;
        let answer = Reply::<NetworkTunnelCreateTicketRequest>::new(answer);
        Ok(answer.payload.ticket.clone())
    }
}

/// A WebSocket with the encryption for a relay, if there is one between.
struct Wire {
    /// `None` once we closed it.
    socket: Option<NativeSocket>,
    relayed: Option<Tunnel>,
    reported: UnboundedReceiver<(SocketId, Report)>,
    started: Instant,
}

impl Wire {
    fn new(address: &Address, password: Option<&Password>) -> Self {
        let daemon = address.relayed_to();
        // The relay must not see it. The ticket is enough for the daemon.
        let password = password.filter(|_| daemon.is_none());
        let (to, reported) = unbounded_channel();
        let socket = SocketId::default();
        Self {
            relayed: daemon.copied().map(Tunnel::new),
            socket: Some(Native.open(address, password, Reports { socket, to })),
            reported,
            started: Instant::now(),
        }
    }

    /// The next thing that happens. Nothing gets lost if nobody waits for it to the end.
    async fn next(&mut self) -> Option<Report> {
        loop {
            let wakes = self.relayed.as_ref().and_then(Tunnel::wake_at);
            let greets_again = async {
                match wakes {
                    Some(at) => sleep_until(self.started + at).await,
                    None => std::future::pending().await,
                }
            };
            let report = tokio::select! {
                report = self.reported.recv() => Some(report?.1),
                () = greets_again => None,
            };
            let now = self.started.elapsed();
            let Some(relayed) = &mut self.relayed else {
                return report;
            };
            let steps = match report {
                Some(report) => relayed.hear(now, report),
                None => relayed.tick(now),
            };
            if let Some(report) = self.take(steps) {
                return Some(report);
            }
        }
    }

    fn take(&mut self, steps: Steps) -> Option<Report> {
        let Steps { send, close, tell } = steps;
        if let Some((socket, frame)) = self.socket.as_mut().zip(send) {
            socket.send(frame);
        }
        if let Some(close) = close
            && let Some(socket) = self.socket.take()
        {
            socket.close(close.code, close.reason);
        }
        tell
    }

    fn send(&mut self, frame: Frame) {
        match &mut self.relayed {
            Some(relayed) => {
                let steps = relayed.seal(frame);
                // If it ends with this, the socket is gone, and that is the next thing to hear.
                self.take(steps);
            }
            None => {
                if let Some(socket) = &mut self.socket {
                    socket.send(frame);
                }
            }
        }
    }

    async fn opens(&mut self) -> Result<(), String> {
        let patience = "Timed out connecting tunnel transport";
        match timeout(STEP, self.next()).await.map_err(|_| patience)? {
            Some(Report::Opened) => Ok(()),
            other => Err(ended(other)),
        }
    }

    async fn welcome(&mut self) -> Result<WSTunnelReadyMessage, String> {
        let patience = "Timed out waiting for tunnel_ready handshake";
        let said = match timeout(STEP, self.next()).await.map_err(|_| patience)? {
            Some(Report::Received(Frame::Text(said))) => said,
            Some(Report::Received(Frame::Binary(_))) => {
                return Err("Received binary frame before tunnel_ready handshake".into());
            }
            other => return Err(ended(other)),
        };
        let reply = decode::<TunnelReply>(&said).map_err(|error| error.to_string())?;
        match reply.message {
            TunnelReply::TunnelReady(ready) => Ok(*ready),
            TunnelReply::TunnelError(error) => Err(error.message),
        }
    }

    async fn carry(mut self, mut sent: UnboundedReceiver<Vec<u8>>, came: UnboundedSender<Vec<u8>>) {
        loop {
            tokio::select! {
                bytes = sent.recv() => match bytes {
                    Some(bytes) => self.send(Frame::Binary(bytes)),
                    None => break,
                },
                report = self.next() => match report {
                    Some(Report::Received(Frame::Binary(bytes))) => {
                        if came.send(bytes).is_err() {
                            break;
                        }
                    }
                    // Text is no part of it from here on.
                    Some(Report::Opened | Report::Received(Frame::Text(_))) => {}
                    Some(Report::Failed(_) | Report::Closed { .. }) | None => break,
                },
            }
        }
        if let Some(socket) = self.socket.take() {
            socket.close(1000, "");
        }
    }
}

/// Why it did not open.
fn ended(report: Option<Report>) -> String {
    let closed = "Tunnel closed";
    match report {
        Some(Report::Failed(why)) => why.unwrap_or_else(|| "Tunnel transport failed".into()),
        Some(Report::Closed { code, reason }) => match (code, reason.as_str()) {
            (None, _) => closed.into(),
            (Some(code), "") => format!("{closed} ({code})"),
            (Some(code), reason) => format!("{closed} ({code}: {reason})"),
        },
        Some(Report::Opened | Report::Received(_)) | None => closed.into(),
    }
}
