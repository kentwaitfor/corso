//! Paseo's messages between the daemon and a provider of a plugin.

use std::collections::BTreeMap;

use corso_core::agents::{Answer, Mode, ToolServers};
use corso_core::timeline::Metric;
use corso_system::preparing::Wrap;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Number, Value};

/// The only version there is.
pub const VERSION: u64 = 1;

/// Something that a provider can do, or that the daemon can ask of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Can {
    #[serde(rename = "prompt.message")]
    Message,
    #[serde(rename = "prompt.command")]
    Command,
    #[serde(rename = "prompt.image")]
    Image,
    #[serde(rename = "prompt.output_schema")]
    Form,
    #[serde(rename = "prompt.steer")]
    Steer,
    #[serde(rename = "session.can_stop_runtime")]
    SayIfIdle,
    #[serde(rename = "session.archive")]
    Archive,
    #[serde(rename = "session.configure")]
    Configure,
    #[serde(rename = "session.launch_wrap")]
    Wrap,
    #[serde(rename = "session.list")]
    List,
    #[serde(rename = "session.metrics")]
    Metrics,
    #[serde(rename = "session.persistence")]
    Persist,
    #[serde(rename = "session.revert.both")]
    RevertBoth,
    #[serde(rename = "session.revert.conversation")]
    RevertConversation,
    #[serde(rename = "session.revert.files")]
    RevertFiles,
    #[serde(rename = "session.subsession")]
    Helpers,
    #[serde(rename = "session.unarchive")]
    Unarchive,
    #[serde(rename = "permission")]
    Permission,
    #[serde(rename = "permission.tool_policy")]
    ToolPolicy,
    #[serde(rename = "request.cancel")]
    Cancel,
    #[serde(rename = "timeline.plugin")]
    OwnItems,
}

impl Can {
    pub const ALL: [Self; 21] = [
        Self::Message,
        Self::Command,
        Self::Image,
        Self::Form,
        Self::Steer,
        Self::SayIfIdle,
        Self::Archive,
        Self::Configure,
        Self::Wrap,
        Self::List,
        Self::Metrics,
        Self::Persist,
        Self::RevertBoth,
        Self::RevertConversation,
        Self::RevertFiles,
        Self::Helpers,
        Self::Unarchive,
        Self::Permission,
        Self::ToolPolicy,
        Self::Cancel,
        Self::OwnItems,
    ];

    pub fn name(self) -> String {
        match serde_json::to_value(self) {
            Ok(Value::String(name)) => name,
            _ => String::new(),
        }
    }

    /// Those that this daemon knows, in its own order.
    pub fn known(names: &[String]) -> Vec<Self> {
        let all = Self::ALL.into_iter();
        all.filter(|can| names.contains(&can.name())).collect()
    }
}

/// A program with everything it needs. This is how a provider's own program starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Program {
    pub command: String,
    pub args: Vec<String>,
    /// The whole environment.
    pub env: BTreeMap<String, String>,
}

/// The same for questions about what is installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MaybeProgram {
    #[serde(flatten)]
    pub program: Program,
    /// Whether it is there. Its name is as the user gave it if not.
    pub resolved: bool,
}

/// What a provider keeps to go back to a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    pub version: u64,
    pub data: Value,
}

impl Token {
    const PREFIX: &'static str = "plugin:";
    /// Where it is in what an agent keeps of its conversation.
    const FIELD: &'static str = "pluginProviderPersistence";

    /// The id of the conversation for everybody else.
    pub fn id(&self) -> String {
        format!("{}{}", Self::PREFIX, serde_json::json!(self))
    }

    pub fn of_id(id: &str) -> Result<Self, String> {
        let token = id.strip_prefix(Self::PREFIX);
        let token = token.ok_or("Invalid plugin provider persistence handle")?;
        serde_json::from_str(token).map_err(|error| error.to_string())
    }

    pub fn metadata(&self) -> Map<String, Value> {
        Map::from_iter([(Self::FIELD.into(), serde_json::json!(self))])
    }

    pub fn of(provider: &str, id: &str, metadata: &Map<String, Value>) -> Result<Self, String> {
        if let Some(token) = metadata.get(Self::FIELD) {
            return Self::deserialize(token).map_err(|error| error.to_string());
        }
        // Agents from before these were plugins.
        let was_acp = ["goose", "hermes", "mistral-vibe"].contains(&provider);
        if was_acp && !id.starts_with(Self::PREFIX) {
            return Ok(Self {
                version: 1,
                data: serde_json::json!({ "sessionId": id }),
            });
        }
        Self::of_id(id)
    }
}

