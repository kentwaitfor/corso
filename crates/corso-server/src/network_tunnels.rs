//! Gives clients tickets for the network tunnel, and lets those in who bring one.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message};
use corso_protocol::{
    DaemonPermission as Permission, NetworkTunnelCreateTicketResponse,
    NetworkTunnelCreateTicketResponsePayload, SessionOutboundMessage, TunnelReply,
    WSTunnelErrorMessage, WSTunnelReadyMessage,
};
use corso_tunnels::network::{Close, End, Issued, Limits, Tickets};
use futures_util::future::ready;
use futures_util::{FutureExt, SinkExt, StreamExt};
use tokio::sync::watch;

use super::outbox::Outbox;
use super::sessions::Pending;
use super::{CutOff, Daemon, Goodbye, Origin, Socket, close, end, send};
use crate::lifecycle::{TerminalFate, begun};
use crate::machines::Stay;

/// The part of Paseo that says the same in its log.
const MODULE: &str = "network-tunnel-session";

const REVOKED: (u16, &str) = (4401, "Tunnel permission revoked");
const STOPPING: (u16, &str) = (1001, "Server shutting down");

/// Who asked for a ticket.
pub struct Holder {
    session: String,
    /// The client may change things here. It is from when it asked.
    can_write: bool,
    cut: CutOff,
}

impl Holder {
    /// Returns when nobody may use the ticket any more, nor the tunnel that it opened.
    async fn is_out(&mut self) {
        self.cut.comes(Some(&self.session)).await;
    }
}

pub type TunnelTickets = Tickets<Holder>;

/// A connection that wants to be a tunnel.
pub struct Guest {
    pub origin: Origin,
    pub pending: Pending,
    /// The daemon on the other side, if it is one.
    pub machine: Option<Stay>,
    pub stopping: watch::Receiver<Option<TerminalFate>>,
}

pub fn issue(daemon: &Daemon, request_id: String, outbox: &Outbox) -> SessionOutboundMessage {
    let session = &outbox.session;
    let Issued { ticket, ends } = daemon.tunnel_tickets.issue(Holder {
        session: session.id.clone(),
        can_write: session.rights().has(Permission::WorkspaceWrite),
        cut: session.cut(),
    });
    let payload = NetworkTunnelCreateTicketResponsePayload {
        request_id,
        ticket,
        expires_at_ms: ends,
    };
    let response = NetworkTunnelCreateTicketResponse {
        r#type: Default::default(),
        payload,
    };
    SessionOutboundMessage::NetworkTunnelCreateTicketResponse(Box::new(response))
}

