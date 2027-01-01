//! What a page wrote to its console and loaded, for an agent.

use std::collections::VecDeque;

use corso_browser_link::{ConsoleLine, Level};
use serde_json::Value;

/// Gives what the page has loaded.
pub const NETWORK: &str = include_str!("scripts/network.js");

/// Agents hear a number for it, in the order that Electron counts.
pub const fn number(level: Level) -> &'static str {
    match level {
        Level::Verbose => "0",
        Level::Info => "1",
        Level::Warning => "2",
        Level::Error => "3",
    }
}

/// A line in the console of a page, and when it came, in milliseconds since 1970.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Logged {
    pub line: ConsoleLine,
    pub at: i64,
}

/// The last lines of a page since an agent first used it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Console(VecDeque<Logged>);

impl Console {
    const MOST: usize = 200;

    pub fn add(&mut self, line: Logged) {
        if self.0.len() == Self::MOST {
            self.0.pop_front();
        }
        self.0.push_back(line);
    }

    pub fn last(&self, most: usize) -> Vec<Logged> {
        let skipped = self.0.len().saturating_sub(most);
        self.0.iter().skip(skipped).cloned().collect()
    }
}

/// Something that a page has loaded. The times are in milliseconds since the page began.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub url: String,
    pub method: Option<String>,
    pub status: Option<i64>,
    pub kind: Option<String>,
    pub began: f64,
    pub took: f64,
    pub bytes: Option<f64>,
}

impl Loaded {
    fn read(told: &Value) -> Option<Self> {
        let text = |name: &str| {
            let text = told.get(name).and_then(Value::as_str);
            text.filter(|text| !text.is_empty()).map(str::to_owned)
        };
        let number = |name: &str| told.get(name).and_then(Value::as_f64);
        Some(Self {
            url: text("url")?,
            method: text("method"),
            status: number("status").map(|status| status as i64),
            kind: text("type"),
            began: number("startTime")?,
            took: number("duration")?,
            bytes: number("transferSize"),
        })
    }

    /// The last ones of what [`NETWORK`] told.
    pub fn last(told: &Value, most: usize) -> Vec<Self> {
        let read = told
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok());
        let Some(Value::Array(all)) = read else {
            return Vec::new();
        };
        let mut all: Vec<_> = all.iter().filter_map(Self::read).collect();
        all.split_off(all.len().saturating_sub(most))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_the_last_lines_stay() {
        let mut console = Console::default();
        for at in 0..250 {
            let line = ConsoleLine {
                level: Level::Info,
                text: "Hello".into(),
                source: String::new(),
                number: 1,
            };
            console.add(Logged { line, at });
        }
        let at = |most| {
            let last = console.last(most);
            (last.len(), last[0].at)
        };
        assert_eq!((at(2), at(1000)), ((2, 248), (200, 50)));
    }

    #[test]
    fn what_a_page_has_loaded_is_read_with_care() {
        let good = json!({ "url": "https://example.com/", "type": "navigation", "method": "GET", "status": 200,
            "startTime": 0, "duration": 1.5, "transferSize": 300 });
        let bare = json!({ "url": "https://example.com/a.js", "startTime": 2, "duration": 3 });
        let told = json!([good, { "url": "https://example.com/" }, 1, bare]).to_string();
        let all = Loaded::last(&told.clone().into(), 50);
        assert_eq!(
            (all.len(), all[0].status, all[1].status),
            (2, Some(200), None)
        );
        assert_eq!(Loaded::last(&told.into(), 1), all[1..]);
        assert_eq!(Loaded::last(&json!("{"), 50), []);
    }
}
