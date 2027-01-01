//! The devices of a daemon and how others get to it, for the settings and the first setup.

use std::rc::Rc;

use corso_client::Failure;
use corso_client::daemon_config::unchanged;
use corso_client::hello::ServerInfo;
use corso_devices::{Access, Asked, Connected, Failed, PasswordState, Squares};
use corso_devices_view::{DeviceStore, Offer, Tell};
use corso_hosts::{Password, ServerId};
use corso_network::{Client, Event};
use corso_protocol::{
    DaemonAuthPasswordSetRequest, DaemonClientsListRequest, DaemonGetPairingOfferRequest,
    MutableDaemonConfigPatch, MutableDaemonConfigPatchRelay, SessionOutboundMessage,
};
use gpui::{App, Entity, Task};
use serde_json::Value;

use crate::daemon::why;
use crate::hosts::Hosts;

const AWAY: &str = "Host is not connected";

/// What the daemon lets this app do. An older one tells no rights, and then allows all.
pub(crate) fn access(server: &ServerInfo) -> Access {
    let is = |name| server.all.get(name) == Some(&Value::Bool(true));
    let rights = server.all.get("permissions").and_then(Value::as_array);
    let may = |right: &str| rights.is_none_or(|all| all.iter().any(|own| own == right));
    let offers_pairing = server.can("daemonStatusRpc");
    Access {
        lists_devices: server.can("connectedClients"),
        may_see_devices: may("access.manage"),
        may_set_password: server.can("daemonPasswordManagement")
            && may("daemon.manage")
            && may("access.manage"),
        password: if is("passwordManagedByEnv") {
            PasswordState::ByEnvironment
        } else if is("passwordConfigured") {
            PasswordState::Set
        } else {
            PasswordState::NotSet
        },
        is_local: is("localCredentialAuth"),
        offers_pairing,
        can_enable_relay: offers_pairing && server.can("relayConfig"),
    }
}

/// Reaches one daemon, and keeps its password with the known hosts.
pub(crate) struct RemoteDevices {
    pub(crate) client: Client,
    pub(crate) hosts: Entity<Hosts>,
}

impl RemoteDevices {
    pub(crate) fn store(client: &Client, hosts: &Entity<Hosts>) -> Rc<dyn DeviceStore> {
        Rc::new(Self {
            client: client.clone(),
            hosts: hosts.clone(),
        })
    }
}

impl DeviceStore for RemoteDevices {
    fn follow_devices(&self, tell: Tell, cx: &App) -> Task<()> {
        let mut told = self.client.subscribe(DaemonClientsListRequest {
            r#type: Default::default(),
            request_id: String::new(),
            observe: Some(true),
            include_internal: None,
        });
        cx.spawn(async move |cx| {
            while let Some(event) = told.next().await {
                let devices = match event {
                    Ok(Event::Snapshot(all)) => Ok(Connected::all(&all.payload.sessions)),
                    Ok(Event::Update(message)) => match &*message {
                        SessionOutboundMessage::DaemonClientsChanged(all) => {
                            Ok(Connected::all(&all.payload.sessions))
                        }
                        _ => continue,
                    },
                    Ok(Event::Bytes(_)) => continue,
                    Err(failure) => Err(why(failure)),
                };
                cx.update(|cx| tell(devices, cx));
            }
        })
    }

    fn offer(&self, cx: &App) -> Task<Result<Offer, String>> {
        let client = self.client.clone();
        let asked = DaemonGetPairingOfferRequest {
            r#type: Default::default(),
            request_id: String::new(),
        };
        cx.spawn(async move |_| {
            let answer = client.ask(asked).await.map_err(why)?;
            let offer = &answer.payload;
            let code = offer.qr.as_ref().and_then(Option::as_deref);
            Ok(Offer {
                is_relay_enabled: offer.relay_enabled,
                link: offer.url.clone(),
                code: code.and_then(Squares::read),
            })
        })
    }

    fn enable_relay(&self, cx: &App) -> Task<Result<(), String>> {
        let client = self.client.clone();
        cx.spawn(async move |_| {
            let enabled = client.change_daemon_config(|_| {
                Some(MutableDaemonConfigPatch {
                    relay: Some(MutableDaemonConfigPatchRelay {
                        enabled: Some(true),
                        require_protected_security: None,
                        extra: Default::default(),
                    }),
                    ..unchanged()
                })
            });
            match enabled.await {
                Ok(true) => Ok(()),
                Ok(false) => Err(AWAY.into()),
                Err(failure) => Err(why(failure)),
            }
        })
    }

    fn set_password(&self, asked: Asked, cx: &App) -> Task<Result<u64, Failed>> {
        let (client, hosts) = (self.client.clone(), self.hosts.downgrade());
        cx.spawn(async move |cx| {
            let request = DaemonAuthPasswordSetRequest {
                r#type: Default::default(),
                request_id: String::new(),
                password: asked.password.as_ref().map(|own| own.reveal().to_owned()),
                current_password: asked.current.as_ref().map(|own| own.reveal().to_owned()),
            };
            let answer = client.ask(request).await.map_err(|failure| {
                let code = match &failure {
                    Failure::Refused { code, .. } => code.clone(),
                    _ => None,
                };
                let message = why(failure);
                Failed { code, message }
            })?;
            let server = client.status().server;
            let id = server.as_ref().and_then(|it| ServerId::new(&it.server_id));
            if let (Some(server), Some(id)) = (server, id) {
                let password = asked.password.and_then(|own| Password::new(own.reveal()));
                let takes_file = access(&server).is_local;
                // Each window tells it to its connections.
                let _ = hosts.update(cx, |hosts, cx| {
                    let change = |hosts: &mut corso_hosts::Registry, now: &str| {
                        hosts.password_changed(&id, password, takes_file, now);
                    };
                    hosts.change(change, cx);
                });
            }
            Ok(answer
                .payload
                .disconnected_session_count
                .try_into()
                .unwrap_or(0))
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(said: Value) -> Access {
        access(&ServerInfo {
            server_id: "srv_test".into(),
            hostname: None,
            version: None,
            all: said.as_object().unwrap().clone(),
        })
    }

    #[test]
    fn a_daemon_tells_what_this_app_may_do() {
        let features = json!({
            "connectedClients": true, "daemonPasswordManagement": true, "daemonStatusRpc": true,
            "relayConfig": true,
        });
        let all = read(json!({"features": features, "localCredentialAuth": true}));
        assert_eq!(
            all,
            Access {
                lists_devices: true,
                may_see_devices: true,
                may_set_password: true,
                password: PasswordState::NotSet,
                is_local: true,
                offers_pairing: true,
                can_enable_relay: true,
            }
        );
        let rights = json!(["daemon.read", "daemon.manage"]);
        let some = read(json!({"features": features, "permissions": rights}));
        assert!(!some.may_see_devices && !some.may_set_password && !some.is_local);
    }

    #[test]
    fn a_password_can_come_from_the_environment() {
        let read = |own: Value| read(own).password;
        let is_set = json!({"passwordConfigured": true});
        assert_eq!(read(is_set), PasswordState::Set);
        let managed = json!({"passwordConfigured": true, "passwordManagedByEnv": true});
        assert_eq!(read(managed), PasswordState::ByEnvironment);
    }
}
