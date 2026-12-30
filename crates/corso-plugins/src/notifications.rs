//! What plugins may tell the user, and how often. The words and the numbers are Paseo's.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use corso_core::agents::notices::shorten;
use corso_core::timeline::plain_text::is_space;
use corso_events::PluginNotice;
use corso_protocol::PluginNotificationOpenTargetOption as Open;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::sessions::PluginId;

const LONGEST_TITLE: usize = 160;
const LONGEST_BODY: usize = 500;
const LONGEST_KEY: usize = 128;
const LONGEST_ID: usize = 256;
/// In bytes of JSON.
const LARGEST_OPEN: usize = 1024;
const LARGEST_DATA: usize = 1024;

/// How long a key stands for the notification that had it.
const SAME: Duration = Duration::from_secs(60);
/// For the notifications about one agent, or for all that are about none.
const PER_SCOPE: Limit = Limit {
    at_once: 10.0,
    every: Duration::from_secs(6),
};
/// For those about all agents together, so that a plugin gains nothing by making agents up.
const ABOUT_AGENTS: Limit = Limit {
    at_once: 60.0,
    every: Duration::from_secs(1),
};
/// By then the keys of a scope do not count any more, and its bucket is full again.
const FORGOTTEN: Duration = SAME;

/// What became of a notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Sent {
        #[serde(rename = "notificationId")]
        id: String,
    },
    /// The user looks at what it is about already. Its key stays free.
    Suppressed {
        reason: Seen,
    },
    Deduplicated,
    RateLimited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Seen {
    Focused,
}

/// Why something cannot be a notification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unfit(String);

impl Unfit {
    fn new(what: &str) -> Self {
        Self(format!("Plugin notification {what}"))
    }
}

/// Sends the notifications of a plugin while it runs.
#[derive(Debug)]
pub(crate) struct Notifier {
    scopes: HashMap<Scope, Sending>,
    about_agents: Bucket,
}

/// What a notification shares its limits with.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Scope {
    Plugin,
    Agent(String),
}

#[derive(Debug)]
struct Sending {
    bucket: Bucket,
    last: Instant,
    /// The keys that count, and until when.
    keys: HashMap<String, Instant>,
}

#[derive(Debug, Clone, Copy)]
struct Limit {
    at_once: f64,
    /// When there is room for one more.
    every: Duration,
}

/// Has room for a few notifications, and gets more with time.
#[derive(Debug)]
struct Bucket {
    limit: Limit,
    room: f64,
    since: Instant,
}

impl Bucket {
    fn new(limit: Limit, now: Instant) -> Self {
        Self {
            limit,
            room: limit.at_once,
            since: now,
        }
    }

    fn has_room(&mut self, now: Instant) -> bool {
        let more = now
            .duration_since(self.since)
            .div_duration_f64(self.limit.every);
        self.room = self.limit.at_once.min(self.room + more);
        self.since = now;
        self.room >= 1.0
    }

    fn take(&mut self) {
        self.room -= 1.0;
    }
}

impl Sending {
    fn new(now: Instant) -> Self {
        Self {
            bucket: Bucket::new(PER_SCOPE, now),
            last: now,
            keys: HashMap::new(),
        }
    }

    /// Takes the room for one, or says why it is not sent. `others` is a bucket that has to have room too.
    fn admit(
        &mut self,
        key: Option<&String>,
        mut others: Option<&mut Bucket>,
        now: Instant,
    ) -> Result<(), Outcome> {
        self.keys.retain(|_, until| *until > now);
        if key.is_some_and(|key| self.keys.contains_key(key)) {
            return Err(Outcome::Deduplicated);
        }
        // Both are looked at, so that both get what time brings.
        let has_room = self.bucket.has_room(now);
        let others_have = others.as_mut().is_none_or(|others| others.has_room(now));
        if !has_room || !others_have {
            return Err(Outcome::RateLimited);
        }
        self.bucket.take();
        if let Some(others) = others {
            others.take();
        }
        self.last = now;
        Ok(())
    }
}