/// The ticket is all that a client has to show, because it got that over a connection that was checked.
pub async fn serve(
    daemon: &Arc<Daemon>,
    mut socket: impl Socket,
    ticket: &str,
    guest: Guest,
) -> Result<(), axum::Error> {
    let Guest {
        origin,
        mut pending,
        machine,
        stopping,
    } = guest;
    let shared = &origin.mark;
    let holder = daemon.tunnel_tickets.redeem(ticket);
    let holder = holder.and_then(|mut holder| {
        let is_out = holder.is_out().now_or_never().is_some();
        (!is_out).then_some(holder)
    });
    let can_write = |holder: &Holder| {
        let most = origin.via.as_ref().map(|via| &via.most);
        holder.can_write && most.is_none_or(|most| most.has(Permission::WorkspaceWrite))
    };
    let refused = match &holder {
        None => {
            tracing::warn!(
                module = super::SERVER,
                ?shared,
                "Rejected tunnel_hello with invalid or expired ticket"
            );
            let reason = "Tunnel ticket is invalid, expired, or already used";
            Some(("invalid_ticket", reason))
        }
        Some(holder) if !can_write(holder) => {
            tracing::warn!(
                module = super::SERVER,
                ?shared,
                "Rejected tunnel_hello lacking workspace.write permission"
            );
            let reason = "Principal is not authorized to open network tunnels";
            Some(("unauthorized", reason))
        }
        Some(_) => None,
    };
    if let Some((code, reason)) = refused {
        let goodbye = Goodbye { code: 4401, reason };
        pending.refuse(goodbye.farewell());
        let error = WSTunnelErrorMessage {
            r#type: Default::default(),
            code: code.into(),
            message: reason.into(),
        };
        send(&mut socket, &TunnelReply::TunnelError(Box::new(error))).await?;
        return close(socket, goodbye).await;
    }
    pending.becomes_known();
    let limits = Limits::default();
    let ready_message = WSTunnelReadyMessage {
        r#type: Default::default(),
        max_frame_payload_bytes: i64::try_from(Limits::LARGEST_FRAME).unwrap_or(i64::MAX),
        initial_stream_window_bytes: limits.window.into(),
        initial_connection_window_bytes: limits.whole_window.into(),
    };
    let ready_message = TunnelReply::TunnelReady(Box::new(ready_message));
    send(&mut socket, &ready_message).await?;

    let ends = async {
        let revoked = async {
            match holder {
                Some(mut holder) => holder.is_out().await,
                None => std::future::pending().await,
            }
        };
        let removed = async {
            match machine {
                Some(mut machine) => machine.is_over().await,
                None => std::future::pending().await,
            }
        };
        let (code, reason) = tokio::select! {
            () = revoked => REVOKED,
            () = removed => REVOKED,
            () = begun(stopping) => STOPPING,
        };
        Close::new(code, reason)
    };
    let (mut out, mut from) = socket.split();
    let ended = {
        let frames = (&mut from)
            .take_while(|message| ready(!matches!(message, Err(_) | Ok(Message::Close(_)))))
            .filter_map(|message| {
                ready(match message {
                    Ok(Message::Binary(bytes)) => Some(Some(bytes)),
                    Ok(Message::Text(_)) => Some(None),
                    // The library answers these by itself.
                    _ => None,
                })
            });
        let to = (&mut out)
            .with(|bytes: Vec<u8>| ready(Ok::<_, axum::Error>(Message::Binary(bytes.into()))));
        corso_tunnels::network::serve(frames, to, limits, ends).await
    };
    match ended {
        End::Gone => Ok(()),
        End::Full => {
            tracing::warn!(
                module = MODULE,
                ?shared,
                "Terminating tunnel WebSocket at outbound high-water mark"
            );
            if let Some(via) = &origin.via {
                via.end.is_full().await;
            }
            Ok(())
        }
        End::Closed(Close { code, reason, note }) => {
            if let Some(note) = note {
                tracing::warn!(module = MODULE, ?shared, reason, "{note}");
            }
            let socket = out.reunite(from).map_err(axum::Error::new)?;
            let reason = reason.into();
            end(socket, Some(CloseFrame { code, reason })).await
        }
    }
}

#[cfg(test)]
mod tests {
    use corso_config::passwords::Cut;

    use super::*;

    fn holder(session: &str, cuts: &watch::Sender<Option<Cut>>) -> Holder {
        Holder {
            session: session.into(),
            can_write: true,
            cut: CutOff {
                passwords: Some(cuts.subscribe()),
                machine: None,
            },
        }
    }

    #[test]
    fn another_password_takes_the_tickets_of_all_others() {
        let cuts = watch::Sender::new(None);
        let tickets = TunnelTickets::default();
        let mut issued = ["own", "other"].map(|session| {
            let ticket = tickets.issue(holder(session, &cuts)).ticket;
            tickets.redeem(&ticket).unwrap()
        });
        let mut out = || {
            issued
                .each_mut()
                .map(|holder| holder.is_out().now_or_never().is_some())
        };
        assert_eq!(out(), [false, false]);
        let except = Some("own".into());
        let had_one = false;
        cuts.send_replace(Some(Cut { had_one, except }));
        assert_eq!(out(), [false, true]);
    }
}
