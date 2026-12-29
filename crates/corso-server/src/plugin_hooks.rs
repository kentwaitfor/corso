//! Tells plugins what agents and workspaces do, and asks them before a workspace is archived.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use corso_core::agents::news::End;
use corso_core::agents::{Agent, Outcome, Visibility};
use corso_core::workspaces::Workspace;
use corso_events::{ConversationEvent, Event, Snapshot, Stream};
use corso_protocol::WorkspaceArchiveWarning;
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::Daemon;

/// Plugins hear of everything that happens from now on, in that order.
pub async fn follow(daemon: &Arc<Daemon>) {
    let known: Arc<Known> = Arc::default();
    let (own, seen) = (Arc::downgrade(daemon), Arc::clone(&known));
    let runtime = Handle::current();
    daemon.updates.listen(move |update| {
        let Some(daemon) = own.upgrade() else {
            return false;
        };
        // News also comes from threads that are not the runtime's.
        let _in_runtime = runtime.enter();
        seen.hear(update, |hook, event| {
            if daemon.plugins.has_hook(hook) {
                daemon.plugins.tell_hook(hook, &event());
            }
        });
        true
    });
    for agent in daemon.agents.also_internal().await {
        let mut known = known.lock();
        known.entry(agent.id.clone()).or_insert(agent);
    }
}

/// The agents as they were last. News about them has only their ids.
#[derive(Default)]
struct Known(Mutex<HashMap<String, Snapshot>>);

impl Known {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Snapshot>> {
        // Every change is a single step, so the map is whole after a panic.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `tell` gets the name of a hook and what makes the event for it.
    fn hear(&self, update: &Event, tell: impl Fn(&'static str, &dyn Fn() -> Value)) {
        let about = |agent: &Agent, hook, event: &dyn Fn(Value) -> Value| {
            if agent.visibility != Visibility::Internal {
                tell(hook, &|| event(describe_agent(agent)));
            }
        };
        match update {
            Event::Agent(agent) | Event::AsSaved(agent) => {
                self.lock().insert(agent.id.clone(), agent.clone());
            }
            Event::AgentMade(agent) => {
                self.lock().insert(agent.id.clone(), agent.clone());
                about(
                    agent,
                    "agent.create.after",
                    &|agent| json!({ "agent": agent }),
                );
            }
            Event::AgentClosed(agent) => {
                about(
                    agent,
                    "agent.close.after",
                    &|agent| json!({ "agent": agent }),
                );
            }
            Event::Left(departure) => {
                let agent = match departure.end {
                    End::Archived => self.lock().get(&departure.agent).cloned(),
                    End::Deleted => {
                        self.lock().remove(&departure.agent);
                        None
                    }
                };
                if let Some(now) = agent {
                    about(
                        &now,
                        "agent.archive.after",
                        &|agent| json!({ "agent": agent, "archivedAt": now.archived_at }),
                    );
                }
            }
            Event::Stream(stream) => {
                let agent = self.lock().get(&stream.agent).cloned();
                if let (Some(agent), Some(hook)) = (agent, hook_for(stream)) {
                    about(&agent, hook, &|agent| describe_stream(stream, agent));
                }
            }
            Event::WorkspaceMade(workspace) => tell(
                "workspace.create.after",
                &|| json!({ "workspace": describe_workspace(workspace) }),
            ),
            Event::WorkspaceLeft(workspace) => tell(
                "workspace.archive.after",
                &|| json!({ "workspace": describe_workspace(workspace) }),
            ),
            _ => {}
        }
    }
}

fn hook_for(stream: &Stream) -> Option<&'static str> {
    match stream.news {
        ConversationEvent::Started => Some("agent.turn.before"),
        ConversationEvent::Ended { .. } => Some("agent.turn.after"),
        ConversationEvent::Asked(_) => Some("agent.permission.before"),
        ConversationEvent::Answered { .. } => Some("agent.permission.after"),
        ConversationEvent::Saved(_) | ConversationEvent::Row { .. } => None,
    }
}

fn describe_stream(stream: &Stream, agent: Value) -> Value {
    let turn = &stream.turn;
    match &stream.news {
        ConversationEvent::Ended { outcome, .. } => json!({
            "agent": agent,
            "turnId": turn,
            "outcome": describe_outcome(outcome),
            // Plugins get what was said over their own connection.
            "timeline": [],
        }),
        ConversationEvent::Asked(request) => json!({ "agent": agent, "request": request }),
        ConversationEvent::Answered { request, answer } => {
            json!({ "agent": agent, "requestId": request, "resolution": answer })
        }
        _ => json!({ "agent": agent, "turnId": turn }),
    }
}

fn describe_outcome(outcome: &Outcome) -> Value {
    match outcome {
        Outcome::Completed { .. } => json!({ "kind": "completed" }),
        Outcome::Failed { error, code, .. } => {
            let mut why = json!({ "message": error });
            if let Some(code) = code {
                why["code"] = json!(code);
            }
            json!({ "kind": "failed", "error": why })
        }
        Outcome::Canceled { reason } => json!({ "kind": "canceled", "reason": reason }),
    }
}

pub fn describe_agent(agent: &Agent) -> Value {
    json!({
        "id": agent.id,
        "workspaceId": agent.workspace_id,
        "parentAgentId": agent.parent(),
        "provider": agent.provider,
        "cwd": agent.cwd,
        "title": agent.title,
        "background": agent.visibility == Visibility::Background,
        "metadata": agent.metadata,
    })
}

fn describe_workspace(workspace: &Workspace) -> Value {
    json!({
        "id": workspace.workspace_id,
        "projectId": workspace.project_id,
        "cwd": workspace.cwd,
        "name": workspace.title,
        "archivedAt": workspace.archived_at,
        "untrusted": workspace.untrusted_source().is_some(),
        "metadata": workspace.metadata,
    })
}

/// What plugins warn of before these workspaces are archived.
pub async fn archive_warnings(daemon: &Daemon, ids: &[String]) -> Vec<WorkspaceArchiveWarning> {
    if let Err(message) = daemon.plugins.needed_run().await {
        return vec![WorkspaceArchiveWarning {
            message,
            code: Some("check_failed".into()),
            params: None,
            plugin: None,
        }];
    }
    let checks = ids.iter().map(|id| async move {
        match daemon.workspaces.find(id).await {
            Some(entry) => {
                let workspace = describe_workspace(&entry.workspace);
                daemon.plugins.archive_warnings(workspace).await
            }
            None => vec![],
        }
    });
    join_all(checks).await.concat()
}