/// JavaScript has no whole numbers, so a plugin can send any.
fn whole<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
    let number = Option::<Number>::deserialize(from)?;
    Ok(number.and_then(|number| {
        let rounded = || format!("{:.0}", number.as_f64()?).parse().ok();
        number.as_u64().or_else(rounded)
    }))
}

/// What a provider can say about its program.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
pub struct Installing {
    pub install_url: Option<String>,
    pub update_url: Option<String>,
    pub has_inspect: bool,
    pub has_check_for_updates: bool,
    pub has_update: bool,
}

/// A provider that a plugin brings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOffer {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub icon_path: Option<String>,
    pub docs_url: Option<String>,
    #[serde(default)]
    pub requires_configuration: bool,
    /// "on_demand" if only the user can have it asked again what it offers.
    pub catalog_refresh: Option<String>,
    #[serde(default)]
    pub has_catalog_cache_key: bool,
    #[serde(default)]
    pub has_status: bool,
    pub installation: Option<Installing>,
    /// Its program with the first arguments. There is none if the plugin does it all by itself.
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub launch_wrap: bool,
}

/// What the daemon asks or tells a provider outside of a connection.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum ToProvider {
    #[serde(rename = "provider.status")]
    Status {
        request_id: String,
        provider_id: String,
        request: Asking,
    },
    #[serde(rename = "provider.catalog_key")]
    CatalogKey {
        request_id: String,
        provider_id: String,
        options: Scope,
    },
    #[serde(rename = "provider.installation.inspect")]
    Inspect {
        request_id: String,
        provider_id: String,
        request: AskingInstalled,
    },
    #[serde(rename = "provider.installation.check_updates")]
    CheckUpdates {
        request_id: String,
        provider_id: String,
        request: AskingInstalled,
    },
    #[serde(rename = "provider.installation.update")]
    Update {
        request_id: String,
        provider_id: String,
        request: AskingInstalled,
    },
    /// Nobody waits for the answer any more.
    #[serde(rename = "provider.installation.cancel")]
    CancelInstallation { request_id: String },
    #[serde(rename = "provider.connect")]
    Connect {
        provider_id: String,
        connection_id: String,
        request: Box<Connect>,
    },
    #[serde(rename = "provider.send")]
    Send {
        connection_id: String,
        acceptance_id: String,
        input: Box<Input>,
    },
    #[serde(rename = "provider.close")]
    Close { connection_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Asking {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<Program>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskingInstalled {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<MaybeProgram>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "scope", rename_all = "lowercase")]
pub enum Scope {
    Workspace {
        cwd: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        launch: Option<Program>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connect {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<Program>,
    pub client_info: Client,
    pub versions: [u64; 1],
    pub capabilities: Vec<Can>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Client {
    pub name: &'static str,
    pub title: &'static str,
    pub version: String,
}

/// What the daemon tells a provider over a connection.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum Input {
    #[serde(rename = "catalog")]
    Catalog {
        request_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    #[serde(rename = "sessions")]
    Sessions {
        request_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        limit: usize,
    },
    #[serde(rename = "session.open")]
    Open {
        request_id: String,
        session_id: String,
        config: Box<Setup>,
        #[serde(skip_serializing_if = "Option::is_none")]
        persistence: Option<Token>,
        history: History,
    },
    #[serde(rename = "session.prompt")]
    Prompt {
        session_id: String,
        prompt: Box<OnePrompt>,
    },
    #[serde(rename = "session.interrupt")]
    Interrupt {
        request_id: String,
        session_id: String,
    },
    #[serde(rename = "session.permission")]
    Permission {
        session_id: String,
        permission_id: String,
        response: Answer,
    },
    #[serde(rename = "session.configure")]
    Configure {
        request_id: String,
        session_id: String,
        changes: Changes,
    },
    #[serde(rename = "session.revert")]
    Revert {
        request_id: String,
        session_id: String,
        token: Value,
        scope: &'static str,
    },
    #[serde(rename = "session.archive")]
    Archive {
        request_id: String,
        persistence: Token,
    },
    #[serde(rename = "session.unarchive")]
    Unarchive {
        request_id: String,
        persistence: Token,
    },
    #[serde(rename = "session.can_stop_runtime")]
    AskIfIdle {
        request_id: String,
        session_id: String,
    },
    #[serde(rename = "session.close")]
    Close {
        request_id: String,
        session_id: String,
    },
    #[serde(rename = "request.cancel")]
    Cancel { request_id: String },
}

impl Input {
    /// What the provider has to be able to do for it.
    pub fn needs(&self) -> Vec<Can> {
        let of = |all: &[(bool, Can)]| {
            let needed = all.iter().filter(|(is_needed, _)| *is_needed);
            needed.map(|(_, can)| *can).collect()
        };
        match self {
            Self::Catalog { .. } | Self::Interrupt { .. } | Self::Close { .. } => vec![],
            Self::Sessions { .. } => vec![Can::List],
            Self::Open {
                config,
                persistence,
                ..
            } => of(&[
                (persistence.is_some(), Can::Persist),
                (config.tool_policy.is_some(), Can::ToolPolicy),
                (config.wrap.is_some(), Can::Wrap),
            ]),
            Self::Prompt { prompt, .. } => {
                let has_picture = match &prompt.input {
                    Words::Message { content } => content.iter().any(|one| one["type"] == "image"),
                    Words::Command { .. } => false,
                };
                of(&[
                    (prompt.delivery == Delivery::Steer, Can::Steer),
                    (matches!(prompt.input, Words::Command { .. }), Can::Command),
                    (matches!(prompt.input, Words::Message { .. }), Can::Message),
                    (has_picture, Can::Image),
                    (prompt.output_schema.is_some(), Can::Form),
                ])
            }
            Self::Permission { .. } => vec![Can::Permission],
            Self::Configure { .. } => vec![Can::Configure],
            Self::Revert { scope, .. } => vec![match *scope {
                "conversation" => Can::RevertConversation,
                "files" => Can::RevertFiles,
                _ => Can::RevertBoth,
            }],
            Self::Archive { .. } => vec![Can::Archive],
            Self::Unarchive { .. } => vec![Can::Unarchive],
            Self::AskIfIdle { .. } => vec![Can::SayIfIdle],
            Self::Cancel { .. } => vec![Can::Cancel],
        }
    }

    /// The conversation that it is for. An opening is for none yet.
    pub fn session(&self) -> Option<&str> {
        match self {
            Self::Prompt { session_id, .. }
            | Self::Interrupt { session_id, .. }
            | Self::Permission { session_id, .. }
            | Self::Configure { session_id, .. }
            | Self::Revert { session_id, .. }
            | Self::AskIfIdle { session_id, .. }
            | Self::Close { session_id, .. } => Some(session_id),
            _ => None,
        }
    }
}

/// How a conversation is opened.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    pub mcp_servers: ToolServers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_policy: Option<Preapproved>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_option: Option<String>,
    /// The same as `provider_options`, for plugins from before those.
    pub settings: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_options: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub persist: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap: Option<Wrap>,
}

/// The tools that need no permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preapproved {
    pub preapproved: Vec<corso_core::agents::ToolRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum History {
    Replay,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Auto,
    Steer,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde asks for a reference"
)]
fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnePrompt {
    pub client_message_id: String,
    pub delivery: Delivery,
    pub input: Words,
    #[serde(skip_serializing_if = "is_false")]
    pub clear_pending_permissions: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

/// What the user wrote, or one of the provider's commands.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Words {
    Message { content: Vec<Value> },
    Command { name: String, arguments: String },
}

/// The outer `None` leaves a value as it is, and the inner one takes it away.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_option: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_options: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Map<String, Value>>,
}

/// Whether a provider can be used now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Availability {
    pub available: bool,
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Inspected {
    Installed { version: Option<String> },
    NotInstalled,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Checked {
    Current,
    Available {
        versions: Option<Vec<String>>,
        message: Option<String>,
    },
    Unknown {
        message: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Updated {
    Succeeded { message: Option<String> },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Wrong {
    pub message: String,
    pub code: Option<String>,
    pub diagnostic: Option<String>,
}

impl From<String> for Wrong {
    fn from(message: String) -> Self {
        Self {
            message,
            code: None,
            diagnostic: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Level {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub is_default: Option<bool>,
    #[serde(default)]
    pub metadata: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneModel {
    pub id: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub is_selectable: Option<bool>,
    pub label: String,
    pub description: Option<String>,
    pub is_default: Option<bool>,
    #[serde(default)]
    pub metadata: Map<String, Value>,
    #[serde(default, deserialize_with = "whole")]
    pub context_window_max_tokens: Option<u64>,
    pub thinking_options: Option<Vec<Level>>,
    pub default_thinking_option_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneMode {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color_tier: Option<String>,
    pub permission_tier: Option<String>,
    pub is_unattended: Option<bool>,
}

impl From<OneMode> for Mode {
    fn from(mode: OneMode) -> Self {
        Self {
            id: mode.id,
            label: mode.label,
            description: mode.description,
            icon: mode.icon,
            color_tier: mode.color_tier,
            permission_tier: mode.permission_tier,
            unattended: mode.is_unattended,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choices {
    pub models: Vec<OneModel>,
    pub modes: Vec<OneMode>,
    pub thinking_options: Option<Vec<Level>>,
    pub default_model: Option<String>,
    pub default_mode: Option<String>,
    pub default_thinking_option: Option<String>,
}

/// A setting in the form before `controls`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum OldSetting {
    Toggle {
        id: String,
        label: String,
        description: Option<String>,
        value: bool,
    },
    Select {
        id: String,
        label: String,
        description: Option<String>,
        value: Option<String>,
        options: Vec<OldChoice>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OldChoice {
    pub label: String,
    pub value: String,
}

/// How a conversation is set.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub model: Option<String>,
    pub mode: Option<String>,
    pub thinking_option: Option<String>,
    pub modes: Vec<OneMode>,
    pub controls: Option<Vec<corso_core::agents::Setting>>,
    pub provider_options: Option<Map<String, Value>>,
    pub settings: Option<Vec<OldSetting>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub persistence: Token,
    pub cwd: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Notice {
    pub severity: String,
    pub title: String,
    pub description: Option<String>,
    pub dismissed: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnState {
    Started,
    Completed,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Taken {
    Turn { turn_id: String },
    Steer { turn_id: String },
    Completed,
    Failed { error: Wrong },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedSession {
    pub session_id: String,
    pub parent_session_id: Option<String>,
    pub tool_call_id: Option<String>,
    pub capabilities: Vec<String>,
    /// "core" if the daemon opens it again, and "parent" if its parent does.
    pub restoration: String,
    pub persistence: Option<Token>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
pub struct Usage {
    #[serde(deserialize_with = "whole")]
    input_tokens: Option<u64>,
    #[serde(deserialize_with = "whole")]
    cached_input_tokens: Option<u64>,
    #[serde(deserialize_with = "whole")]
    output_tokens: Option<u64>,
    total_cost_usd: Option<f64>,
    #[serde(deserialize_with = "whole")]
    context_window_max_tokens: Option<u64>,
    #[serde(deserialize_with = "whole")]
    context_window_used_tokens: Option<u64>,
}

impl From<Usage> for corso_core::agents::Usage {
    fn from(usage: Usage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            cached_input_tokens: usage.cached_input_tokens,
            output_tokens: usage.output_tokens,
            total_cost_usd: usage.total_cost_usd,
            context_window_max_tokens: usage.context_window_max_tokens,
            context_window_used_tokens: usage.context_window_used_tokens,
        }
    }
}

/// What a provider tells.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum Said {
    #[serde(rename = "session.can_stop_runtime")]
    IsIdle {
        request_id: String,
        session_id: String,
        can_stop: bool,
    },
    #[serde(rename = "catalog")]
    Catalog {
        request_id: String,
        catalog: Choices,
    },
    #[serde(rename = "sessions")]
    Sessions {
        request_id: String,
        sessions: Vec<Listed>,
    },
    #[serde(rename = "request.completed")]
    Done { request_id: String },
    #[serde(rename = "request.failed")]
    NotDone { request_id: String, error: Wrong },
    #[serde(rename = "session.opened")]
    Opened(OpenedSession),
    #[serde(rename = "session.ready")]
    Ready {
        request_id: Option<String>,
        session_id: String,
    },
    #[serde(rename = "session.closed")]
    Closed {
        session_id: String,
        error: Option<Wrong>,
    },
    #[serde(rename = "session.runtime_failed")]
    Broke { session_id: String, error: Wrong },
    #[serde(rename = "session.persistence")]
    Saved {
        session_id: String,
        persistence: Token,
    },
    #[serde(rename = "session.prompt_result")]
    Took {
        session_id: String,
        client_message_id: String,
        result: Taken,
    },
    #[serde(rename = "session.turn")]
    Turn {
        session_id: String,
        turn_id: String,
        state: TurnState,
        error: Option<Wrong>,
        #[serde(default)]
        metrics: Vec<Metric>,
    },
    #[serde(rename = "session.usage")]
    Used {
        session_id: String,
        turn_id: Option<String>,
        usage: Usage,
    },
    #[serde(rename = "session.metrics")]
    Measured {
        session_id: String,
        metrics: Vec<Metric>,
    },
    #[serde(rename = "session.config")]
    Set {
        session_id: String,
        config: Box<Settings>,
    },
    #[serde(rename = "session.commands")]
    Commands {
        session_id: String,
        commands: Vec<OneCommand>,
    },
    #[serde(rename = "session.permission")]
    Asks {
        session_id: String,
        request: Map<String, Value>,
    },
    #[serde(rename = "session.permission_resolved")]
    Resolved {
        session_id: String,
        permission_id: String,
    },
    #[serde(rename = "session.notice")]
    Notice { session_id: String, notice: Notice },
    #[serde(rename = "timeline.item")]
    Item {
        session_id: String,
        item: Map<String, Value>,
        timestamp: Option<String>,
    },
}

impl Said {
    /// The conversation that it is about.
    pub fn session(&self) -> Option<&str> {
        match self {
            Self::Catalog { .. }
            | Self::Sessions { .. }
            | Self::Done { .. }
            | Self::NotDone { .. } => None,
            Self::Opened(OpenedSession { session_id, .. })
            | Self::IsIdle { session_id, .. }
            | Self::Ready { session_id, .. }
            | Self::Closed { session_id, .. }
            | Self::Broke { session_id, .. }
            | Self::Saved { session_id, .. }
            | Self::Took { session_id, .. }
            | Self::Turn { session_id, .. }
            | Self::Used { session_id, .. }
            | Self::Measured { session_id, .. }
            | Self::Set { session_id, .. }
            | Self::Commands { session_id, .. }
            | Self::Asks { session_id, .. }
            | Self::Resolved { session_id, .. }
            | Self::Notice { session_id, .. }
            | Self::Item { session_id, .. } => Some(session_id),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_conversation_s_id_holds_what_the_provider_keeps() {
        let token = Token {
            version: 1,
            data: json!({ "b": 1, "a": "x" }),
        };
        let id = token.id();
        assert_eq!(id, r#"plugin:{"version":1,"data":{"b":1,"a":"x"}}"#);
        assert_eq!(Token::of_id(&id), Ok(token.clone()));
        let none = Map::new();
        assert_eq!(Token::of("p", &id, &none), Ok(token.clone()));
        assert_eq!(Token::of("p", "other", &token.metadata()), Ok(token));
        assert!(Token::of("p", "other", &none).is_err());
        // These were no plugins before.
        let earlier = Token::of("goose", "other", &none).unwrap();
        assert_eq!(earlier.data, json!({ "sessionId": "other" }));
    }

    #[test]
    fn abilities_that_the_daemon_does_not_know_are_left_out() {
        let names = ["session.list", "invented", "prompt.message"].map(Into::into);
        assert_eq!(Can::known(&names), [Can::Message, Can::List]);
        assert_eq!(Can::known(&Can::ALL.map(Can::name)), Can::ALL);
    }

    /// Paseo's plugins refuse messages with a field that is null where it can only be missing.
    #[test]
    fn what_is_not_set_is_left_out() {
        let prompt = |clears| OnePrompt {
            client_message_id: "m".into(),
            delivery: Delivery::Steer,
            input: Words::Message { content: vec![] },
            clear_pending_permissions: clears,
            output_schema: None,
        };
        let mut expected = json!({
            "clientMessageId": "m",
            "delivery": "steer",
            "input": { "type": "message", "content": [] },
        });
        assert_eq!(json!(prompt(false)), expected);
        expected["clearPendingPermissions"] = true.into();
        assert_eq!(json!(prompt(true)), expected);
        // Here null takes the value away.
        let changes = Changes {
            model: Some(None),
            ..Changes::default()
        };
        assert_eq!(json!(changes), json!({ "model": null }));
    }
}
