//! Paseo's messages between the daemon and a plugin. This has those that every plugin needs. Each kind of thing that a
//! plugin can bring adds its own.

use corso_core::program_updates::{Piece, Voice};
use corso_protocol::TunnelStability;
use corso_tunnels::{News, Target};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::notifications::{Outcome, Unfit};
use crate::parcels::{Bytes, Parcel};
use crate::providers::wire::{ProviderOffer, Said, ToProvider};
use crate::worktrees::{ManagerOffer, Task};

/// A value of a plugin's own. Bytes are always the whole of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// `None` is JavaScript's `undefined`.
    Json(Option<Value>),
    Bytes(Vec<u8>),
}

/// A piece of the connection that the plugin has as a client of the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Initialize {
    pub plugin_id: String,
    /// The version of the daemon.
    pub app_version: String,
    pub plugin_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_directory: Option<String>,
}

/// What the daemon tells a plugin.
#[derive(Debug, Clone, PartialEq)]
pub enum ToPlugin {
    /// Always the first one.
    Initialize(Initialize),
    Invoke {
        request: String,
        method: String,
        input: Content,
    },
    /// Asks for news, which come under the name that the daemon gives here. It answers like a call.
    Subscribe {
        request: String,
        subscription: String,
        method: String,
        input: Content,
    },
    Unsubscribe(String),
    /// Tells the plugin what happens, or asks it about something that is about to happen. It answers like a call.
    Hook {
        request: String,
        name: String,
        input: Value,
    },
    /// Nobody waits for the answer any more.
    CancelHook(String),
    /// An agent uses one of the plugin's tools. It answers like a call.
    CallTool {
        request: String,
        /// As plugins see it.
        agent: Value,
        name: String,
        input: Value,
    },
    /// Nobody waits for the answer any more.
    CancelTool(String),
    /// This agent does not have the plugin's tools any more.
    DetachTools(String),
    /// Asks for something to be done with a worktree. It answers like a call.
    Worktree {
        request: String,
        task: Task,
        input: Value,
    },
    /// Nobody waits for the answer any more.
    CancelWorktree(String),
    /// Asks whether this provider can open tunnels. It answers like a call.
    TunnelStatus {
        request: String,
        provider: String,
    },
    /// Nobody waits for the answer any more.
    ForgetTunnelStatus {
        request: String,
    },
    OpenTunnel {
        provider: String,
        target: Target,
    },
    CloseTunnel(String),
    ToProvider(Box<ToProvider>),
    /// What became of a notification, or why it cannot be one.
    Notified {
        request: String,
        answer: Result<Outcome, Unfit>,
    },
    Frame(Frame),
    /// The plugin's connection as a client is over.
    CloseConnection,
    Shutdown,
}

/// What a plugin brings, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Ready {
    pub methods: Vec<String>,
    pub subscriptions: Vec<String>,
    pub hooks: Vec<String>,
    #[serde(rename = "tunnelProviders")]
    pub tunnels: Vec<TunnelOffer>,
    /// It takes care of worktrees.
    #[serde(rename = "worktreeManager")]
    pub manager: Option<ManagerOffer>,
    pub providers: Vec<ProviderOffer>,
}

/// Somebody in the plugin who can open tunnels.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TunnelOffer {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    #[serde(rename = "docsUrl")]
    pub docs: Option<String>,
}

/// What comes of a subscription.
#[derive(Debug, Clone, PartialEq)]
pub enum OfSubscription {
    Event(Content),
    /// Nothing more comes. This has what went wrong.
    Over(Option<String>),
}

/// What became of a tunnel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfTunnel {
    News(News),
    /// It is gone, and nothing more comes about it. This has what went wrong.
    Gone(Option<String>),
}

