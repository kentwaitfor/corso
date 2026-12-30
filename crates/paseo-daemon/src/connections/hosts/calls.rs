//! What one client does on other machines. Its routes end with its connection.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::ws::Message;
use paseo_protocol::{
    HostsRouteCloseRequest, HostsRouteClosed, HostsRouteClosedPayload, HostsRouteFrame,
    HostsRouteFramePayload, HostsRouteFrameRequest, HostsRouteOpenRequest, HostsRouteOpenResponse,
    HostsRouteOpenResponsePayload, SessionOutboundMessage, encode,
};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::Fault;
use super::frames::{self, Passed};
use super::route::{Caller, Listener, Speaker};
use crate::connections::Daemon;
use crate::connections::outbox::Outbox;
use crate::connections::requests::failed;
use crate::connections::server_info::session;

/// How many routes one connection can have.
const MOST: usize = 32;
/// How many bytes may wait for a client before its routes end.
const HELD: usize = 32 * 1024 * 1024;

type Open = Arc<Mutex<HashMap<String, Call>>>;

#[derive(Default)]
pub struct Calls(Open);

struct Call {
    scope: String,
    /// `None` until the other daemon opened the route.
    speaker: Option<Speaker>,
    /// Tells why the route ends. If this is dropped, the client ended it.
    end: oneshot::Sender<Fault>,
}

impl Calls {
    /// The answer comes when the other daemon answered.
    pub fn open(
        &self,
        daemon: &Arc<Daemon>,
        request: HostsRouteOpenRequest,
        text: String,
        outbox: &Outbox,
    ) -> Result<(), Fault> {
        let mut calls = lock(&self.0);
        if calls.len() >= MOST {
            let error = "Too many routed sessions for this caller";
            return Err(Fault::new("resource_limit", error));
        }
        let id = Uuid::new_v4().to_string();
        let (end, ends) = oneshot::channel();
        let call = Call {
            scope: request.scope_id.clone(),
            speaker: None,
            end,
        };
        calls.insert(id.clone(), call);
        let carrying = Carrying {
            id,
            calls: Arc::clone(&self.0),
            outbox: outbox.clone(),
            ends,
        };
        tokio::spawn(carrying.carry(Arc::clone(daemon), request, text));
        Ok(())
    }

    pub fn say(&self, frame: HostsRouteFrameRequest) {
        let said = match lock(&self.0).get_mut(&frame.route_id) {
            None => return,
            Some(call) => match &mut call.speaker {
                Some(speaker) => speaker.say(Passed::Text(frame.data)),
                None => Err(Fault::new("host_offline", "Host is connecting")),
            },
        };
        if let Err(fault) = said {
            self.fail(&frame.route_id, fault);
        }
    }

    pub fn say_bytes(&self, route: &str, bytes: axum::body::Bytes) {
        let said = match lock(&self.0).get_mut(route) {
            None => return,
            Some(call) => match &mut call.speaker {
                Some(speaker) if speaker.is_ready() => speaker.say(Passed::Bytes(bytes)),
                _ => {
                    let error = "Host input buffer limit reached";
                    Err(Fault::new("resource_limit", error))
                }
            },
        };
        if let Err(fault) = said {
            self.fail(route, fault);
        }
    }

    pub fn close(&self, request: &HostsRouteCloseRequest) {
        let mut calls = lock(&self.0);
        let id = match (&request.route_id, &request.scope_id) {
            (Some(id), _) if !id.is_empty() => Some(id.clone()),
            (_, Some(scope)) => {
                let mut open = calls.iter();
                open.find(|(_, call)| call.scope == *scope)
                    .map(|(id, _)| id.clone())
            }
            _ => None,
        };
        if let Some(id) = id {
            calls.remove(&id);
        }
    }

    /// The client came again, and may have other rights now.
    pub fn revoke(&self) {
        let error = "Caller authority changed. Reconnecting with current grants.";
        for (_, call) in lock(&self.0).drain() {
            let _ = call.end.send(Fault::new("permission_denied", error));
        }
    }

    fn fail(&self, route: &str, fault: Fault) {
        if let Some(call) = lock(&self.0).remove(route) {
            let _ = call.end.send(fault);
        }
    }
}

impl Drop for Calls {
    fn drop(&mut self) {
        lock(&self.0).clear();
    }
}

