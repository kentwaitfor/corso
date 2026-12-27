//! What the log says about the work of an agent. The words and the names are those of Paseo's
//! manager of agents, so that a search in one log also finds the line in the other.

use corso_core::agents::{Agent, Block, Outcome, Prompt};
use corso_system::log_values::{Json, Shared};
use serde_json::Value;

use crate::providers::Event;

const MODULE: &str = "agent";

/// What each line about an agent has. `turn` is the one that it is about.
fn about(agent: &Agent, turn: Option<&str>) -> Shared {
    Shared::default()
        .with("component", "agent-manager")
        .with("agentId", &*agent.id)
        .with("provider", &*agent.provider)
        .with("sessionId", &*agent.session.id)
        .with("turnId", turn)
}

/// The turn that runs, or `null`.
fn running(agent: &Agent) -> Json<Option<&str>> {
    Json(agent.turn().map(|turn| &*turn.id))
}

macro_rules! say {
    ($agent:expr, $turn:expr, $($line:tt)+) => {
        tracing::trace!(module = MODULE, shared = ?about($agent, $turn), $($line)+)
    };
}

pub fn wants_turn(agent: &Agent, prompt: &Prompt) {
    let kind = match &prompt.blocks[..] {
        [Block::Typed(_)] => "string",
        _ => "structured",
    };
    let turn = agent.turn().map(|turn| &*turn.id);
    say!(agent, turn,
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        hasTrackedRun = turn.is_some(),
        promptType = kind,
        "agent.manager.stream.request"
    );
}

pub fn turn_runs(agent: &Agent, turn: &str) {
    say!(agent, Some(turn),
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        "agent.manager.stream.start"
    );
}

/// The provider says something. `event` has the form that it has in this daemon.
pub fn hears(agent: &Agent, event: &Event) {
    let turn = Some(&*event.turn);
    say!(agent, turn,
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        isForegroundEvent = agent.turn().is_some_and(|it| it.id == event.turn),
        event = ?event.what,
        "agent.manager.handle_stream_event.start"
    );
}

pub fn turn_started(agent: &Agent, turn: &str) {
    say!(agent, Some(turn),
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        "agent.manager.turn.started"
    );
}

/// The provider says how a turn ended. `agent` is as it was before that.
pub fn turn_ended(agent: &Agent, turn: &str, outcome: &Outcome) {
    let what = match outcome {
        Outcome::Completed { .. } => "agent.manager.turn.completed",
        Outcome::Canceled { .. } => "agent.manager.turn.canceled",
        // The conversation and the finalized turn say what went wrong.
        Outcome::Failed { .. } => return,
    };
    say!(agent, Some(turn),
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        "{what}"
    );
}

/// The agent is as it is without the turn.
pub fn turn_is_over(agent: &Agent, turn: &str, outcome: &Outcome) {
    let failure = match outcome {
        Outcome::Failed { error, .. } => Some(&**error),
        _ => None,
    };
    say!(agent, Some(turn),
        lifecycle = ?Json(agent.status()),
        terminalError = failure,
        "agent.manager.finalize"
    );
}

pub fn closes(agent: &Agent) {
    let turn = agent.turn().map(|turn| &*turn.id);
    say!(agent, turn,
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        pendingPermissions = agent.requests().len(),
        "agent.manager.close.start"
    );
}

pub fn is_closed(agent: &Agent) {
    say!(agent, None, "agent.manager.close.complete");
}

/// Everybody who follows the agent hears how it is now.
pub fn shows(agent: &Agent) {
    let turn = agent.turn().map(|turn| &*turn.id);
    say!(agent, turn,
        lifecycle = ?Json(agent.status()),
        activeForegroundTurnId = ?running(agent),
        pendingPermissions = agent.requests().len(),
        persist = true,
        "agent.manager.emit_state"
    );
}

/// The same for what happens in its conversation. `event` is in the form of the protocol.
pub fn tells(agent: &str, provider: &str, turn: Option<&str>, place: &Value, event: &Value) {
    tracing::trace!(
        module = MODULE,
        component = "agent-manager",
        agentId = agent,
        provider,
        turnId = turn,
        metadata = ?Json(place),
        event = ?Json(event),
        "agent.manager.dispatch_stream"
    );
}