/// What comes of a connection to a provider.
#[derive(Debug, Clone, PartialEq)]
pub enum OfConnection {
    /// It is open.
    Connected {
        version: f64,
        can: Vec<String>,
    },
    /// It could not be opened.
    Refused(String),
    /// The provider takes what the daemon sent under this name.
    Accepted(String),
    Rejected(String, String),
    Said(Box<Said>),
    /// It is over. This has what went wrong.
    Closed(Option<String>),
    /// Something else came, and this is what is wrong with it.
    Unreadable(String),
}

/// What a plugin tells the daemon.
#[derive(Debug, Clone, PartialEq)]
pub enum FromPlugin {
    Ready(Ready),
    /// It cannot start.
    Fatal(String),
    Answer {
        request: String,
        answer: Result<Content, String>,
    },
    OfSubscription(String, OfSubscription),
    /// These settings of its own are not as before.
    SettingsChanged(String),
    /// It wants to hear of these from now on, and of no others.
    Hooks(Vec<String>),
    /// It takes care of worktrees from now on, or no longer.
    Manager(Option<ManagerOffer>),
    /// It has these from now on, and no others.
    Tunnels(Vec<TunnelOffer>),
    OfTunnel(String, OfTunnel),
    OfConnection(String, OfConnection),
    /// It wants the user to know this. It waits for what becomes of it.
    Notify {
        request: String,
        input: Value,
    },
    /// The program of a provider printed this while it updates itself.
    Updating(String, Piece),
    Frame(Frame),
    CloseConnection,
}

/// Why a message cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unreadable(pub(crate) String);

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Raw {
    #[serde(rename = "ready")]
    Ready(Ready),
    #[serde(rename = "fatal")]
    Fatal { error: String },
    #[serde(rename = "result", rename_all = "camelCase")]
    Result { request_id: String },
    #[serde(rename = "error", rename_all = "camelCase")]
    Error { request_id: String, error: String },
    #[serde(rename = "subscription.event", rename_all = "camelCase")]
    SubscriptionEvent { subscription_id: String },
    #[serde(rename = "subscription.closed", rename_all = "camelCase")]
    SubscriptionClosed {
        subscription_id: String,
        error: Option<String>,
    },
    #[serde(rename = "settings.changed", rename_all = "camelCase")]
    SettingsChanged { settings_id: String },
    #[serde(rename = "hooks.changed")]
    Hooks { hooks: Vec<String> },
    #[serde(rename = "worktree_manager.changed", rename_all = "camelCase")]
    Manager {
        worktree_manager: Option<ManagerOffer>,
    },
    #[serde(rename = "tunnel_providers.changed", rename_all = "camelCase")]
    Tunnels { tunnel_providers: Vec<TunnelOffer> },
    #[serde(rename = "tunnel.event", rename_all = "camelCase")]
    TunnelEvent {
        exposure_id: String,
        event: RawEvent,
    },
    #[serde(rename = "tunnel.closed", rename_all = "camelCase")]
    TunnelClosed {
        exposure_id: String,
        error: Option<String>,
    },
    #[serde(rename = "provider.connected", rename_all = "camelCase")]
    Connected {
        connection_id: String,
        version: f64,
        capabilities: Vec<String>,
    },
    #[serde(rename = "provider.connect_failed", rename_all = "camelCase")]
    NotConnected {
        connection_id: String,
        error: String,
    },
    #[serde(rename = "provider.accepted", rename_all = "camelCase")]
    Accepted {
        connection_id: String,
        acceptance_id: String,
    },
    #[serde(rename = "provider.rejected", rename_all = "camelCase")]
    Rejected {
        connection_id: String,
        acceptance_id: String,
        error: String,
    },
    #[serde(rename = "provider.event", rename_all = "camelCase")]
    ProviderSaid {
        connection_id: String,
        event: Box<Said>,
    },
    #[serde(rename = "provider.closed", rename_all = "camelCase")]
    ProviderClosed {
        connection_id: String,
        error: Option<String>,
    },
    #[serde(rename = "provider.installation.report", rename_all = "camelCase")]
    Updating {
        request_id: String,
        report: RawPiece,
    },
    #[serde(rename = "notification.send", rename_all = "camelCase")]
    Notify {
        request_id: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(rename = "paseo_frame", rename_all = "camelCase")]
    Frame { is_binary: bool },
    #[serde(rename = "paseo_close")]
    Close,
}

