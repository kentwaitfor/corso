//! Connections between two of these daemons. Each has a key of its own and shows it before anything else is said, and
//! everything after that is encrypted. A header in the request says that a daemon can do this, and the same header in
//! the answer says that the other one can as well.

use std::pin::Pin;
use std::task::{Context, Poll, ready};

use axum::Error;
use axum::extract::ws::Message;
use corso_core::hosts::{HostKey, Target, Trouble};
use corso_core::machines::Code;
use corso_relay::{Answering, Calling, Channel, Close, Frame, MachineKey, MachineKeys, Received};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde::{Deserialize, Serialize};

use super::super::{SendTo, Socket};
use crate::machines::{NoEntry, Shown};

/// What a daemon shows to the one that it wants to use.
#[derive(Serialize, Deserialize)]
struct Card {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Verdict {
    Welcome,
    Refused {
        /// It can be another answer soon.
        #[serde(default)]
        later: bool,
    },
}

/// A connection on which everything is encrypted.
pub struct Sealed<S> {
    socket: S,
    channel: Channel,
    is_over: bool,
}

impl<S> Sealed<S> {
    fn new(socket: S, channel: Channel) -> Self {
        Self {
            socket,
            channel,
            is_over: false,
        }
    }
}

/// Begins a connection that this daemon opened. Only the daemon with the `known` key gets to see anything, or whoever
/// answers if no key is known. Returns the key that it has.
pub async fn call<S: Socket>(
    mut socket: S,
    own: &MachineKeys,
    known: Option<&HostKey>,
    name: &str,
    target: &Target,
) -> Result<(Sealed<S>, HostKey), Trouble> {
    let lost = |_| Trouble::Unreachable;
    let (calling, first) = Calling::new(own, rand::fill).map_err(|_| Trouble::Unreachable)?;
    socket
        .send(Message::Binary(first.into()))
        .await
        .map_err(lost)?;
    let answer = next(&mut socket).await.ok_or(Trouble::Unreachable)?;
    // A key that cannot be read is no key that a daemon has.
    let known = known.map(|known| MachineKey::read(&known.0));
    let known = known.transpose().map_err(|_| Trouble::OtherDaemon)?;
    let met = calling.meet(&answer, known.as_ref());
    let met = met.map_err(|unmet| match unmet {
        corso_relay::Unmet::Stranger => Trouble::OtherDaemon,
        corso_relay::Unmet::Broken(_) => Trouble::Unreachable,
    })?;
    if met.key == own.public() {
        return Err(Trouble::Itself);
    }
    let key = HostKey(met.key.write());
    let card = Card {
        name: name.into(),
        // It is only for the daemon that it came from.
        code: target.code.clone().filter(|_| known.is_some()),
        password: target.password.clone(),
    };
    let card = serde_json::to_vec(&card).map_err(|_| Trouble::Unreachable)?;
    // It fails if the password is longer than any that a daemon can have.
    let (last, channel) = met.show(&card).map_err(|_| Trouble::Refused)?;
    socket
        .send(Message::Binary(last.into()))
        .await
        .map_err(lost)?;
    let mut sealed = Sealed::new(socket, channel);
    let verdict = sealed.next().await;
    let Some(Ok(Message::Text(verdict))) = verdict else {
        return Err(Trouble::Unreachable);
    };
    match serde_json::from_str(&verdict) {
        Ok(Verdict::Welcome) => Ok((sealed, key)),
        Ok(Verdict::Refused { later: false }) => Err(Trouble::Refused),
        Ok(Verdict::Refused { later: true }) | Err(_) => Err(Trouble::Unreachable),
    }
}

/// Begins a connection that another daemon opened. `None` if it did not keep to the rules.
pub async fn answer<S: Socket>(
    socket: &mut S,
    own: &MachineKeys,
) -> Result<Option<(Shown, Channel)>, Error> {
    let Some(first) = next(socket).await else {
        return Ok(None);
    };
    let Ok((answering, answer)) = Answering::new(own, &first, rand::fill) else {
        return Ok(None);
    };
    socket.send(Message::Binary(answer.into())).await?;
    let Some(last) = next(socket).await else {
        return Ok(None);
    };
    let Ok(arrived) = answering.arrive(&last) else {
        return Ok(None);
    };
    let Ok(card) = serde_json::from_slice::<Card>(&arrived.shown) else {
        return Ok(None);
    };
    let shown = Shown {
        key: corso_core::machines::MachineKey(arrived.key.write()),
        name: card.name,
        code: card.code.map(Code),
        password: card.password,
    };
    Ok(Some((shown, arrived.channel)))
}

/// Tells the other daemon whether it may go on.
pub async fn decide<S: Socket>(
    socket: S,
    channel: Channel,
    verdict: Result<(), &NoEntry>,
) -> Result<Sealed<S>, Error> {
    let verdict = match verdict {
        Ok(()) => Verdict::Welcome,
        Err(no) => Verdict::Refused {
            later: no.is_for_now(),
        },
    };
    let mut sealed = Sealed::new(socket, channel);
    let text = serde_json::to_string(&verdict).map_err(Error::new)?;
    sealed.send(Message::Text(text.into())).await?;
    Ok(sealed)
}

/// The next message of the other side, if it is one with bytes.
async fn next(
    socket: &mut (impl Stream<Item = Result<Message, Error>> + Unpin),
) -> Option<Vec<u8>> {
    loop {
        match socket.next().await? {
            Ok(Message::Binary(bytes)) => return Some(bytes.into()),
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            _ => return None,
        }
    }
}

fn broken(close: Close) -> Error {
    Error::new(close)
}

impl<S: Socket> Stream for Sealed<S> {
    type Item = Result<Message, Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        if this.is_over {
            return Poll::Ready(None);
        }
        loop {
            let message = match ready!(this.socket.poll_next_unpin(context)) {
                Some(Ok(message)) => message,
                Some(Err(error)) => return Poll::Ready(Some(Err(error))),
                None => return Poll::Ready(None),
            };
            let sealed = match message {
                Message::Binary(bytes) => Frame::Binary(bytes.into()),
                // Anybody on the way can write a text in the open.
                Message::Text(_) => {
                    this.is_over = true;
                    return Poll::Ready(None);
                }
                // The same goes for the reason.
                Message::Close(_) => return Poll::Ready(Some(Ok(Message::Close(None)))),
                Message::Ping(_) | Message::Pong(_) => continue,
            };
            let message = match this.channel.open(&sealed) {
                Ok(Received::Message(Frame::Text(text))) => Message::Text(text.into()),
                Ok(Received::Message(Frame::Binary(bytes))) => Message::Binary(bytes.into()),
                Ok(Received::Again(_) | Received::Nothing) => continue,
                Err(close) => {
                    this.is_over = true;
                    return Poll::Ready(Some(Err(broken(close))));
                }
            };
            return Poll::Ready(Some(Ok(message)));
        }
    }
}

impl<S: SendTo> Sink<Message> for Sealed<S> {
    type Error = Error;

    fn poll_ready(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.socket.poll_ready_unpin(context)
    }

    fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), Error> {
        let frame = match message {
            Message::Text(text) => Frame::Text(text.as_str().into()),
            Message::Binary(bytes) => Frame::Binary(bytes.into()),
            Message::Close(frame) => return self.socket.start_send_unpin(Message::Close(frame)),
            // Neither side sends these itself.
            Message::Ping(_) | Message::Pong(_) => return Ok(()),
        };
        match self.channel.seal(&frame).map_err(broken)? {
            Frame::Binary(bytes) => self.socket.start_send_unpin(Message::Binary(bytes.into())),
            Frame::Text(text) => self.socket.start_send_unpin(Message::Text(text.into())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.socket.poll_flush_unpin(context)
    }

    fn poll_close(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Result<(), Error>> {
        self.socket.poll_close_unpin(context)
    }
}
