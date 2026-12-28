//! Tunnels that make a local port reachable from the internet.

use std::sync::Arc;

use corso_protocol::{
    SessionInboundMessage as Request, SessionOutboundMessage, TunnelExposure,
    TunnelExposureChanged, TunnelExposureChangedPayload, TunnelExposureCloseResponse,
    TunnelExposureCloseResponsePayload, TunnelExposureOpenResponse,
    TunnelExposureOpenResponsePayload, TunnelExposuresListRequest, TunnelExposuresListResponse,
    TunnelExposuresListResponsePayload, TunnelProvidersListResponse,
    TunnelProvidersListResponsePayload,
};
use corso_tunnels::Wish;
use uuid::Uuid;

use super::{Reply, failed};
use crate::Daemon;
use crate::outbox::Outbox;

/// Gives the request back if it is about something else.
pub async fn answer(
    daemon: &Arc<Daemon>,
    request: Request,
    text: &str,
    outbox: &Outbox,
) -> Result<Reply, Request> {
    let answer = match request {
        Request::TunnelProvidersListRequest(request) => {
            let payload = TunnelProvidersListResponsePayload {
                request_id: request.request_id,
                providers: daemon.tunnels.providers().await,
            };
            SessionOutboundMessage::TunnelProvidersListResponse(Box::new(
                TunnelProvidersListResponse {
                    r#type: Default::default(),
                    payload,
                },
            ))
        }
        Request::TunnelExposureOpenRequest(request) => {
            let wish = Wish {
                id: request.id,
                provider: request.provider_id,
                host: request.host,
                port: request.port,
                label: request.label,
                slug: request.slug,
            };
            let exposure = match daemon.tunnels.open(wish, outbox.gone()).await {
                Ok(exposure) => exposure,
                Err(why) => return Ok(failed(text, why.code(), why.to_string()).into()),
            };
            let payload = TunnelExposureOpenResponsePayload {
                request_id: request.request_id,
                exposure,
            };
            SessionOutboundMessage::TunnelExposureOpenResponse(Box::new(
                TunnelExposureOpenResponse {
                    r#type: Default::default(),
                    payload,
                },
            ))
        }
        Request::TunnelExposureCloseRequest(request) => {
            let payload = TunnelExposureCloseResponsePayload {
                request_id: request.request_id,
                closed: daemon.tunnels.close(&request.exposure_id).await,
                exposure_id: request.exposure_id,
            };
            SessionOutboundMessage::TunnelExposureCloseResponse(Box::new(
                TunnelExposureCloseResponse {
                    r#type: Default::default(),
                    payload,
                },
            ))
        }
        request => return Err(request),
    };
    Ok(answer.into())
}

/// The open tunnels, and from now on what happens to them if the client wants that.
pub fn list(
    daemon: &Daemon,
    request: TunnelExposuresListRequest,
    outbox: &Outbox,
) -> SessionOutboundMessage {
    let follows = request.observe == Some(true);
    let subscription = follows.then(|| Uuid::new_v4().to_string());
    if let Some(id) = &subscription {
        outbox.follow_tunnels(id.clone());
    }
    let payload = TunnelExposuresListResponsePayload {
        request_id: request.request_id,
        exposures: daemon.tunnels.list(),
        subscription_id: subscription,
    };
    SessionOutboundMessage::TunnelExposuresListResponse(Box::new(TunnelExposuresListResponse {
        r#type: Default::default(),
        payload,
    }))
}