#[derive(Deserialize)]
struct RawPiece {
    #[serde(rename = "type")]
    voice: RawVoice,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawVoice {
    Stdout,
    Stderr,
    Message,
}

impl From<RawPiece> for Piece {
    fn from(piece: RawPiece) -> Self {
        let voice = match piece.voice {
            RawVoice::Stdout => Voice::Stdout,
            RawVoice::Stderr => Voice::Stderr,
            RawVoice::Message => Voice::Message,
        };
        Self {
            voice,
            text: piece.text,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RawEvent {
    Connecting {
        detail: Option<String>,
    },
    Ready {
        url: String,
        stability: Option<TunnelStability>,
        detail: Option<String>,
    },
    Reconnecting {
        reason: Option<String>,
    },
    Error {
        message: String,
        #[serde(default)]
        recoverable: bool,
    },
    Closed {
        reason: Option<String>,
    },
}

impl From<RawEvent> for News {
    fn from(event: RawEvent) -> Self {
        match event {
            RawEvent::Connecting { detail } => Self::Connecting { detail },
            RawEvent::Ready {
                url,
                stability,
                detail,
            } => Self::Ready {
                url,
                stability,
                detail,
            },
            RawEvent::Reconnecting { reason } => Self::Reconnecting { reason },
            RawEvent::Error {
                message,
                recoverable,
            } => Self::Failed {
                message,
                recoverable,
            },
            RawEvent::Closed { reason } => Self::Closed { reason },
        }
    }
}

fn shown(target: Target) -> Value {
    let mut shown = json!({
        "id": target.id,
        "host": target.host.to_string(),
        "port": target.port,
    });
    for (name, text) in [("label", target.label), ("slug", target.slug)] {
        if let Some(text) = text {
            shown[name] = text.into();
        }
    }
    shown
}

impl From<ToPlugin> for Parcel {
    fn from(message: ToPlugin) -> Self {
        let named = |kind: &str| Parcel {
            message: Map::from_iter([("type".into(), kind.into())]),
            bytes: None,
        };
        match message {
            ToPlugin::Initialize(it) => {
                let mut parcel = named("initialize");
                if let Ok(Value::Object(fields)) = serde_json::to_value(it) {
                    parcel.message.extend(fields);
                }
                parcel
            }
            ToPlugin::Invoke {
                request,
                method,
                input,
            } => {
                let mut parcel = named("invoke");
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert("method".into(), method.into());
                parcel.put("input", input);
                parcel
            }
            ToPlugin::Subscribe {
                request,
                subscription,
                method,
                input,
            } => {
                let mut parcel = named("subscribe");
                parcel.message.insert("requestId".into(), request.into());
                let subscription = subscription.into();
                parcel.message.insert("subscriptionId".into(), subscription);
                parcel.message.insert("method".into(), method.into());
                parcel.put("input", input);
                parcel
            }
            ToPlugin::Hook {
                request,
                name,
                input,
            } => {
                let mut parcel = named("hook");
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert("name".into(), name.into());
                parcel.message.insert("input".into(), input);
                parcel
            }
            ToPlugin::CancelHook(request) => {
                let mut parcel = named("hook.cancel");
                parcel.message.insert("requestId".into(), request.into());
                parcel
            }
            ToPlugin::CallTool {
                request,
                agent,
                name,
                input,
            } => {
                let mut parcel = named("tool.call");
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert("agent".into(), agent);
                parcel.message.insert("name".into(), name.into());
                parcel.message.insert("input".into(), input);
                parcel
            }
            ToPlugin::CancelTool(request) => {
                let mut parcel = named("tool.cancel");
                parcel.message.insert("requestId".into(), request.into());
                parcel
            }
            ToPlugin::DetachTools(agent) => {
                let mut parcel = named("tools.detach");
                parcel.message.insert("agentId".into(), agent.into());
                parcel
            }
            ToPlugin::Unsubscribe(id) => {
                let mut parcel = named("unsubscribe");
                parcel.message.insert("subscriptionId".into(), id.into());
                parcel
            }
            ToPlugin::Worktree {
                request,
                task,
                input,
            } => {
                let mut parcel = named(task.name());
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert("request".into(), input);
                parcel
            }
            ToPlugin::CancelWorktree(request) => {
                let mut parcel = named("worktree.cancel");
                parcel.message.insert("requestId".into(), request.into());
                parcel
            }
            ToPlugin::TunnelStatus { request, provider } => {
                let mut parcel = named("tunnel.status");
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert("providerId".into(), provider.into());
                parcel
            }
            ToPlugin::ForgetTunnelStatus { request } => {
                let mut parcel = named("tunnel.status.cancel");
                parcel.message.insert("requestId".into(), request.into());
                parcel
            }
            ToPlugin::OpenTunnel { provider, target } => {
                let mut parcel = named("tunnel.open");
                let id = target.id.clone();
                parcel.message.insert("exposureId".into(), id.into());
                parcel.message.insert("providerId".into(), provider.into());
                parcel.message.insert("target".into(), shown(target));
                parcel
            }
            ToPlugin::CloseTunnel(id) => {
                let mut parcel = named("tunnel.close");
                parcel.message.insert("exposureId".into(), id.into());
                parcel
            }
            ToPlugin::ToProvider(message) => Parcel {
                message: match serde_json::to_value(message) {
                    Ok(Value::Object(message)) => message,
                    _ => Map::new(),
                },
                bytes: None,
            },
            ToPlugin::Notified { request, answer } => {
                let (kind, field, what) = match answer {
                    Ok(outcome) => ("notification.result", "result", json!(outcome)),
                    Err(error) => ("notification.error", "error", error.to_string().into()),
                };
                let mut parcel = named(kind);
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert(field.into(), what);
                parcel
            }
            ToPlugin::Frame(frame) => {
                let mut parcel = named("paseo_frame");
                let is_binary = matches!(frame, Frame::Binary(_));
                parcel.message.insert("isBinary".into(), is_binary.into());
                parcel.put("data", frame.into());
                parcel
            }
            ToPlugin::CloseConnection => named("paseo_close"),
            ToPlugin::Shutdown => named("shutdown"),
        }
    }
}

impl From<Frame> for Content {
    fn from(frame: Frame) -> Self {
        match frame {
            Frame::Text(text) => Self::Json(Some(text.into())),
            Frame::Binary(bytes) => Self::Bytes(bytes),
        }
    }
}

impl Parcel {
    fn put(&mut self, field: &str, content: Content) {
        match content {
            Content::Json(Some(value)) => {
                self.message.insert(field.into(), value);
            }
            Content::Json(None) => {}
            Content::Bytes(content) => {
                self.bytes = Some(Bytes {
                    field: field.into(),
                    content,
                });
            }
        }
    }

    fn take(&mut self, field: &str) -> Content {
        match self.bytes.take_if(|bytes| bytes.field == field) {
            Some(bytes) => Content::Bytes(bytes.content),
            None => Content::Json(self.message.remove(field)),
        }
    }
}

impl TryFrom<Parcel> for FromPlugin {
    type Error = Unreadable;

    fn try_from(mut parcel: Parcel) -> Result<Self, Unreadable> {
        let (output, data) = (parcel.take("output"), parcel.take("data"));
        // The event of a tunnel is always JSON, and is read with the rest.
        let is_pushed = parcel.message.get("type") == Some(&"subscription.event".into());
        let pushed = is_pushed.then(|| parcel.take("event"));
        if let Some(bytes) = parcel.bytes {
            return Err(Unreadable(format!("no bytes belong in {}", bytes.field)));
        }
        // What goes wrong on a connection ends only that connection.
        let connection = parcel.message.get("connectionId").and_then(Value::as_str);
        let connection = connection.map(str::to_owned);
        let raw = match serde_json::from_value(Value::Object(parcel.message)) {
            Ok(raw) => raw,
            Err(error) => {
                let error = error.to_string();
                return match connection {
                    Some(id) => Ok(Self::OfConnection(id, OfConnection::Unreadable(error))),
                    None => Err(Unreadable(error)),
                };
            }
        };
        let of = |id, what| Self::OfConnection(id, what);
        Ok(match raw {
            Raw::Ready(ready) => Self::Ready(ready),
            Raw::Fatal { error } => Self::Fatal(error),
            Raw::Result { request_id } => Self::Answer {
                request: request_id,
                answer: Ok(output),
            },
            Raw::Error { request_id, error } => Self::Answer {
                request: request_id,
                answer: Err(error),
            },
            Raw::SubscriptionEvent { subscription_id } => {
                let event = pushed.unwrap_or(Content::Json(None));
                Self::OfSubscription(subscription_id, OfSubscription::Event(event))
            }
            Raw::SubscriptionClosed {
                subscription_id,
                error,
            } => Self::OfSubscription(subscription_id, OfSubscription::Over(error)),
            Raw::SettingsChanged { settings_id } => Self::SettingsChanged(settings_id),
            Raw::Hooks { hooks } => Self::Hooks(hooks),
            Raw::Manager { worktree_manager } => Self::Manager(worktree_manager),
            Raw::Tunnels { tunnel_providers } => Self::Tunnels(tunnel_providers),
            Raw::TunnelEvent { exposure_id, event } => {
                Self::OfTunnel(exposure_id, OfTunnel::News(event.into()))
            }
            Raw::TunnelClosed { exposure_id, error } => {
                Self::OfTunnel(exposure_id, OfTunnel::Gone(error))
            }
            Raw::Connected {
                connection_id,
                version,
                capabilities: can,
            } => of(connection_id, OfConnection::Connected { version, can }),
            Raw::NotConnected {
                connection_id,
                error,
            } => of(connection_id, OfConnection::Refused(error)),
            Raw::Accepted {
                connection_id,
                acceptance_id,
            } => of(connection_id, OfConnection::Accepted(acceptance_id)),
            Raw::Rejected {
                connection_id,
                acceptance_id,
                error,
            } => of(connection_id, OfConnection::Rejected(acceptance_id, error)),
            Raw::ProviderSaid {
                connection_id,
                event,
            } => of(connection_id, OfConnection::Said(event)),
            Raw::ProviderClosed {
                connection_id,
                error,
            } => of(connection_id, OfConnection::Closed(error)),
            Raw::Notify { request_id, input } => Self::Notify {
                request: request_id,
                input,
            },
            Raw::Updating { request_id, report } => Self::Updating(request_id, report.into()),
            Raw::Frame { is_binary } => Self::Frame(match (is_binary, data) {
                (true, Content::Bytes(bytes)) => Frame::Binary(bytes),
                (false, Content::Json(Some(Value::String(text)))) => Frame::Text(text),
                _ => return Err(Unreadable("a frame without its data".into())),
            }),
            Raw::Close => Self::CloseConnection,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(message: &Value, bytes: Option<(&str, &[u8])>) -> Result<FromPlugin, Unreadable> {
        let bytes = bytes.map(|(field, content)| Bytes {
            field: field.into(),
            content: content.into(),
        });
        let message = message.as_object().unwrap().clone();
        Parcel { message, bytes }.try_into()
    }

    #[test]
    fn an_answer_can_be_a_value_bytes_or_nothing() {
        let done = json!({"type": "result", "requestId": "1"});
        let answer = |content| {
            Ok(FromPlugin::Answer {
                request: "1".into(),
                answer: Ok(content),
            })
        };
        assert_eq!(read(&done, None), answer(Content::Json(None)));
        let bytes = Some(("output", &[1, 2][..]));
        assert_eq!(read(&done, bytes), answer(Content::Bytes(vec![1, 2])));
        let null = json!({"type": "result", "requestId": "1", "output": null});
        assert_eq!(read(&null, None), answer(Content::Json(Some(Value::Null))));
    }

    #[test]
    fn tunnels_have_paseos_messages() {
        let target = |label: Option<&str>| Target {
            id: "one".into(),
            host: corso_tunnels::Host::read("127.0.0.1").unwrap(),
            port: 80.try_into().unwrap(),
            label: label.map(Into::into),
            slug: None,
        };
        for (message, expected) in [
            (
                ToPlugin::TunnelStatus {
                    request: "1".into(),
                    provider: "p".into(),
                },
                json!({"type": "tunnel.status", "requestId": "1", "providerId": "p"}),
            ),
            (
                ToPlugin::ForgetTunnelStatus {
                    request: "1".into(),
                },
                json!({"type": "tunnel.status.cancel", "requestId": "1"}),
            ),
            (
                ToPlugin::OpenTunnel {
                    provider: "p".into(),
                    target: target(Some("Web")),
                },
                json!({
                    "type": "tunnel.open", "exposureId": "one", "providerId": "p",
                    "target": {"id": "one", "host": "127.0.0.1", "port": 80, "label": "Web"},
                }),
            ),
            (
                ToPlugin::CloseTunnel("one".into()),
                json!({"type": "tunnel.close", "exposureId": "one"}),
            ),
        ] {
            assert_eq!(Value::from(Parcel::from(message).message), expected);
        }
        assert_eq!(shown(target(None)).get("label"), None);

        let of_tunnel = |what| Ok(FromPlugin::OfTunnel("one".into(), what));
        let event = |event| json!({"type": "tunnel.event", "exposureId": "one", "event": event});
        for (message, expected) in [
            (
                json!({"type": "connecting"}),
                News::Connecting { detail: None },
            ),
            (
                json!({"type": "ready", "url": "https://a.test", "stability": "stable"}),
                News::Ready {
                    url: "https://a.test".into(),
                    stability: Some(TunnelStability::Stable),
                    detail: None,
                },
            ),
            (
                json!({"type": "reconnecting", "reason": "lost"}),
                News::Reconnecting {
                    reason: Some("lost".into()),
                },
            ),
            (
                json!({"type": "error", "message": "bad"}),
                News::Failed {
                    message: "bad".into(),
                    recoverable: false,
                },
            ),
            (json!({"type": "closed"}), News::Closed { reason: None }),
        ] {
            let read = read(&event(message), None);
            assert_eq!(read, of_tunnel(OfTunnel::News(expected)));
        }
        let closed = json!({"type": "tunnel.closed", "exposureId": "one", "error": "bad"});
        assert_eq!(
            read(&closed, None),
            of_tunnel(OfTunnel::Gone(Some("bad".into())))
        );
    }

    #[test]
    fn a_message_that_does_not_fit_is_refused() {
        for (message, bytes) in [
            (json!({"type": "unknown"}), None),
            (json!({"type": "result"}), None),
            (
                json!({"type": "paseo_frame", "isBinary": true, "data": "a"}),
                None,
            ),
            (
                json!({"type": "paseo_frame", "isBinary": false}),
                Some(("data", &[1][..])),
            ),
            (json!({"type": "paseo_close"}), Some(("other", &[1][..]))),
        ] {
            assert!(read(&message, bytes).is_err(), "{message}");
        }
    }
}
