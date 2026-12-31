//! What an agent reads of a page, and the elements that it can name afterwards.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::AgentWindow;
use super::text::{first, length};

/// Where a page keeps its elements for a window. In Paseo, each window has a page of its own.
fn elements_of(AgentWindow(window): AgentWindow) -> String {
    format!("__PASEO_BROWSER_AUTOMATION_{window}__")
}

/// Describes the page and remembers its elements there, until it goes.
pub fn snapshot(window: AgentWindow) -> String {
    let lines = include_str!("scripts/lines.js");
    let snapshot = include_str!("scripts/snapshot.js");
    let snapshot = snapshot.replace("__PASEO_BROWSER_AUTOMATION__", &elements_of(window));
    format!("({lines})(() => {snapshot})")
}

const MARKER: &str = "__PASEO_ARIA_SNAPSHOT__";

const MOST_TEXT: usize = 80_000;
const CUT: &str = "- text: \"Snapshot truncated.\"";

/// How long an element may take until it can be used.
const PATIENCE: u32 = 5_000;

/// What an element has to be still, so that an agent does not press something else in its place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marks {
    role: String,
    name: String,
    tag_name: String,
    r#type: String,
    aria_label: String,
}

/// An element that an agent has seen. Only what it has read of the page gives one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenElement {
    window: AgentWindow,
    name: String,
    marks: Marks,
}

/// All that an agent has seen of a page the last time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeenElements(BTreeMap<String, Marks>);

impl SeenElements {
    /// `window` is the one that they were seen through.
    pub fn get(&self, name: &str, window: AgentWindow) -> Option<SeenElement> {
        let marks = self.0.get(name)?.clone();
        let name = name.into();
        Some(SeenElement {
            window,
            name,
            marks,
        })
    }
}

/// What a script made of an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Used<T> {
    Done(T),
    /// The page has changed since.
    Gone,
    TooLate,
}

/// A place on a page, from the corner of its view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
}

impl Spot {
    pub fn read(value: &Value) -> Option<Self> {
        let side = |name: &str| value.get(name).and_then(Value::as_f64);
        Some(Self {
            x: side("x")?,
            y: side("y")?,
        })
    }
}

/// Whether the keyboard is with an element now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focused {
    Yes,
    No,
}

impl SeenElement {
    /// JavaScript that finds it, with why not.
    fn finds(&self) -> String {
        let (name, marks) = (json!(self.name), json!(self.marks));
        let all = elements_of(self.window);
        format!("window.{all}?.resolve({name}, {marks}) ?? {{ ok: false, reason: 'stale_ref' }}")
    }

    /// JavaScript that gives it, or `null`.
    pub fn expression(&self) -> String {
        let finds = self.finds();
        format!(
            "(() => {{ const resolved = {finds}; return resolved.ok ? resolved.element : null; }})()"
        )
    }

    pub fn fill(&self, text: &str) -> String {
        let (script, finds) = (include_str!("scripts/fill.js"), self.finds());
        format!("({script})(() => ({finds}), {})", json!(text))
    }

    pub fn select(&self, value: &str) -> String {
        let (script, finds) = (include_str!("scripts/select.js"), self.finds());
        format!("({script})(() => ({finds}), {})", json!(value))
    }

    /// What came of [`Self::fill`] or [`Self::select`].
    pub fn changed(told: &Value) -> Used<()> {
        let reason = told.get("reason").and_then(Value::as_str);
        let is_gone = matches!(reason, Some("stale_ref" | "missing_ref"));
        match is_gone || *told == Value::Bool(false) {
            true => Used::Gone,
            false => Used::Done(()),
        }
    }

    /// Waits until it can be pressed, or written in.
    pub fn wait(&self, writes: bool) -> String {
        let (script, element) = (include_str!("scripts/ready.js"), self.expression());
        format!("({script})(() => {element}, {writes}, {PATIENCE})")
    }

    /// Where it is, after [`Self::wait`].
    pub fn found(told: &Value) -> Used<Spot> {
        let spot = told.pointer("/target/point").and_then(Spot::read);
        match (told.get("ok"), spot) {
            (Some(Value::Bool(true)), Some(spot)) => Used::Done(spot),
            (Some(Value::Bool(false)), _) if told["reason"] == "stale_ref" => Used::Gone,
            _ => Used::TooLate,
        }
    }

    pub fn focus(&self) -> String {
        let (script, element) = (include_str!("scripts/focus.js"), self.expression());
        format!("({script})(() => {element})")
    }

