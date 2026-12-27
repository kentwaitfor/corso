//! What the log says about Claude. See [`Journal`].

use std::sync::Mutex;
use std::time::Duration;

use corso_core::agents::Outcome;
use corso_system::child::lock;
use corso_system::log_values::Json;
use serde_json::{Map, Value, json};

use super::{ID, models};
use crate::adapters::journal::{Journal, MODULE};
use crate::providers::{Event, What};

/// Who began what Claude works on. The names are Paseo's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    Foreground,
    Autonomous,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Foreground => "foreground",
            Self::Autonomous => "autonomous",
        }
    }
}

pub struct Claudes {
    journal: Journal,
    /// The conversation, as far as Claude Code named it.
    session: Mutex<Option<String>>,
    stage: Mutex<Stage>,
}

macro_rules! debug {
    ($journal:expr, $($line:tt)+) => {
        tracing::debug!(module = MODULE, shared = ?$journal.journal.about(None, None), $($line)+)
    };
}

/// The first of these texts that is not empty.
fn first<const N: usize>(found: [&Value; N]) -> Option<&str> {
    let texts = found.into_iter().filter_map(Value::as_str).map(str::trim);
    texts.into_iter().find(|text| !text.is_empty())
}

/// What a message is about.
fn identifiers(message: &Value) -> Value {
    let event = &message["event"];
    let places = [message, event, &event["message"], &message["message"]];
    let named = |name: &str| first(places.map(|place| &place[name]));
    let has_own = ["user", "assistant", "system"].map(|kind| message["type"] == kind);
    let own = match has_own.contains(&true) {
        true => &message["uuid"],
        false => &Value::Null,
    };
    let id = first([
        &message["message_id"],
        &event["message_id"],
        &event["message"]["id"],
        &event["message"]["message_id"],
        &message["message"]["id"],
        &message["message"]["message_id"],
        own,
    ]);
    let all = [
        ("taskId", named("task_id")),
        ("parentMessageId", named("parent_message_id")),
        ("messageId", id),
    ];
    let known = all.into_iter().filter_map(|(name, id)| Some((name, id?)));
    let known = known.map(|(name, id)| (name.to_owned(), id.into()));
    Value::Object(known.collect::<Map<_, _>>())
}

/// What Claude Code starts with, without the values that can be secret.
fn summary(options: &Value, variables: usize) -> Value {
    let text = |name: &str| options[name].as_str();
    let is_on = |name: &str| options[name] == true;
    let servers = options["mcpServers"].as_object();
    let mut servers: Vec<_> = servers.into_iter().flat_map(Map::keys).collect();
    servers.sort();
    let prompt = &options["systemPrompt"];
    let mode = match prompt {
        Value::Null => "none",
        Value::String(text) if text.is_empty() => "none",
        Value::String(_) => "string",
        prompt if prompt["type"] == "preset" => "preset",
        _ => "custom",
    };
    json!({
        "cwd": text("cwd"),
        "permissionMode": text("permissionMode"),
        "model": text("model"),
        "includePartialMessages": is_on("includePartialMessages"),
        "settingSources": options["settingSources"].as_array().cloned().unwrap_or_default(),
        "enableFileCheckpointing": is_on("enableFileCheckpointing"),
        "hasResume": text("resume").is_some_and(|id| !id.is_empty()),
        "maxThinkingTokens": options["maxThinkingTokens"].as_u64(),
        "hasEnv": true,
        "envKeyCount": variables,
        "hasMcpServers": !servers.is_empty(),
        "mcpServerNames": servers,
        "systemPromptMode": mode,
        "systemPromptPreset": prompt["preset"].as_str(),
        "hasCanUseTool": true,
        "hasSpawnOverride": true,
        "hasStderrHandler": true,
        "pathToClaudeCodeExecutable": text("pathToClaudeCodeExecutable"),
        "persistSession": options["persistSession"].as_bool(),
        "fastMode": options["settings"]["fastMode"] == true,
    })
}

impl Claudes {
    /// `session` is an earlier conversation that goes on.
    pub fn new(agent: &str, session: Option<String>) -> Self {
        Self {
            journal: Journal::new("claude", ID, agent),
            session: Mutex::new(session),
            stage: Mutex::new(Stage::Idle),
        }
    }

    fn session(&self) -> Option<String> {
        lock(&self.session).clone()
    }

    fn details(&self, step: &str, turn: Option<&str>, more: impl FnOnce() -> Value) {
        let session = self.session();
        self.journal.details(step, session.as_deref(), turn, more);
    }

    fn goes_to(&self, stage: Stage, reason: &str) {
        let before = std::mem::replace(&mut *lock(&self.stage), stage);
        if before != stage {
            let (from, to) = (before.name(), stage.name());
            debug!(self, from, to, reason, "Claude turn state transition");
        }
    }

    /// The user begins a turn.
    pub fn is_asked(&self) {
        self.goes_to(Stage::Foreground, "foreground turn started");
    }

    /// Claude did not get the user's message.
    pub fn is_abandoned(&self) {
        self.goes_to(Stage::Idle, "foreground turn terminal");
    }