pub fn changed(exposure: TunnelExposure, subscription_id: String) -> SessionOutboundMessage {
    SessionOutboundMessage::TunnelExposureChanged(Box::new(TunnelExposureChanged {
        r#type: Default::default(),
        payload: TunnelExposureChangedPayload {
            subscription_id,
            exposure,
        },
    }))
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use corso_system::files::TestFolder;
    use serde_json::{Value, json};

    use super::*;
    use crate::lists::tests::daemon;
    use crate::outbox::{Inbox, Outgoing};
    use crate::provider_requests::Form;
    use crate::requests;
    use crate::sessions::Session;

    /// Puts a stand-in for `cloudflared` where the user's settings say.
    pub fn stand_in(folder: &TestFolder) {
        let program = folder.0.join("cloudflared");
        let text = "#!/bin/sh\necho https://a.trycloudflare.com\nexec sleep 60\n";
        fs::write(&program, text).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let settings = folder.0.join("plugin-settings/cloudflared-tunnel");
        fs::create_dir_all(&settings).unwrap();
        let chosen = json!({ "version": 1, "values": { "binaryPath": program } });
        fs::write(settings.join("cloudflared.json"), chosen.to_string()).unwrap();
    }

    async fn ask(daemon: &Arc<Daemon>, outbox: &Outbox, message: Value) {
        let text = json!({ "type": "session", "message": message }).to_string();
        let request = serde_json::from_value(message).unwrap();
        let working = outbox.session.load.begin(&outbox.session, &request);
        let left = requests::subscribe(request, &text, outbox, working).await;
        if let Some((request, _)) = left {
            requests::answer(daemon, request, &text, outbox).await;
        }
    }

    /// What the client gets next.
    async fn next(daemon: &Daemon, outbox: &Outbox, inbox: &mut Inbox) -> Value {
        loop {
            let frames = match inbox.queue.recv().await.unwrap() {
                Outgoing::Text(mut text) => vec![serde_json::from_str(&text.take()).unwrap()],
                Outgoing::List(list, text, _) => {
                    vec![requests::list(daemon, *list, &text, outbox).await.unwrap()]
                }
                Outgoing::Update(update) => outbox.messages(&update, daemon).await,
                _ => panic!("not a message"),
            };
            if let Some(frame) = frames.first() {
                return serde_json::to_value(frame).unwrap()["message"].clone();
            }
        }
    }

    #[tokio::test]
    async fn a_client_opens_a_tunnel_and_others_hear_of_it() {
        let folder = TestFolder::new();
        stand_in(&folder);
        let daemon = Arc::new(daemon(&folder).await);
        let client = || Outbox::new(&daemon.updates, Session::of("c"), Form::default());
        let ((outbox, mut inbox), (other, mut news)) = (client(), client());
        let list = json!({
            "type": "tunnel.exposures.list.request", "requestId": "1", "observe": true,
        });
        ask(&daemon, &other, list).await;
        let listed = next(&daemon, &other, &mut news).await;
        assert_eq!(listed["type"], "tunnel.exposures.list.response");
        assert_eq!(listed["payload"]["exposures"], json!([]));
        let subscription = &listed["payload"]["subscriptionId"];
        assert!(subscription.is_string());

        let open = |port| {
            json!({
                "type": "tunnel.exposure.open.request", "requestId": "2", "id": "one",
                "providerId": "cloudflared", "host": "127.0.0.1", "port": port,
            })
        };
        ask(&daemon, &outbox, open(80)).await;
        let opened = next(&daemon, &outbox, &mut inbox).await;
        let tunnel = &opened["payload"]["exposure"];
        assert_eq!(tunnel["url"], "https://a.trycloudflare.com");
        assert_eq!(
            (&tunnel["state"], &tunnel["stability"]),
            (&json!("ready"), &json!("ephemeral"))
        );
        for state in ["connecting", "ready"] {
            let told = next(&daemon, &other, &mut news).await;
            assert_eq!(told["type"], "tunnel.exposure.changed");
            assert_eq!(&told["payload"]["subscriptionId"], subscription);
            assert_eq!(told["payload"]["exposure"]["state"], state);
        }

        ask(&daemon, &outbox, open(80)).await;
        let refused = next(&daemon, &outbox, &mut inbox).await;
        assert_eq!(
            refused["payload"],
            json!({
                "requestId": "2", "requestType": "tunnel.exposure.open.request",
                "code": "exposure_duplicate",
                "error": "Tunnel exposure \"one\" is already active",
            })
        );

        for closed in [true, false] {
            let close = json!({
                "type": "tunnel.exposure.close.request", "requestId": "3", "exposureId": "one",
            });
            ask(&daemon, &outbox, close).await;
            let answer = next(&daemon, &outbox, &mut inbox).await;
            let expected = json!({ "requestId": "3", "exposureId": "one", "closed": closed });
            assert_eq!(answer["payload"], expected);
        }
        let told = next(&daemon, &other, &mut news).await;
        assert_eq!(told["payload"]["exposure"]["state"], "closed");
        other.release(subscription.as_str().unwrap());
        assert_eq!(other.followed(), (0, 0));
    }

    #[tokio::test]
    async fn a_tunnel_closes_if_nobody_waits_for_it_any_more() {
        let folder = TestFolder::new();
        let daemon = Arc::new(daemon(&folder).await);
        stand_in(&folder);
        // It never says that it is ready.
        fs::write(folder.0.join("cloudflared"), "#!/bin/sh\nexec sleep 60\n").unwrap();
        let (outbox, inbox) = Outbox::new(&daemon.updates, Session::of("c"), Form::default());
        let open = json!({
            "type": "tunnel.exposure.open.request", "requestId": "1",
            "providerId": "cloudflared", "host": "127.0.0.1", "port": 80,
        });
        let leaves = async {
            while daemon.tunnels.list().is_empty() {
                tokio::task::yield_now().await;
            }
            drop(inbox);
        };
        tokio::join!(ask(&daemon, &outbox, open), leaves);
        while !daemon.tunnels.list().is_empty() {
            tokio::task::yield_now().await;
        }
    }
}
