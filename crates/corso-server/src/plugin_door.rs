//! Takes plugins as clients. They come over the pipe that the daemon has to each of them, and have the user's rights.

use std::pin::Pin;
use std::sync::Weak;
use std::task::{Context, Poll};

use axum::extract::ws::Message;
use corso_events::{Event, PluginNotice, Told};
use corso_plugins::messages::Frame;
use corso_plugins::sessions::{Connection, NotAttached, PluginId, Server};
use futures_util::future::BoxFuture;
use futures_util::{Sink, Stream};
use tokio::sync::mpsc;

use super::sessions::Proof;
use super::{CutOff, Daemon, Origin, Peer, marks, serve};

/// How many messages wait for a plugin besides the one that it is taking.
const WAITING: usize = 1;

pub struct PluginDoor(pub Weak<Daemon>);

impl Server for PluginDoor {
    fn providers_changed(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            let Some(daemon) = self.0.upgrade() else {
                return;
            };
            let make = || (daemon.providers)(&daemon.settings);
            if let Err(error) = daemon.agents.replace_providers(make).await {
                tracing::error!(%error, "cannot take the AI providers of a plugin");
            }
        })
    }

    fn notify(&self, notice: PluginNotice) -> bool {
        let Some(daemon) = self.0.upgrade() else {
            return false;
        };
        let told = daemon.screens.told_of_plugin(&notice);
        daemon
            .updates
            .publish(Event::PluginNotice(Box::new(notice), told));
        told != Told::Nobody
    }

    fn attach(&self, plugin: &PluginId) -> Result<Connection, NotAttached> {
        let daemon = self.0.upgrade();
        let daemon = daemon.ok_or_else(|| NotAttached(plugin.clone()))?;
        let stopping = daemon.stopping.follow();
        if stopping.borrow().is_some() {
            return Err(NotAttached(plugin.clone()));
        }
        let (to_daemon, from_plugin) = mpsc::unbounded_channel();
        let (to_plugin, from_daemon) = mpsc::channel(WAITING);
        let origin = Origin {
            peer: Peer::Plugin,
            plugin: Some(plugin.clone()),
            address: None,
            over_relay: false,
            user_agent: None,
            via: None,
            mark: marks::channel(),
        };
        let closed = tokio::spawn(async move {
            let socket = PluginSocket::new(from_plugin, to_plugin);
            let proof = Some(Proof::Plugin);
            // A new password is not for plugins, which have none.
            let served = serve(&daemon, socket, origin, proof, CutOff::never(), stopping);
            if let Err(error) = served.await {
                tracing::debug!(%error, "connection lost");
            }
        });
        Ok(Connection {
            to_daemon,
            from_daemon,
            closed,
        })
    }
}

type Outward = Pin<Box<dyn Sink<Message, Error = axum::Error> + Send>>;

/// A connection to a plugin, in the form that all clients have.
struct PluginSocket {
    /// `None` once the daemon has closed it. The plugin does not answer that.
    from: Option<mpsc::UnboundedReceiver<Frame>>,
    to: Outward,
}

impl PluginSocket {
    fn new(from: mpsc::UnboundedReceiver<Frame>, to: mpsc::Sender<Frame>) -> Self {
        let to = futures_util::sink::unfold(to, |to, message| async move {
            let frame = match message {
                Message::Text(text) => Frame::Text(text.as_str().into()),
                Message::Binary(bytes) => Frame::Binary(bytes.into()),
                // The end of the channel says it.
                Message::Close(_) | Message::Ping(_) | Message::Pong(_) => return Ok(to),
            };
            let sent = to.send(frame).await;
            sent.map(|()| to).map_err(axum::Error::new)
        });
        Self {
            from: Some(from),
            to: Box::pin(to),
        }
    }
}

impl Stream for PluginSocket {
    type Item = Result<Message, axum::Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Option<Self::Item>> {
        let Some(from) = &mut self.from else {
            return Poll::Ready(None);
        };
        from.poll_recv(context).map(|frame| {
            Some(Ok(match frame? {
                Frame::Text(text) => Message::Text(text.into()),
                Frame::Binary(bytes) => Message::Binary(bytes.into()),
            }))
        })
    }
}

impl Sink<Message> for PluginSocket {
    type Error = axum::Error;

    fn poll_ready(
        mut self: Pin<&mut Self>,
        context: &mut Context,
    ) -> Poll<Result<(), axum::Error>> {
        self.to.as_mut().poll_ready(context)
    }

    fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), axum::Error> {
        if matches!(message, Message::Close(_)) {
            self.from = None;
        }
        self.to.as_mut().start_send(message)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context,
    ) -> Poll<Result<(), axum::Error>> {
        self.to.as_mut().poll_flush(context)
    }

    fn poll_close(
        mut self: Pin<&mut Self>,
        context: &mut Context,
    ) -> Poll<Result<(), axum::Error>> {
        self.to.as_mut().poll_close(context)
    }
}

#[cfg(test)]
mod tests;