    pub fn tells(&self, event: &Event) {
        self.journal.tells(self.session().as_deref(), event);
        match &event.what {
            What::Began => self.goes_to(Stage::Autonomous, "autonomous turn started"),
            What::Ended(outcome) => {
                let asked = *lock(&self.stage) == Stage::Foreground;
                let reason = match outcome {
                    _ if asked => "foreground turn terminal",
                    Outcome::Completed { .. } => "autonomous turn completed",
                    _ => "autonomous turn terminal",
                };
                self.goes_to(Stage::Idle, reason);
            }
            _ => {}
        }
    }

    pub fn starts(&self, options: &Value, variables: usize) {
        debug!(
            self,
            claudeBinary = options["pathToClaudeCodeExecutable"].as_str(),
            pathEnvKey = "PATH",
            pathIncludesClaudeLocalBin = false,
            "Resolved Claude executable"
        );
        debug!(self, options = ?Json(summary(options, variables)), "claude query");
    }

    /// Claude Code says something.
    pub fn hears(&self, turn: Option<&str>, message: &Value) {
        self.details("raw_event", turn, || {
            json!({
                "messageType": message["type"],
                "messageSubtype": message["subtype"],
                "messageUuid": message["uuid"],
                "rawEvent": message,
            })
        });
        if message["type"] == "system" && message["subtype"] == "init" {
            self.meets(message);
        }
    }

    /// The result of a stopped turn comes when that is over, so it means nothing any more.
    pub fn ends_late(&self, message: &Value) {
        if message["type"] == "result" && message["subtype"] != "success" {
            debug!(
                self,
                "Suppressing stale non-success result from interrupted request"
            );
        }
    }

    /// Claude Code says which conversation and which model it has.
    fn meets(&self, message: &Value) {
        if let Some(now) = first([&message["session_id"]]) {
            let before = self.session();
            match before.as_deref() {
                None => debug!(
                    self,
                    sessionId = now,
                    "Claude session ID set for the first time"
                ),
                Some(before) if before == now => {
                    debug!(
                        self,
                        sessionId = now,
                        "Claude session ID unchanged (same value)"
                    );
                }
                Some(before) => tracing::warn!(
                    module = MODULE,
                    shared = ?self.journal.about(None, None),
                    existingSessionId = before,
                    newSessionId = now,
                    "Claude session ID changed in init message; accepting new session"
                ),
            }
        }
        if let Some(model) = first([&message["model"]]) {
            debug!(
                self,
                runtimeModel = model,
                normalizedRuntimeModel = ?Json(models::id(model)),
                "Captured runtime model from SDK init"
            );
        }
    }

    /// The daemon knows what the message means. `session` is the conversation as it is now.
    pub fn understands(&self, session: Option<&str>, turn: Option<&str>, message: &Value) {
        if lock(&self.session).as_deref() != session {
            *lock(&self.session) = session.map(str::to_owned);
        }
        self.details("parsed_event", turn, || {
            json!({
                "messageType": message["type"],
                "identifiers": identifiers(message),
                "rawEvent": message,
            })
        });
    }

    /// Claude Code is told to stop, or has done so after `took`.
    pub fn interrupts(&self, took: Option<Duration>) {
        let step = match took {
            None => "query_operation.start",
            Some(_) => "query_operation.settled",
        };
        self.details(step, None, || {
            let took = took.and_then(|took| u64::try_from(took.as_millis()).ok());
            json!({ "label": "interruptActiveTurn query.interrupt()", "durationMs": took })
        });
    }

    /// Claude Code does not run, so there is nothing to stop.
    pub fn has_nothing_to_stop(&self) {
        let nothing = || json!({});
        self.details("interrupt.no_query", None, nothing);
    }

    pub fn closes(&self, turn: Option<&str>, runs: bool) {
        let stage = *lock(&self.stage);
        self.details("session_close.start", turn, || {
            json!({
                "turnState": stage.name(),
                "hasQuery": runs,
                "hasInput": runs,
                "hasActiveForegroundTurnId": stage == Stage::Foreground,
            })
        });
    }

    pub fn is_closed(&self) {
        let stage = lock(&self.stage).name();
        self.details(
            "session_close.complete",
            None,
            || json!({ "turnState": stage }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_tells_no_secret_of_what_claude_starts_with() {
        let options = json!({
            "cwd": "/work",
            "model": "claude-x",
            "systemPrompt": { "type": "preset", "preset": "claude_code", "append": "planted" },
            "mcpServers": { "b": { "headers": { "Authorization": "planted" } }, "a": {} },
            "settings": { "fastMode": true, "apiKeyHelper": "planted" },
            "extraArgs": { "x": "planted" },
        });
        let summary = summary(&options, 3);
        assert!(!summary.to_string().contains("planted"));
        assert_eq!(summary["mcpServerNames"], json!(["a", "b"]));
        assert_eq!(summary["systemPromptPreset"], "claude_code");
        assert_eq!(summary["fastMode"], true);
    }

    #[test]
    fn a_message_is_named_by_what_it_carries_before_its_own_id() {
        let answer = json!({ "type": "assistant", "uuid": "u", "message": { "id": "m" } });
        assert_eq!(identifiers(&answer), json!({ "messageId": "m" }));
        let system = json!({ "type": "system", "uuid": "u", "task_id": " t " });
        let both = json!({ "taskId": "t", "messageId": "u" });
        assert_eq!(identifiers(&system), both);
        let piece = json!({ "type": "stream_event", "uuid": "u" });
        assert_eq!(identifiers(&piece), json!({}));
    }
}