impl Notifier {
    pub fn new(now: Instant) -> Self {
        Self {
            scopes: HashMap::new(),
            about_agents: Bucket::new(ABOUT_AGENTS, now),
        }
    }

    /// `show` tells the user, and returns `false` if they look at what it is about already.
    pub fn send(
        &mut self,
        plugin: &PluginId,
        input: &Value,
        now: Instant,
        show: impl FnOnce(PluginNotice) -> bool,
    ) -> Result<Outcome, Unfit> {
        let (notice, key) = read(plugin, input)?;
        let recent = |sending: &Sending| now.duration_since(sending.last) < FORGOTTEN;
        self.scopes.retain(|_, sending| recent(sending));
        let agent = notice.agent().map(str::to_owned);
        let others = agent.is_some().then_some(&mut self.about_agents);
        let admitted = match self.scopes.entry(agent.map_or(Scope::Plugin, Scope::Agent)) {
            Entry::Occupied(known) => {
                let sending = known.into_mut();
                sending.admit(key.as_ref(), others, now).map(|()| sending)
            }
            // One that sends nothing is not kept, so that there is an end to them.
            Entry::Vacant(free) => {
                let mut sending = Sending::new(now);
                let admitted = sending.admit(key.as_ref(), others, now);
                admitted.map(|()| free.insert(sending))
            }
        };
        let sending = match admitted {
            Ok(sending) => sending,
            Err(outcome) => return Ok(outcome),
        };
        let id = notice.id.clone();
        if !show(notice) {
            let reason = Seen::Focused;
            return Ok(Outcome::Suppressed { reason });
        }
        if let Some(key) = key {
            sending.keys.insert(key, now + SAME);
        }
        Ok(Outcome::Sent { id })
    }
}

/// The notice and its key.
fn read(plugin: &PluginId, input: &Value) -> Result<(PluginNotice, Option<String>), Unfit> {
    let unfit = Unfit::new;
    let input = input.as_object();
    let input = input.ok_or_else(|| unfit("input must be an object"))?;
    note_unknown(
        plugin,
        "input",
        input,
        &["title", "body", "key", "open", "data"],
    );
    let title = input.get("title").and_then(Value::as_str).map(trim);
    let title = title.filter(|title| !title.is_empty());
    let title = title.ok_or_else(|| unfit("title is required"))?;
    let body = input.get("body").and_then(Value::as_str);
    let body = body.ok_or_else(|| unfit("body must be a string"))?;
    let key = match input.get("key") {
        None => None,
        Some(Value::String(key)) => Some(short("key", key, LONGEST_KEY)?),
        Some(_) => return Err(unfit("key must be a string")),
    };
    let open = input.get("open").map(|open| read_open(plugin, open));
    let open = open.transpose()?.flatten();
    let data = match input.get("data") {
        None => None,
        Some(Value::Object(data)) => {
            small("data", input.get("data"), LARGEST_DATA)?;
            Some(data.clone().into_iter().collect())
        }
        Some(_) => return Err(unfit("data must be a plain JSON object")),
    };
    let notice = PluginNotice {
        plugin: plugin.to_string(),
        id: Uuid::new_v4().to_string(),
        title: shorten(title.into(), LONGEST_TITLE),
        body: shorten(trim(body).into(), LONGEST_BODY),
        open,
        data,
    };
    Ok((notice, key))
}

