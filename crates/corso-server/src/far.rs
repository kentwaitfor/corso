//! What this daemon itself wants on another one: it goes there, asks a few things and leaves.

use std::borrow::Cow;
use std::time::Duration;

use corso_protocol::DaemonPermission;
use serde_json::{Map, Value, json};
use tokio::time::timeout;
use uuid::Uuid;

use super::Daemon;
use super::hosts::{Caller, Fault, Listener, Passed, Speaker};
use super::rights::Rights;

/// How long the other daemon may take to answer.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// What Paseo's own client can do. The other daemon writes its answers for it.
const ABILITIES: [&str; 27] = [
    "agent_active_turn_behaviors",
    "all_providers",
    "background_agents",
    "compact_provider_snapshots",
    "custom_mode_icons",
    "evolvable_hello_rejection",
    "explicit_event_subscriptions",
    "hello_rejection",
    "owned_subscriptions",
    "plugin_binary_payloads",
    "plugin_timeline_items",
    "project_updates",
    "projected_subagent_timeline",
    "projectless_workspaces",
    "provider_snapshot_references",
    "provider_subagents",
    "reasoning_merge_enum",
    "selective_agent_timeline",
    "terminal_chunked_replay",
    "terminal_reflowable_snapshot",
    "timeline_notifications",
    "timeline_provider_switches",
    "timeline_replacement_invalidation",
    "timeline_rewind_operations",
    "workspace_setup_blocked",
    "workspace_setup_observation",
    "workspace_waiting_status",
];

/// Why something did not work there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setback {
    pub text: String,
    pub code: Option<Cow<'static, str>>,
    /// The request went out, and nobody knows what became of it.
    pub is_unknown: bool,
}

impl Setback {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            code: None,
            is_unknown: false,
        }
    }

    /// The same for somebody who knows that nothing was changed.
    pub fn known(self) -> Self {
        Self {
            is_unknown: false,
            ..self
        }
    }
}

impl From<Fault> for Setback {
    fn from(Fault { code, message }: Fault) -> Self {
        Self {
            code: Some(code.into()),
            ..Self::new(message)
        }
    }
}

/// A stay on another daemon. It ends when this is dropped.
pub struct Visit {
    speaker: Speaker,
    listener: Listener,
    features: Map<String, Value>,
}

impl Visit {
    /// Goes to the daemon with this id, with all rights that it gives to this one.
    pub async fn begin(daemon: &Daemon, server: &str) -> Result<Self, Setback> {
        let permissions: Vec<DaemonPermission> = Rights::owner().list().to_vec();
        let caller = Caller {
            source: "mcp".into(),
            session: "mcp".into(),
            scope: Uuid::new_v4().to_string(),
            permissions,
        };
        let (mut speaker, mut listener) = daemon.hosts.open(server, caller).await?;
        let abilities = ABILITIES.map(|name| (name.to_owned(), Value::from(true)));
        let hello = json!({
            "type": "hello",
            "clientId": Uuid::new_v4().to_string(),
            "clientType": "cli",
            "protocolVersion": corso_core::access::PROTOCOL_VERSION,
            "capabilities": Map::from_iter(abilities),
        });
        speaker.say(Passed::Text(hello.to_string()))?;
        loop {
            let (passed, receipt) = listener.next().await?;
            receipt.give();
            let Some(mut message) = message(&passed) else {
                continue;
            };
            let info = &mut message["payload"];
            if info["status"] == "server_info" {
                let features = match info["features"].take() {
                    Value::Object(features) => features,
                    _ => Map::new(),
                };
                return Ok(Self {
                    speaker,
                    listener,
                    features,
                });
            }
        }
    }

    /// Whether the other daemon can do this.
    pub fn offers(&self, feature: &str) -> bool {
        self.features.get(feature) == Some(&Value::Bool(true))
    }

    /// Asks one thing, and returns what the answer carries.
    pub async fn ask(&mut self, request: Value) -> Result<Value, Setback> {
        self.ask_for(request, PATIENCE).await
    }

    pub async fn ask_for(&mut self, request: Value, longest: Duration) -> Result<Value, Setback> {
        let kind = request["type"].as_str().unwrap_or_default().to_owned();
        match timeout(longest, self.ask_patiently(request)).await {
            Ok(answered) => answered,
            Err(_) => Err(Setback {
                code: Some("DAEMON_REQUEST_TIMEOUT".into()),
                ..Setback::new(format!(
                    "No response to {kind} after {}ms",
                    longest.as_millis()
                ))
            }),
        }
    }

    /// The same for something that takes as long as it takes.
    pub async fn ask_patiently(&mut self, request: Value) -> Result<Value, Setback> {
        let id = self.request(request)?;
        loop {
            let mut message = self.hear().await?;
            if message["payload"]["requestId"] == *id {
                return answer(&mut message);
            }
        }
    }

    /// Sends a request. The answer has the same `requestId` as this returns.
    pub fn request(&mut self, mut request: Value) -> Result<String, Setback> {
        let id = Uuid::new_v4().to_string();
        request["requestId"] = id.as_str().into();
        let request = json!({ "type": "session", "message": request });
        self.speaker.say(Passed::Text(request.to_string()))?;
        Ok(id)
    }

    /// The next thing that the other daemon says.
    pub async fn hear(&mut self) -> Result<Value, Setback> {
        loop {
            let (passed, receipt) = self.listener.next().await.map_err(|fault| Setback {
                text: fault.message,
                code: Some("DAEMON_CONNECTION_LOST".into()),
                is_unknown: true,
            })?;
            receipt.give();
            if let Some(message) = message(&passed) {
                return Ok(message);
            }
        }
    }
}

/// What an answer carries.
pub fn answer(message: &mut Value) -> Result<Value, Setback> {
    let payload = message["payload"].take();
    match message["type"] == "rpc_error" {
        true => Err(refusal(&payload)),
        false => Ok(payload),
    }
}

/// What a session on the other daemon says. Nothing that is asked here is answered in bytes.
fn message(passed: &Passed) -> Option<Value> {
    let Passed::Text(text) = passed else {
        return None;
    };
    let mut outer: Value = serde_json::from_str(text).ok()?;
    Some(outer["message"].take())
}

/// An error in the words of Paseo's client.
fn refusal(payload: &Value) -> Setback {
    let of = |name: &str| payload[name].as_str().filter(|text| !text.is_empty());
    let mut text = of("error").unwrap_or_default().to_owned();
    for name in ["requestType", "code"] {
        if let Some(value) = of(name) {
            text.push_str(&format!(" {name}={value}"));
        }
    }
    Setback {
        code: of("code").map(|code| code.to_owned().into()),
        ..Setback::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_says_what_was_asked() {
        let payload = json!({ "error": "no", "requestType": "ping", "code": "odd" });
        let known = refusal(&payload);
        assert_eq!(known.text, "no requestType=ping code=odd");
        assert_eq!(known.code.as_deref(), Some("odd"));
        assert_eq!(refusal(&json!({ "error": "no" })), Setback::new("no"));
    }
}
