//! Requests about daemons on other machines, and what goes to them and comes from them.

use std::sync::Arc;

use paseo_core::hosts::{Actor, Change, HostId, NewHost};
use paseo_protocol::{
    DaemonPermission as Permission, HostAdd, HostUpdate, HostsAddResponse, HostsAddResponsePayload,
    HostsListRequest, HostsListResponse, HostsListResponsePayload, HostsRemoveResponse,
    HostsRemoveResponsePayload, HostsUpdateResponse, HostsUpdateResponsePayload,
    SessionInboundMessage as Request, SessionOutboundMessage,
};
use uuid::Uuid;

use super::hosts::{Calls, Channels, Fault, Passed, read_frame};
use super::outbox::Outbox;
use super::requests::{failed, unknown};
use super::sessions::Session;
use super::{Daemon, Goodbye};

/// The ways to and from other daemons that begin at one connection.
pub struct Ways {
    calls: Calls,
    channels: Channels,
}

impl Ways {
    pub fn new(outbox: &Outbox) -> Self {
        Self {
            calls: Calls::default(),
            channels: Channels::new(outbox.clone()),
        }
    }

    /// Takes what belongs to a way, in the order in which it came. Gives other requests back.
    pub async fn take(
        &self,
        daemon: &Arc<Daemon>,
        request: Request,
        text: &str,
        outbox: &Outbox,
    ) -> Option<Request> {
        let one_hop = || match outbox.session.is_routed() {
            true => Err(Fault::new(
                "unsupported_capability",
                "Connected hosts support one hop. Connect to the managing daemon to select a host.",
            )),
            false => Ok(()),
        };
        let done = match request {
            Request::HostsLinkOpenRequest(request) => self.channels.open(daemon, *request).await,
            Request::HostsLinkAckRequest(ack) => {
                self.channels.took(&ack);
                Ok(())
            }
            Request::HostsRouteOpenRequest(request) => {
                one_hop().and_then(|()| self.calls.open(daemon, *request, text.to_owned(), outbox))
            }
            Request::HostsRouteFrameRequest(mut frame) => {
                let data = Passed::Text(std::mem::take(&mut frame.data));
                if let Err(Passed::Text(data)) = self.channels.take(&frame.route_id, data).await {
                    frame.data = data;
                    self.calls.say(*frame);
                }
                Ok(())
            }
            Request::HostsRouteCloseRequest(request) => {
                if self.channels.has(&request) {
                    self.channels.close(&request).await;
                } else {
                    self.calls.close(&request);
                }
                Ok(())
            }
            request => return Some(request),
        };
        if let Err(fault) = done {
            outbox.frame(failed(text, fault.code, fault.message)).await;
        }
        None
    }

    /// The same for bytes that say that they are for a way.
    pub async fn take_bytes(&self, frame: &axum::body::Bytes) -> Result<(), Goodbye> {
        let (route, bytes) = read_frame(frame).ok_or(Goodbye::WRONG_ROUTE)?;
        if let Err(Passed::Bytes(bytes)) = self.channels.take(route, Passed::Bytes(bytes)).await {
            self.calls.say_bytes(route, bytes);
        }
        Ok(())
    }

    /// The client came again over another connection, and may have other rights now.
    pub async fn revoke(&self) {
        self.calls.revoke();
        self.channels.revoke().await;
    }
}

pub fn list(
    daemon: &Daemon,
    request: HostsListRequest,
    outbox: &Outbox,
) -> Result<SessionOutboundMessage, Fault> {
    let directory = daemon.hosts.directory()?;
    let follows = request.observe == Some(true);
    let subscription = follows.then(|| Uuid::new_v4().to_string());
    if let Some(id) = &subscription {
        outbox.follow_hosts(id.clone());
    }
    let response = HostsListResponse {
        r#type: Default::default(),
        payload: HostsListResponsePayload {
            request_id: request.request_id,
            directory,
            subscription_id: subscription,
        },
    };
    Ok(SessionOutboundMessage::HostsListResponse(Box::new(
        response,
    )))
}

fn actor(session: &Session) -> Actor {
    Actor {
        source: session.source(),
        manages: session.rights().has(Permission::AccessManage),
    }
}

/// Gives the request back if it is about something else.
pub fn answer(
    daemon: &Daemon,
    request: Request,
    text: &str,
    outbox: &Outbox,
) -> Result<super::requests::Reply, Request> {
    let actor = actor(&outbox.session);
    let done = match request {
        Request::HostsAddRequest(request) => {
            let request = *request;
            let Some(new) = new_host(request.input) else {
                return Ok(unknown(text).into());
            };
            daemon.hosts.add(new, &actor).map(|host| {
                SessionOutboundMessage::HostsAddResponse(Box::new(HostsAddResponse {
                    r#type: Default::default(),
                    payload: HostsAddResponsePayload {
                        request_id: request.request_id,
                        host,
                    },
                }))
            })
        }
        Request::HostsUpdateRequest(request) => {
            let request = *request;
            let id = HostId(request.registration_id);
            let Some(change) = change(request.patch) else {
                return Ok(unknown(text).into());
            };
            daemon.hosts.update(&id, change, &actor).map(|host| {
                SessionOutboundMessage::HostsUpdateResponse(Box::new(HostsUpdateResponse {
                    r#type: Default::default(),
                    payload: HostsUpdateResponsePayload {
                        request_id: request.request_id,
                        host,
                    },
                }))
            })
        }
        Request::HostsRemoveRequest(request) => {
            let request = *request;
            let id = HostId(request.registration_id);
            daemon.hosts.remove(&id, &actor).map(|()| {
                SessionOutboundMessage::HostsRemoveResponse(Box::new(HostsRemoveResponse {
                    r#type: Default::default(),
                    payload: HostsRemoveResponsePayload {
                        request_id: request.request_id,
                    },
                }))
            })
        }
        request => return Err(request),
    };
    Ok(match done {
        Ok(answer) => answer.into(),
        Err(fault) => failed(text, fault.code, fault.message).into(),
    })
}

/// `None` if a part of it is longer than the protocol allows.
fn new_host(new: HostAdd) -> Option<NewHost> {
    let new = NewHost {
        connection: new.connection,
        label: new.label,
        notes: new.metadata.unwrap_or_default().into_iter().collect(),
        key: new.source_key,
    };
    let fits = has(&new.connection, 1, 16384)
        && new.label.iter().all(|label| has(label, 0, 256))
        && new.key.iter().all(|key| has(key, 1, 256))
        && notes_fit(&new.notes);
    fits.then_some(new)
}

fn change(patch: HostUpdate) -> Option<Change> {
    let change = Change {
        label: patch.label,
        notes: patch.metadata.map(|notes| notes.into_iter().collect()),
        enabled: patch.enabled,
        connection: patch.connection,
        new_identity: patch.replace_identity == Some(true),
    };
    let fits = change.connection.iter().all(|text| has(text, 1, 16384))
        && change.label.iter().flatten().all(|text| has(text, 0, 256))
        && change.notes.iter().all(notes_fit);
    fits.then_some(change)
}

fn notes_fit(notes: &paseo_core::hosts::Notes) -> bool {
    let mut notes = notes.iter();
    notes.all(|(name, value)| has(name, 0, 256) && has(value, 0, 4096))
}

/// Whether a text is as long as this in JavaScript.
fn has(text: &str, least: usize, most: usize) -> bool {
    (least..=most).contains(&text.encode_utf16().count())
}
