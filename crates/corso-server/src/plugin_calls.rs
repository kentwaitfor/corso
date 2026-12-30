//! Calls from clients to plugins, and the news that plugins send to them.

use std::sync::Arc;

use corso_plugins::messages::{Content, OfSubscription};
use corso_plugins::service::NotDone;
use corso_protocol::{
    ClientFrame, DaemonPermission as Permission, PluginRpcInvokeRequest, PluginRpcInvokeResponse,
    PluginRpcInvokeResponsePayload, PluginRpcSubscribeRequest, PluginRpcSubscribeResponse,
    PluginRpcSubscribeResponsePayload, SessionInboundMessage as Request, SessionOutboundMessage,
    WSSessionInbound, encode,
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::outbox::Outbox;
use crate::requests::{self, Reply};
use crate::{Daemon, journal, plugin_frames};

/// Calls a plugin. `None` stands for an answer that is on its way already.
pub async fn call(
    daemon: &Daemon,
    request: PluginRpcInvokeRequest,
    input: Content,
    outbox: &Outbox,
) -> Result<Option<SessionOutboundMessage>, NotDone> {
    let (plugin, method) = (&*request.plugin_id, &*request.method);
    let answer = |output| {
        let payload = PluginRpcInvokeResponsePayload {
            request_id: request.request_id.clone(),
            output,
        };
        let answer = PluginRpcInvokeResponse {
            r#type: Default::default(),
            payload,
        };
        SessionOutboundMessage::PluginRpcInvokeResponse(Box::new(answer))
    };
    let bytes = match daemon.plugins.invoke(plugin, method, input).await? {
        Content::Json(output) => return Ok(Some(answer(output))),
        Content::Bytes(bytes) => bytes,
    };
    // The right can be gone since the call.
    if !outbox.session.rights().has(Permission::DaemonManage) {
        return Ok(None);
    }
    if !outbox.form.plugin_bytes {
        return Err(NotDone(format!(
            "Update Paseo to receive the binary output of plugin RPC {plugin}.{method}"
        )));
    }
    let frame = plugin_frames::output(&request.request_id, &bytes);
    outbox.put_frame(frame.map_err(|error| NotDone(error.to_string()))?);
    Ok(None)
}

/// A call whose input is bytes. It is answered at the same time as other requests.
pub fn take(
    daemon: &Arc<Daemon>,
    call: plugin_frames::Call,
    outbox: &Outbox,
    works: &watch::Sender<()>,
) {
    let input = Content::Bytes(call.input.to_vec());
    let message = PluginRpcInvokeRequest {
        r#type: Default::default(),
        request_id: call.request,
        plugin_id: call.plugin,
        method: call.method,
        input: None,
    };
    let request = Request::PluginRpcInvokeRequest(Box::new(message.clone()));
    let (daemon, outbox) = (Arc::clone(daemon), outbox.clone());
    let (allowed, works) = (
        outbox.session.rights().allow_request(&request),
        works.subscribe(),
    );
    let working = allowed.then(|| {
        journal::asked(&outbox.session, &request);
        outbox.session.load.begin(&outbox.session, &request)
    });
    tokio::spawn(async move {
        let refusal = match working {
            None => requests::denied(&request),
            Some(_) => match self::call(&daemon, message, input, &outbox).await {
                Ok(Some(answer)) => {
                    outbox.send(answer).await;
                    None
                }
                Ok(None) => None,
                Err(NotDone(why)) => Some(requests::not_done(&text_of(request), &why)),
            },
        };
        if let Some(refusal) = refusal {
            outbox.frame(refusal).await;
        }
        drop((working, works));
    });
}

/// The request as it would have come without its bytes.
fn text_of(request: Request) -> String {
    let frame = ClientFrame::Session(Box::new(WSSessionInbound {
        r#type: Default::default(),
        message: request,
    }));
    encode(&frame).unwrap_or_default()
}

/// Asks a plugin for news, and passes them on for as long as the client wants them.
pub async fn follow(
    daemon: &Daemon,
    request: PluginRpcSubscribeRequest,
    text: &str,
    outbox: &Outbox,
) -> Reply {
    let id = Uuid::new_v4().to_string();
    let mut ended = outbox.follow_plugin(id.clone());
    let input = Content::Json(Some(request.input));
    let (plugin, method) = (&*request.plugin_id, &*request.method);
    let started = tokio::select! {
        started = daemon.plugins.subscribe(plugin, method, input) => started,
        _ = &mut ended => return Reply::Nothing,
        () = outbox.gone() => return Reply::Nothing,
    };
    let mut subscription = match started {
        Ok(subscription) => subscription,
        Err(NotDone(why)) => {
            outbox.release(&id);
            return requests::not_done(text, &why).into();
        }
    };
    let answer = PluginRpcSubscribeResponse {
        r#type: Default::default(),
        payload: PluginRpcSubscribeResponsePayload {
            request_id: request.request_id,
            subscription_id: id.clone(),
        },
    };
    let answer = SessionOutboundMessage::PluginRpcSubscribeResponse(Box::new(answer));
    outbox.send(answer).await;
    let outbox = outbox.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                news = subscription.next() => match news {
                    OfSubscription::Event(event) => outbox.plugin_event(&id, event),
                    OfSubscription::Over(error) => return outbox.plugin_is_over(&id, error),
                },
                _ = &mut ended => return,
                () = outbox.gone() => return,
            }
        }
    });
    Reply::Nothing
}
