//! What agents may do with the tabs of their workspace, and what they hear of it. The words are those of Paseo, because
//! agents act on them.

use corso_browser_link::{Message, Skipped};
use url::Url;

use crate::browser::{Browser, BrowserId};

pub mod elements;
pub mod evaluating;
pub mod input;
pub mod logs;
mod text;

/// Why something was not done, for the agent that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub says: String,
    /// Whether the same may work a little later.
    pub again: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// It is none of this workspace, or it has no page.
    NoTab,
    /// It went while the agent used it.
    TabClosed,
    /// The page has no element any more that the agent names.
    StaleRef,
    TooLate,
    /// The page has nothing to see yet.
    NothingDrawn,
    Denied,
    Unsupported,
    Other,
}

impl Failure {
    fn new(kind: FailureKind, says: impl Into<String>) -> Self {
        Self {
            kind,
            says: says.into(),
            again: false,
        }
    }

    pub fn denied(says: &str) -> Self {
        Self::new(FailureKind::Denied, says)
    }

    pub fn unsupported(says: impl Into<String>) -> Self {
        Self::new(FailureKind::Unsupported, says)
    }

    pub fn too_late(says: &str) -> Self {
        Self::new(FailureKind::TooLate, says)
    }

    pub fn no_tab(id: &BrowserId) -> Self {
        Self::new(
            FailureKind::NoTab,
            format!("No browser tab found for ID: {id}"),
        )
    }

    pub fn tab_closed(id: &BrowserId) -> Self {
        Self::new(
            FailureKind::TabClosed,
            format!("Browser tab {id} has been closed"),
        )
    }

    /// The page of a new tab did not come in time.
    pub fn no_page(id: &BrowserId) -> Self {
        let says = format!(
            "Timed out waiting for browser tab {id} to register with the browser automation host. Try browser_new_tab again."
        );
        Self {
            again: true,
            ..Self::new(FailureKind::TooLate, says)
        }
    }

    pub fn stale(element: &str) -> Self {
        Self::new(
            FailureKind::StaleRef,
            format!(
                "Browser element reference {element} is stale. Take a new snapshot and try again."
            ),
        )
    }

    /// The element was hidden, covered or moving for too long.
    pub fn not_ready(element: &str) -> Self {
        Self::late(format!(
            "Timed out waiting for browser element {element} to become actionable."
        ))
    }

    pub fn not_focused(element: &str) -> Self {
        Self::late(format!(
            "Browser element {element} did not accept focus for typing. Click it first and try again."
        ))
    }

    /// A click could end what the person writes.
    pub fn person_writes() -> Self {
        let says = "The user is typing with an input method, so pointer input was not sent. Retry in a moment.";
        Self {
            again: true,
            ..Self::denied(says)
        }
    }

    /// Something took too long, and may work another time.
    pub fn late(says: impl Into<String>) -> Self {
        Self {
            again: true,
            ..Self::new(FailureKind::TooLate, says)
        }
    }

    pub fn nothing_drawn() -> Self {
        let says = "The tab has not painted yet. Retry the screenshot.";
        Self {
            again: true,
            ..Self::new(FailureKind::NothingDrawn, says)
        }
    }

    /// Something that nobody expected.
    pub fn other(says: impl Into<String>) -> Self {
        let says = Some(says.into()).filter(|says| !says.is_empty());
        let says = says.unwrap_or_else(|| "Browser automation failed.".into());
        Self::new(FailureKind::Other, says)
    }

    /// What a function of an agent threw, as it is.
    pub fn threw(says: String) -> Self {
        Self::new(FailureKind::Other, says)
    }

    /// Chromium refused something. Paseo passes on what its two processes say to each other.
    pub fn remote(says: &str) -> Self {
        Self::other(format!(
            "Error invoking remote method 'paseo:browser:execute-automation-command': {says}"
        ))
    }

    /// A page did not load.
    pub fn not_loaded(reason: &str, number: i32, address: &str) -> Self {
        let reason = reason.strip_prefix("net::").unwrap_or(reason);
        let address: String = address.chars().take(2048).collect();
        Self::remote(&format!("Error: {reason} ({number}) loading '{address}'"))
    }
}