/// `None` for something that this version does not know.
fn read_open(plugin: &PluginId, open: &Value) -> Result<Option<Open>, Unfit> {
    let fields = open.as_object();
    let kind = fields.and_then(|fields| fields.get("type")?.as_str());
    let (Some(fields), Some(kind)) = (fields, kind) else {
        return Err(Unfit("Invalid plugin notification open target".into()));
    };
    let id = |name: &str| {
        let field = format!("open.{name}");
        match fields.get(name) {
            Some(Value::String(id)) => short(&field, id, LONGEST_ID),
            _ => Err(Unfit::new(&format!("{field} must be a non-empty string"))),
        }
    };
    let known = |names| note_unknown(plugin, &format!("open ({kind})"), fields, names);
    let target = match kind {
        "agent" => {
            known(&["type", "agentId"]);
            json!({ "type": kind, "agentId": id("agentId")? })
        }
        "workspace" => {
            known(&["type", "workspaceId"]);
            json!({ "type": kind, "workspaceId": id("workspaceId")? })
        }
        "screen" => {
            known(&["type", "screenId", "params"]);
            let mut target = json!({ "type": kind, "screenId": id("screenId")? });
            if let Some(params) = fields.get("params") {
                let texts = params.as_object().is_some_and(|params| {
                    let mut params = params.iter();
                    params.all(|(name, value)| !trim(name).is_empty() && value.is_string())
                });
                if !texts {
                    return Err(Unfit::new("open.params must be an object of strings"));
                }
                target["params"] = params.clone();
            }
            target
        }
        _ => {
            tracing::warn!(pluginId = %plugin, kind, "Plugin notification open ignored unsupported target type");
            return Ok(None);
        }
    };
    small("open", Some(&target), LARGEST_OPEN)?;
    let target = serde_json::from_value(target);
    target.map(Some).map_err(|error| Unfit(error.to_string()))
}

fn short(field: &str, text: &str, longest: usize) -> Result<String, Unfit> {
    let text = trim(text);
    match text.encode_utf16().count() {
        length if (1..=longest).contains(&length) => Ok(text.into()),
        _ => Err(Unfit::new(&format!(
            "{field} must be 1 to {longest} characters"
        ))),
    }
}

fn small(field: &str, value: Option<&Value>, largest: usize) -> Result<(), Unfit> {
    let size = value.map_or(0, |value| value.to_string().len());
    match size <= largest {
        true => Ok(()),
        false => Err(Unfit::new(&format!(
            "{field} must not exceed {largest} UTF-8 bytes"
        ))),
    }
}

fn note_unknown(plugin: &PluginId, what: &str, fields: &Map<String, Value>, known: &[&str]) {
    let names = fields.keys().map(String::as_str);
    let unknown: Vec<_> = names.filter(|name| !known.contains(name)).collect();
    if !unknown.is_empty() {
        let unknown = unknown.join(", ");
        tracing::warn!(pluginId = %plugin, "Plugin notification {what} ignored unknown fields: {unknown}");
    }
}

fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

// After Paseo's own tests.
#[cfg(test)]
mod tests {
    use super::*;

    struct Test {
        notifier: Notifier,
        now: Instant,
        shown: Vec<PluginNotice>,
        /// The agent that the user looks at.
        watched: Option<&'static str>,
    }

    impl Test {
        fn new() -> Self {
            let now = Instant::now();
            Self {
                notifier: Notifier::new(now),
                now,
                shown: vec![],
                watched: None,
            }
        }

        /// What the plugin hears.
        fn send(&mut self, input: Value) -> Result<&'static str, String> {
            let (watched, shown) = (self.watched, &mut self.shown);
            let show = |notice: PluginNotice| {
                let sees = watched.is_some() && notice.agent() == watched;
                if !sees {
                    shown.push(notice);
                }
                !sees
            };
            let plugin = PluginId::new("p");
            let outcome = self.notifier.send(&plugin, &input, self.now, show);
            outcome.map_err(|error| error.to_string()).map(|outcome| {
                match (outcome, self.shown.last()) {
                    (Outcome::Sent { id }, Some(last)) if last.id == id => "sent",
                    (Outcome::Suppressed { .. }, _) => "suppressed",
                    (Outcome::Deduplicated, _) => "deduplicated",
                    (Outcome::RateLimited, _) => "rate_limited",
                    other => panic!("{other:?}"),
                }
            })
        }