    pub fn focused(told: &Value) -> Used<Focused> {
        match told.get("focused").and_then(Value::as_bool) {
            Some(true) => Used::Done(Focused::Yes),
            Some(false) => Used::Done(Focused::No),
            None if told.is_object() && told["staleRef"] != true => Used::Done(Focused::No),
            None => Used::Gone,
        }
    }
}

/// The text of a page for an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub text: String,
    /// There is more on the page than this.
    pub is_cut: bool,
    pub nodes: i64,
    pub elements: i64,
    pub length: i64,
    pub iframes: Option<i64>,
    pub depth: Option<i64>,
}

#[derive(Deserialize)]
struct Line {
    kind: Kind,
    depth: u16,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    r#ref: Option<String>,
    #[serde(default)]
    attributes: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Role,
    Text,
}

#[derive(Deserialize)]
struct Element {
    r#ref: String,
    fingerprint: Marks,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stats {
    node_count: i64,
    iframe_count: Option<i64>,
    max_depth: Option<i64>,
}

#[derive(Deserialize)]
struct Told {
    marker: String,
    lines: Vec<Line>,
    refs: Vec<Element>,
    truncated: bool,
    stats: Stats,
}

impl Told {
    /// `None` if a page has put something else in the place of what the script gives.
    fn read(told: &Value) -> Option<Self> {
        let told: Self = match told {
            Value::String(text) => serde_json::from_str(text).ok()?,
            other => serde_json::from_value(other.clone()).ok()?,
        };
        (told.marker == MARKER).then_some(told)
    }
}

impl Line {
    fn says(&self) -> String {
        if self.kind == Kind::Text {
            return format!("text: {}", json!(self.text.as_deref().unwrap_or_default()));
        }
        let mut line = self.role.clone().unwrap_or_else(|| "generic".into());
        if let Some(name) = self.name.as_ref().filter(|name| !name.is_empty()) {
            line += &format!(" {}", json!(name));
        }
        let own = self.r#ref.as_ref().filter(|own| !own.is_empty());
        let own = own.map(|own| format!("ref={own}"));
        let all: Vec<_> = self.attributes.iter().cloned().chain(own).collect();
        match all.is_empty() {
            true => line,
            false => format!("{line} [{}]", all.join(" ")),
        }
    }
}

/// Writes no more than is sure to be too long, whatever a page has made of it.
fn written(lines: &[Line]) -> String {
    let mut text = String::new();
    for line in lines {
        if text.len() > 4 * MOST_TEXT {
            break;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&"  ".repeat(line.depth.into()));
        text.push_str("- ");
        text.push_str(&line.says());
    }
    text
}

fn capped(text: String, is_cut: bool) -> (String, bool) {
    let long = length(&text);
    if long <= MOST_TEXT && !is_cut {
        return (text, false);
    }
    let room = MOST_TEXT - CUT.len() - 1;
    if long <= room {
        return (format!("{text}\n{CUT}"), true);
    }
    // Ends with a whole line.
    let kept = first(&text, room);
    let kept = kept.rfind('\n').map_or(kept, |end| &kept[..end]);
    (format!("{kept}\n{CUT}"), true)
}

impl Snapshot {
    /// What the script of [`snapshot`] told.
    pub fn read(told: &Value) -> (Self, SeenElements) {
        let Some(told) = Told::read(told) else {
            let text = "- document".to_owned();
            let nothing = Self {
                length: length(&text) as i64,
                text,
                is_cut: false,
                nodes: 0,
                elements: 0,
                iframes: Some(0),
                depth: Some(0),
            };
            return (nothing, SeenElements::default());
        };
        let (text, is_cut) = capped(written(&told.lines), told.truncated);
        let snapshot = Self {
            length: length(&text) as i64,
            text,
            is_cut,
            nodes: told.stats.node_count,
            elements: told.refs.len() as i64,
            iframes: told.stats.iframe_count,
            depth: told.stats.max_depth,
        };
        let seen = told.refs.into_iter();
        let seen = seen.map(|element| (element.r#ref, element.fingerprint));
        (snapshot, SeenElements(seen.collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(lines: Vec<Value>, truncated: bool) -> Value {
        let marks = json!({
            "role": "button", "name": "Save changes", "tagName": "button", "type": "", "ariaLabel": "",
        });
        let root = json!({ "kind": "role", "depth": 0, "role": "document", "name": "Fixture", "attributes": [] });
        let lines: Vec<_> = [root].into_iter().chain(lines).collect();
        let told = json!({
            "marker": MARKER, "lines": lines, "refs": [{ "ref": "@e1", "fingerprint": marks }],
            "truncated": truncated,
            "stats": { "nodeCount": 4, "refCount": 1, "textLength": 0, "iframeCount": 0, "maxDepth": 1 },
        });
        Value::String(told.to_string())
    }

    fn button(name: &str) -> Value {
        json!({ "kind": "role", "depth": 1, "role": "button", "name": name, "ref": "@e1", "attributes": [] })
    }

    fn text(text: &str) -> Value {
        json!({ "kind": "text", "depth": 1, "text": text })
    }

    #[test]
    fn a_page_is_told_line_by_line() {
        let heading = json!({
            "kind": "role", "depth": 1, "role": "heading", "name": "Settings", "attributes": ["level=1"],
        });
        let lines = vec![heading, text("Connected as Maya"), button("Save changes")];
        let (snapshot, seen) = Snapshot::read(&told(lines, false));
        let wanted = [
            "- document \"Fixture\"",
            "  - heading \"Settings\" [level=1]",
            "  - text: \"Connected as Maya\"",
            "  - button \"Save changes\" [ref=@e1]",
        ];
        assert_eq!(snapshot.text, wanted.join("\n"));
        assert_eq!((snapshot.length, snapshot.is_cut), (119, false));
        let element = seen.get("@e1", AgentWindow(1)).expect("the button");
        assert!(element.expression().contains(r#""name":"Save changes""#));
        assert_eq!(seen.get("@e2", AgentWindow(1)), None);
    }

    #[test]
    fn a_long_page_is_cut() {
        let lines = vec![button("A"), text(&"A".repeat(81_000))];
        let (snapshot, _) = Snapshot::read(&told(lines, false));
        assert!(snapshot.is_cut && snapshot.length <= 80_000);
        let kept = "- document \"Fixture\"\n  - button \"A\" [ref=@e1]";
        assert_eq!(snapshot.text, format!("{kept}\n{CUT}"));
        // The page has more than the script has read.
        let (snapshot, _) = Snapshot::read(&told(vec![button("A")], true));
        assert_eq!(snapshot.text, format!("{kept}\n{CUT}"));
        assert!(snapshot.is_cut);
    }

    #[test]
    fn a_page_can_not_make_the_app_write_without_end() {
        let deep = json!({ "kind": "text", "depth": 65_535, "text": "A" });
        let (snapshot, _) = Snapshot::read(&told(vec![deep; 10_000], false));
        assert!(snapshot.is_cut && snapshot.length <= 80_000);
    }

    #[test]
    fn a_page_can_not_make_up_a_snapshot() {
        for told in [
            json!(null),
            json!("{"),
            json!({ "marker": "other" }),
            json!({ "marker": MARKER }),
        ] {
            let (snapshot, seen) = Snapshot::read(&told);
            assert_eq!(snapshot.text, "- document");
            assert_eq!(seen, SeenElements::default());
        }
    }

    #[test]
    fn what_a_page_says_of_an_element_is_read_with_care() {
        let spot = json!({ "ok": true, "target": { "point": { "x": 1.5, "y": 2 }, "rect": {} } });
        assert_eq!(
            SeenElement::found(&spot),
            Used::Done(Spot { x: 1.5, y: 2. })
        );
        let gone = json!({ "ok": false, "reason": "stale_ref" });
        assert_eq!(SeenElement::found(&gone), Used::Gone);
        for late in [
            json!({ "ok": false, "reason": "timeout" }),
            json!({ "ok": true }),
            json!(null),
        ] {
            assert_eq!(SeenElement::found(&late), Used::TooLate);
        }
        assert_eq!(SeenElement::changed(&gone), Used::Gone);
        assert_eq!(SeenElement::changed(&json!(false)), Used::Gone);
        assert_eq!(SeenElement::changed(&json!({ "ok": true })), Used::Done(()));
        let focused = |told| SeenElement::focused(&told);
        assert_eq!(
            focused(json!({ "focused": true })),
            Used::Done(Focused::Yes)
        );
        assert_eq!(
            focused(json!({ "focused": false })),
            Used::Done(Focused::No)
        );
        assert_eq!(focused(json!({ "staleRef": true })), Used::Gone);
        assert_eq!(focused(json!(null)), Used::Gone);
    }
}