/// Brings one route from its beginning to its end.
struct Carrying {
    id: String,
    calls: Open,
    outbox: Outbox,
    ends: oneshot::Receiver<Fault>,
}

impl Carrying {
    async fn carry(mut self, daemon: Arc<Daemon>, request: HostsRouteOpenRequest, text: String) {
        let caller = Caller {
            source: self.outbox.session.source(),
            session: self.outbox.session.id.clone(),
            scope: request.scope_id,
            permissions: self.outbox.session.rights().list().to_vec(),
        };
        let opened = tokio::select! {
            biased;
            ended = &mut self.ends => Err(ended.ok()),
            opened = daemon.hosts.open(&request.server_id, caller) => Ok(opened),
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(ended) => {
                if let Some(fault) = ended {
                    self.tell_end(fault).await;
                }
                let error = "Origin session closed or its authority changed";
                Err(Fault::new("host_offline", error))
            }
        };
        let (speaker, listener) = match opened {
            Ok(both) => both,
            Err(fault) => {
                lock(&self.calls).remove(&self.id);
                let refusal = failed(&text, fault.code, fault.message);
                return self.outbox.frame(refusal).await;
            }
        };
        if let Some(call) = lock(&self.calls).get_mut(&self.id) {
            call.speaker = Some(speaker);
        }
        let answer = HostsRouteOpenResponse {
            r#type: Default::default(),
            payload: HostsRouteOpenResponsePayload {
                request_id: request.request_id,
                route_id: self.id.clone(),
            },
        };
        let answer = SessionOutboundMessage::HostsRouteOpenResponse(Box::new(answer));
        self.outbox.send(answer).await;
        if let Some(fault) = self.pass_on(listener).await {
            self.tell_end(fault).await;
        }
    }

    /// Hands over what comes. Returns why that ended, if the client has to hear it.
    async fn pass_on(&mut self, mut listener: Listener) -> Option<Fault> {
        let fault = loop {
            let (passed, receipt) = tokio::select! {
                biased;
                ended = &mut self.ends => return ended.ok(),
                next = listener.next() => match next {
                    Ok(next) => next,
                    Err(fault) => break fault,
                },
            };
            let (message, size) = match self.wrap(passed) {
                Ok(message) => message,
                Err(fault) => break fault,
            };
            if self.outbox.held() + size > HELD {
                let error = "The receiving client cannot keep up with host output";
                break Fault::new("resource_limit", error);
            }
            self.outbox
                .pass(message, Box::new(move || receipt.give()))
                .await;
        };
        // If the client ended it at the same time, it does not have to hear more.
        let open = lock(&self.calls).remove(&self.id);
        match open {
            Some(_) => Some(fault),
            None => self.ends.try_recv().ok(),
        }
    }

    /// The message with the name of the route, and its size.
    fn wrap(&self, passed: Passed) -> Result<(Message, usize), Fault> {
        match passed {
            Passed::Text(data) => {
                let frame = HostsRouteFrame {
                    r#type: Default::default(),
                    payload: HostsRouteFramePayload {
                        subscription_id: self.id.clone(),
                        data,
                        binary: Default::default(),
                    },
                };
                let frame = session(SessionOutboundMessage::HostsRouteFrame(Box::new(frame)));
                let text = encode(&frame).map_err(|_| Fault::broken())?;
                let size = text.len();
                Ok((Message::Text(text.into()), size))
            }
            Passed::Bytes(bytes) => {
                let frame = frames::write(&self.id, &bytes).ok_or_else(Fault::broken)?;
                Ok((frame, bytes.len() + self.id.len()))
            }
        }
    }

    async fn tell_end(&self, fault: Fault) {
        self.outbox.send(closed(&self.id, fault)).await;
    }
}

/// Tells the client of a route that it ended.
pub fn closed(route: &str, fault: Fault) -> SessionOutboundMessage {
    SessionOutboundMessage::HostsRouteClosed(Box::new(HostsRouteClosed {
        r#type: Default::default(),
        payload: HostsRouteClosedPayload {
            subscription_id: route.into(),
            code: fault.code.into(),
            message: fault.message,
        },
    }))
}

fn lock(calls: &Open) -> MutexGuard<'_, HashMap<String, Call>> {
    // Every change is a single step, so the list is whole after a panic.
    calls.lock().unwrap_or_else(PoisonError::into_inner)
}