        fn about(&mut self, agent: &str, key: &str) -> &'static str {
            let open = json!({ "type": "agent", "agentId": agent });
            let input = json!({ "title": "Done", "body": "ok", "key": key, "open": open });
            self.send(input).unwrap()
        }

        fn about_others(&mut self, count: usize) {
            for index in 0..count {
                assert_eq!(self.about(&format!("other-{index}"), "k"), "sent");
            }
        }

        fn wait(&mut self, millis: u64) {
            self.now += Duration::from_millis(millis);
        }
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let with = |field: &str, value: Value| {
            let mut input = json!({ "title": "valid", "body": "valid", "more": 1 });
            input[field] = value;
            input
        };
        let agent = |id: Value| with("open", json!({ "type": "agent", "agentId": id }));
        let screen = |params: Value| {
            let open = json!({ "type": "screen", "screenId": "m", "params": params, "more": 1 });
            with("open", open)
        };
        let mut test = Test::new();
        for (input, error) in [
            (json!(null), "input must be an object"),
            (with("title", json!("  ")), "title is required"),
            (with("title", json!(1)), "title is required"),
            (with("body", json!(null)), "body must be a string"),
            (with("key", json!(null)), "key must be a string"),
            (with("key", json!(" ")), "key must be 1 to 128 characters"),
            (
                with("key", json!("k".repeat(129))),
                "key must be 1 to 128 characters",
            ),
            (
                agent(json!(null)),
                "open.agentId must be a non-empty string",
            ),
            (
                agent(json!("  ")),
                "open.agentId must be 1 to 256 characters",
            ),
            (
                agent(json!("a".repeat(257))),
                "open.agentId must be 1 to 256 characters",
            ),
            (
                screen(json!({ "a": 1 })),
                "open.params must be an object of strings",
            ),
            (
                screen(json!({ " ": "a" })),
                "open.params must be an object of strings",
            ),
            (
                screen(json!({ "a": "z".repeat(1024) })),
                "open must not exceed 1024 UTF-8 bytes",
            ),
            (with("data", json!([])), "data must be a plain JSON object"),
            (
                with("data", json!({ "a": "\u{1f680}".repeat(260) })),
                "data must not exceed 1024 UTF-8 bytes",
            ),
        ] {
            assert_eq!(
                test.send(input),
                Err(format!("Plugin notification {error}"))
            );
        }
        for open in [json!(null), json!({}), json!({ "type": 1 })] {
            let error = Err("Invalid plugin notification open target".into());
            assert_eq!(test.send(with("open", open)), error);
        }
        assert_eq!(test.shown, []);
        // Nothing of that counted.
        assert!(test.notifier.scopes.is_empty());
        let largest = json!({ "a": "a".repeat(1024 - r#"{"a":""}"#.len()) });
        assert_eq!(test.send(with("data", largest)), Ok("sent"));
    }

    #[test]
    fn the_rest_is_tidied_up() {
        let mut test = Test::new();
        let sent = test.send(json!({
            "title": "  Build finished ", "body": " All passed\u{feff}", "urgency": "high",
            "open": { "type": "screen", "screenId": " report ", "params": { "b": "1", "a": " " } },
            "data": { "buildId": 1, "ok": true },
        }));
        assert_eq!(sent, Ok("sent"));
        let shown = &test.shown[0];
        assert_eq!(
            (&*shown.title, &*shown.body),
            ("Build finished", "All passed")
        );
        let open =
            json!({ "type": "screen", "screenId": "report", "params": { "b": "1", "a": " " } });
        assert_eq!(json!(shown.open), open);
        assert_eq!(json!(shown.data), json!({ "buildId": 1, "ok": true }));

        let long = json!({
            "title": "T".repeat(161), "body": "Error stack: ".repeat(120),
            "open": { "type": "terminal", "terminalId": "t" },
        });
        assert_eq!(test.send(long), Ok("sent"));
        let shown = &test.shown[1];
        assert_eq!(shown.title, format!("{}...", "T".repeat(157)));
        assert!(shown.body.len() <= 500 && shown.body.ends_with("..."));
        assert_eq!(shown.open, None);
    }

    #[test]
    fn a_key_counts_for_a_minute_and_for_one_agent() {
        let mut test = Test::new();
        assert_eq!(test.about("a", "k"), "sent");
        assert_eq!(test.about("b", "k"), "sent");
        test.wait(59_999);
        assert_eq!(test.about("a", "k"), "deduplicated");
        test.wait(1);
        assert_eq!(test.about("a", "k"), "sent");
        // All that is about no agent goes together.
        for (open, expected) in [
            (json!({ "type": "workspace", "workspaceId": "w" }), "sent"),
            (json!({ "type": "screen", "screenId": "s" }), "deduplicated"),
        ] {
            let input = json!({ "title": "t", "body": "", "key": " k ", "open": open });
            assert_eq!(test.send(input), Ok(expected));
        }
        let input = json!({ "title": "t", "body": "", "key": "k" });
        assert_eq!(test.send(input), Ok("deduplicated"));
    }

    #[test]
    fn a_key_stays_free_if_the_user_looks_at_the_agent() {
        let mut test = Test::new();
        test.watched = Some("a");
        assert_eq!(test.about("a", "k"), "suppressed");
        test.watched = None;
        assert_eq!(test.about("a", "k"), "sent");
        test.watched = Some("a");
        assert_eq!(test.about("a", "k"), "deduplicated");
        for index in 0..8 {
            assert_eq!(test.about("a", &index.to_string()), "suppressed");
        }
        assert_eq!(test.about("a", "last"), "rate_limited");
    }

    #[test]
    fn ten_go_at_once_and_then_one_every_six_seconds() {
        let mut test = Test::new();
        let send = |test: &mut Test, key: &str| {
            let input = json!({ "title": "t", "body": "", "key": key });
            test.send(input).unwrap()
        };
        for index in 0..10 {
            assert_eq!(send(&mut test, &index.to_string()), "sent");
        }
        assert_eq!(send(&mut test, "more"), "rate_limited");
        test.wait(5_999);
        assert_eq!(send(&mut test, "more"), "rate_limited");
        test.wait(1);
        assert_eq!(send(&mut test, "more"), "sent");
        assert_eq!(send(&mut test, "again"), "rate_limited");
    }

    #[test]
    fn a_noisy_agent_takes_nothing_from_others() {
        let mut test = Test::new();
        for index in 0..70 {
            let expected = if index < 10 { "sent" } else { "rate_limited" };
            assert_eq!(test.about("noisy", &index.to_string()), expected);
        }
        test.about_others(50);
        assert_eq!(test.about("one too many", "k"), "rate_limited");
        let input = json!({ "title": "t", "body": "" });
        assert_eq!(test.send(input), Ok("sent"));
        test.wait(1_000);
        assert_eq!(test.about("one too many", "k"), "sent");
        assert_eq!(test.about("another", "k"), "rate_limited");
    }

    #[test]
    fn what_the_limit_for_all_agents_stops_costs_an_agent_nothing() {
        let mut test = Test::new();
        assert_eq!(test.about("steady", "first"), "sent");
        test.about_others(59);
        for index in 0..10 {
            assert_eq!(test.about("steady", &index.to_string()), "rate_limited");
        }
        test.wait(9_000);
        for index in 0..9 {
            assert_eq!(test.about("steady", &index.to_string()), "sent");
        }
    }

    #[test]
    fn agents_are_forgotten_after_a_minute() {
        let mut test = Test::new();
        test.about("a", "k");
        test.wait(59_999);
        test.about("b", "k");
        assert_eq!(test.notifier.scopes.len(), 2);
        test.wait(1);
        test.about("c", "k");
        assert_eq!(test.notifier.scopes.len(), 2);
        let mut most = 0;
        for index in 0..3_000 {
            test.about(&index.to_string(), "k");
            most = most.max(test.notifier.scopes.len());
            test.wait(100);
        }
        assert!((61..=120).contains(&most), "{most}");
    }

    #[test]
    fn plugins_hear_the_outcome_in_paseos_words() {
        for (outcome, expected) in [
            (
                Outcome::Sent { id: "n".into() },
                json!({ "status": "sent", "notificationId": "n" }),
            ),
            (
                Outcome::Suppressed {
                    reason: Seen::Focused,
                },
                json!({ "status": "suppressed", "reason": "focused" }),
            ),
            (Outcome::Deduplicated, json!({ "status": "deduplicated" })),
            (Outcome::RateLimited, json!({ "status": "rate_limited" })),
        ] {
            assert_eq!(json!(outcome), expected);
        }
    }
}
