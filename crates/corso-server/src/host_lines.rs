//! Opens the connection to a daemon on another machine, in each way that an address can name.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use axum::Error;
use axum::extract::ws::{CloseFrame, Message};
use axum::http::{HeaderMap, HeaderValue};
use corso_code_hosts::ssh::Tunnel;
use corso_core::hosts::{Place, Target, Trouble};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::net::UnixStream;
use tokio_tungstenite::client_async_with_config;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, protocol};
use url::Url;

use super::relay_socket::{RelaySocket, Transport, limits, stream_to};

/// What a daemon is asked for on a connection that already leads to it.
const NEAR: &str = "ws://localhost/ws";

/// A WebSocket that this daemon opened, in the same form as one that it was asked for.
pub struct HostSocket(RelaySocket);

/// The header by which two of these daemons tell each other that both can show keys, and its value.
pub const KEYS: (&str, &str) = ("corso-keys", "1");

/// A connection, and whether the other side can show a key.
pub struct Dialed {
    pub socket: HostSocket,
    pub has_keys: bool,
}

pub fn has_keys(headers: &HeaderMap) -> bool {
    headers.get(KEYS.0).is_some_and(|value| value == KEYS.1)
}

/// `largest` is the largest message that may come in, in bytes. The log does not name the address, because a password
/// can be in it.
pub async fn dial(target: &Target, home: &Path, largest: usize) -> Result<Dialed, Trouble> {
    let (dialed, words) = match &target.place {
        Place::Ssh(place) => match Tunnel::open(place) {
            Ok((tunnel, words)) => {
                let dialed = greet(NEAR, Box::new(tunnel), largest).await;
                (dialed, Some(words))
            }
            Err(error) => (Err(error.into()), None),
        },
        Place::Web(url) => (reach(url, largest).await, None),
        Place::Socket(path) => (enter(path, home, largest).await, None),
    };
    match (dialed, words) {
        (Ok(dialed), _) => Ok(dialed),
        (Err(error), words) => {
            tracing::debug!("cannot reach a host: {error:#}");
            match words {
                Some(words) => Err(words.trouble().await),
                None => Err(Trouble::Unreachable),
            }
        }
    }
}

async fn reach(url: &Url, largest: usize) -> anyhow::Result<Dialed> {
    greet(url.as_str(), stream_to(url).await?, largest).await
}

async fn enter(path: &str, home: &Path, largest: usize) -> anyhow::Result<Dialed> {
    let path = match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    };
    let stream = UnixStream::connect(path).await?;
    greet(NEAR, Box::new(stream), largest).await
}

async fn greet(
    address: &str,
    stream: Box<dyn Transport>,
    largest: usize,
) -> anyhow::Result<Dialed> {
    let mut request = address.into_client_request()?;
    let (name, value) = KEYS;
    let headers = request.headers_mut();
    headers.insert(name, HeaderValue::from_static(value));
    let opened = client_async_with_config(request, stream, Some(limits(largest)));
    let (socket, answer) = opened.await?;
    Ok(Dialed {
        socket: HostSocket(socket),
        has_keys: has_keys(answer.headers()),
    })
}

impl Stream for HostSocket {
    type Item = Result<Message, Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Option<Self::Item>> {
        let message = match ready!(self.0.poll_next_unpin(context)) {
            Some(message) => message.map_err(Error::new),
            None => return Poll::Ready(None),
        };
        Poll::Ready(Some(message.map(|message| match message {
            tungstenite::Message::Text(text) => Message::Text(text.as_str().into()),
            tungstenite::Message::Binary(bytes) => Message::Binary(bytes),
            tungstenite::Message::Ping(bytes) => Message::Ping(bytes),
            tungstenite::Message::Close(frame) => Message::Close(frame.map(|frame| CloseFrame {
                code: frame.code.into(),
                reason: frame.reason.as_str().into(),
            })),
            // Raw frames never come out of the library.
            tungstenite::Message::Pong(bytes) => Message::Pong(bytes),
            tungstenite::Message::Frame(_) => Message::Pong(Default::default()),
        })))
    }
}

impl Sink<Message> for HostSocket {
    type Error = Error;

    fn poll_ready(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.0.poll_ready_unpin(context).map_err(Error::new)
    }

    fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), Error> {
        let message = match message {
            Message::Text(text) => tungstenite::Message::text(text.as_str()),
            Message::Binary(bytes) => tungstenite::Message::Binary(bytes),
            Message::Ping(bytes) => tungstenite::Message::Ping(bytes),
            Message::Pong(bytes) => tungstenite::Message::Pong(bytes),
            Message::Close(frame) => {
                tungstenite::Message::Close(frame.map(|frame| protocol::CloseFrame {
                    code: frame.code.into(),
                    reason: frame.reason.as_str().into(),
                }))
            }
        };
        self.0.start_send_unpin(message).map_err(Error::new)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.0.poll_flush_unpin(context).map_err(Error::new)
    }

    fn poll_close(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.0.poll_close_unpin(context).map_err(Error::new)
    }
}
