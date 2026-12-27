//! What the log says about a conversation with a provider. The words and the names are those of
//! Paseo, so that a search in one log also finds the line in the other.

use corso_system::log_values::Shared;
use serde_json::{Value, json};

use crate::providers::Event;

/// The part of Paseo that such lines come from.
pub const MODULE: &str = "agent";

pub struct Journal {
    /// The kind of provider, as the lines call it.
    kind: &'static str,
    about: Shared,
}

impl Journal {
    /// `provider` is the one that the user chose. Several can be of the same kind.
    pub fn new(kind: &'static str, provider: &str, agent: &str) -> Self {
        let about = Shared::default().with("provider", provider);
        Self {
            kind,
            about: about.with("agentId", agent),
        }
    }

    /// What each line has. Empty names say nothing.
    pub fn about(&self, session: Option<&str>, turn: Option<&str>) -> Shared {
        let about = self.about.clone().with("sessionId", session);
        about.with("turnId", turn)
    }

    /// Writes a line with every detail. `more` is only asked if somebody reads those.
    pub fn details(
        &self,
        step: &str,
        session: Option<&str>,
        turn: Option<&str>,
        more: impl FnOnce() -> Value,
    ) {
        if tracing::enabled!(tracing::Level::TRACE) {
            let shared = self.about(session, turn).and(more());
            tracing::trace!(module = MODULE, ?shared, "provider.{}.{step}", self.kind);
        }
    }

    /// The daemon hears of `event`. It has the form that it has in this daemon.
    pub fn tells(&self, session: Option<&str>, event: &Event) {
        self.details(
            "event_emit",
            session,
            Some(&event.turn),
            || json!({ "event": format!("{:?}", event.what) }),
        );
    }
}