/// Where an agent may send a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAddress(String);

impl AgentAddress {
    /// Only the web. Unlike what a person types, it has to be whole.
    pub fn new(url: &str) -> Result<Self, Failure> {
        let parsed = Url::parse(url).ok();
        parsed
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .map(|_| Self(url.into()))
            .ok_or_else(|| Failure::denied("Browser navigation only supports http and https URLs."))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A window of the app, as agents use it. What one has learned of a page through it counts in no other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AgentWindow(pub u64);

/// A tab for the agents that use a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentTab {
    pub id: BrowserId,
    pub window: AgentWindow,
}

/// A tab in the list for an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenTab {
    pub id: BrowserId,
    pub url: String,
    pub title: String,
    pub is_loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

impl From<&Browser> for SeenTab {
    fn from(browser: &Browser) -> Self {
        Self {
            id: browser.id().clone(),
            url: browser.address.as_str().into(),
            title: browser.title.clone(),
            is_loading: browser.is_loading,
            can_go_back: browser.can_go_back,
            can_go_forward: browser.can_go_forward,
        }
    }
}

/// What a page said in a window over it while an agent was busy with it. Nobody saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub kind: DialogKind,
    pub text: String,
    /// The text that a page offered with its question for one.
    pub given: Option<String>,
    /// In milliseconds since 1970.
    pub at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    Leaving,
}

impl DialogKind {
    /// Whether the page hears yes. Only what asks for nothing gets one.
    pub const fn is_accepted(self) -> bool {
        matches!(self, Self::Alert)
    }
}

impl Dialog {
    pub fn said(message: &Message, at: i64) -> Self {
        let kind = match message.asks {
            true => DialogKind::Confirm,
            false => DialogKind::Alert,
        };
        // Chromium tells an empty text for these two.
        Self {
            kind,
            text: message.text.clone(),
            given: Some(String::new()),
            at,
        }
    }

    pub fn skipped(skipped: &Skipped, at: i64) -> Self {
        let (kind, text, given) = match skipped {
            Skipped::Prompt { text, given } => (DialogKind::Prompt, text, given.clone()),
            // Chromium does not say what it would have asked the person.
            Skipped::Leaving => (DialogKind::Leaving, &String::new(), String::new()),
        };
        Self {
            kind,
            text: text.clone(),
            given: Some(given),
            at,
        }
    }
}

/// What an agent hears of the dialogs during one command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dialogs(Vec<Dialog>);

impl Dialogs {
    const MOST: usize = 20;

    pub fn add(&mut self, dialog: Dialog) {
        if self.0.len() < Self::MOST {
            self.0.push(dialog);
        }
    }

    pub fn into_all(self) -> Vec<Dialog> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_sends_a_page_only_to_the_web() {
        for good in ["http://localhost:3000/a", "https://example.com"] {
            assert_eq!(AgentAddress::new(good).unwrap().as_str(), good);
        }
        let bad = [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,a",
            "devtools://devtools",
            "about:blank",
            "example.com",
            "",
        ];
        for bad in bad {
            let failure = AgentAddress::new(bad).unwrap_err();
            assert_eq!(failure.kind, FailureKind::Denied, "{bad}");
        }
    }

    #[test]
    fn no_more_than_twenty_dialogs_are_told() {
        let mut dialogs = Dialogs::default();
        let hello = Message {
            text: "Hello".into(),
            asks: false,
        };
        (0..30).for_each(|at| dialogs.add(Dialog::said(&hello, at)));
        let all = dialogs.into_all();
        assert_eq!((all.len(), all[19].at), (20, 19));
    }

    #[test]
    fn only_what_asks_for_nothing_gets_a_yes() {
        use DialogKind::{Alert, Confirm, Leaving, Prompt};
        assert!(Alert.is_accepted());
        assert!(
            [Confirm, Prompt, Leaving]
                .iter()
                .all(|kind| !kind.is_accepted())
        );
    }
}
