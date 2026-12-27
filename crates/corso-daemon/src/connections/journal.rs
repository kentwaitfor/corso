//! What the log says about the requests of a client. The words and the names are those of Paseo's
//! sessions, so that a search in one log also finds the line in the other.

use std::collections::BTreeMap;
use std::time::Instant;

use corso_core::agents::Agent;
use corso_protocol::{
    CreateAgentRequestMessageConfig, FetchWorkspacesRequestMessage, FetchWorkspacesResponseMessage,
    OpenProjectResponseMessage, ProjectAddResponse, ProjectConfigRpcError as Wrong,
    SessionInboundMessage as Request,
};
use corso_system::log_values::Json;
use serde::Serialize;
use serde_json::json;
use tracing::field::debug;

use super::describe_agent;
use super::sessions::{SESSION, Session, Sessions};
use crate::agents::{AgentError, journal as agent_log};
use crate::updates::{Update, Updates};

/// How much of a message to an agent the log shows, in letters as JavaScript counts them.
const START_OF_TEXT: usize = 80;

/// One line about a client, with what all of its lines have.
macro_rules! say {
    ($level:ident, $session:expr, $($line:tt)+) => {
        tracing::$level!(module = SESSION, shared = ?$session.mark, $($line)+)
    };
}

/// A request came, whether or not the client may make it.
pub fn came(session: &Session, request: &Request) {
    say!(
        trace,
        session,
        messageType = request.tag(),
        payloadBytes = length(request),
        "agent.session.inbound"
    );
}

/// The client may make this request, and the daemon begins with it.
pub fn asked(session: &Session, request: &Request) {
    match request {
        Request::DeleteAgentRequest(it) => {
            let agent = &it.agent_id;
            say!(
                info,
                session,
                agentId = agent,
                "Deleting agent {agent} from registry"
            );
        }
        Request::ArchiveAgentRequest(it) => {
            let agent = &it.agent_id;
            say!(info, session, agentId = agent, "Archiving agent {agent}");
        }
        Request::AgentUnarchiveRequest(it) => {
            let agent = &it.agent_id;
            say!(
                info,
                session,
                agentId = agent,
                requestId = it.request_id,
                "Unarchiving agent {agent}"
            );
        }
        Request::AgentDetachRequest(it) => {
            say!(
                info,
                session,
                agentId = it.agent_id,
                requestId = it.request_id,
                "Detaching agent from parent"
            );
        }
        Request::UpdateAgentRequest(it) => say!(
            info,
            session,
            agentId = it.agent_id,
            requestId = it.request_id,
            hasName = it.name.is_some(),
            labelCount = it.labels.as_ref().map_or(0, |labels| labels.len()),
            "session: update_agent_request"
        ),
        Request::RefreshAgentRequest(it) => {
            let agent = &it.agent_id;
            say!(
                info,
                session,
                agentId = agent,
                "Refreshing agent {agent} from persistence"
            );
        }
        Request::ResumeAgentRequest(it) => {
            if let Some(handle) = &it.handle {
                let (id, provider) = (&handle.session_id, &handle.provider);
                // Here Paseo means the session of the provider, and not the one of the client.
                say!(
                    info,
                    session,
                    sessionId = id,
                    provider,
                    "Resuming agent {id} ({provider})"
                );
            }
        }
        Request::ImportAgentRequest(it) => {
            let handle = it.provider_handle_id.as_ref().or(it.session_id.as_ref());
            let provider = it.provider_id.as_ref().or(it.provider.as_ref());
            if let (Some(handle), Some(provider)) = (handle, provider) {
                say!(
                    info,
                    session,
                    providerHandleId = handle,
                    provider,
                    "Importing agent {handle} ({provider})"
                );
            }
        }
        Request::CreateAgentRequest(it) => {
            creates(session, &it.config, it.worktree_name.as_deref());
        }
        Request::AgentCreateRequest(it) => {
            creates(session, &it.config, it.worktree_name.as_deref());
        }
        Request::CancelAgentRequest(it) => {
            let agent = &it.agent_id;
            say!(
                info,
                session,
                agentId = agent,
                "Cancel request received for agent {agent}"
            );
        }
        Request::SendAgentMessageRequest(it) => say!(
            trace,
            session,
            agentId = it.agent_id,
            messageId = it.message_id,
            activeTurnBehavior = it.active_turn_behavior.as_ref().map(|how| debug(Json(how))),
            textPrefix = start(&it.text),
            "agent.session.send_agent_message"
        ),
        Request::AgentPermissionResponse(it) => {
            let (agent, request) = (&it.agent_id, &it.request_id);
            say!(
                debug,
                session,
                agentId = agent,
                requestId = request,
                "Handling permission response for agent {agent}, request {request}"
            );
        }
        Request::ListCommandsRequest(it) => {
            let agent = &it.agent_id;
            say!(
                debug,
                session,
                agentId = agent,
                draftConfig = it.draft_config.as_ref().map(|draft| debug(Json(draft))),
                "Handling list commands request for agent {agent}"
            );
        }
        Request::SetAgentModeRequest(it) => say!(
            info,
            session,
            agentId = it.agent_id,
            modeId = it.mode_id,
            requestId = it.request_id,
            "session: set_agent_mode_request"
        ),
        Request::SetAgentModelRequest(it) => say!(
            info,
            session,
            agentId = it.agent_id,
            modelId = ?Json(&it.model_id),
            requestId = it.request_id,
            "session: set_agent_model_request"
        ),
        Request::SetAgentThinkingRequest(it) => say!(
            info,
            session,
            agentId = it.agent_id,
            thinkingOptionId = ?Json(&it.thinking_option_id),
            requestId = it.request_id,
            "session: set_agent_thinking_request"
        ),
        Request::SetAgentFeatureRequest(it) => say!(
            info,
            session,
            agentId = it.agent_id,
            featureId = it.feature_id,
            value = ?Json(&it.value),
            requestId = it.request_id,
            "session: set_agent_feature_request"
        ),
        Request::AgentConfigApplyRequest(it) => say!(
            info,
            session,
            agentId = it.agent_id,
            requestId = it.request_id,
            config = ?Json(&it.config),
            "session: agent.config.apply.request"
        ),
        Request::AgentMetadataUpdateRequest(it) => {
            say!(
                info,
                session,
                agentId = it.agent_id,
                requestId = it.request_id,
                "session: agent.metadata.update.request"
            );
        }
        Request::ProjectRenameRequest(it) => say!(
            info,
            session,
            projectId = it.project_id,
            requestId = it.request_id,
            hasCustomName = it.custom_name.is_some(),
            "session: project.rename.request"
        ),
        Request::ProjectRemoveRequest(it) => {
            say!(
                info,
                session,
                projectId = it.project_id,
                requestId = it.request_id,
                force = it.force,
                "session: project.remove.request"
            );
        }
        Request::WorkspaceTitleSetRequest(it) => say!(
            info,
            session,
            workspaceId = it.workspace_id,
            requestId = it.request_id,
            hasTitle = it.title.is_some(),
            "session: workspace.title.set.request"
        ),
        Request::WorkspaceMetadataUpdateRequest(it) => {
            say!(
                info,
                session,
                workspaceId = it.workspace_id,
                requestId = it.request_id,
                "session: workspace.metadata.update.request"
            );
        }
        Request::WorkspacePinSetRequest(it) => say!(
            info,
            session,
            workspaceId = it.workspace_id,
            pinned = it.pinned,
            requestId = it.request_id,
            "session: workspace.pin.set.request"
        ),
        Request::FileDownloadTokenRequest(it) => {
            let (cwd, path) = (&it.cwd, &it.path);
            say!(
                debug,
                session,
                cwd,
                path,
                "Handling file download token request for workspace {cwd} ({path})"
            );
        }
        _ => {}
    }
}

fn creates(session: &Session, config: &CreateAgentRequestMessageConfig, worktree: Option<&str>) {
    let (cwd, provider) = (&config.cwd, &config.provider);
    let with = worktree.map_or(String::new(), |name| format!(" with worktree {name}"));
    say!(
        info,
        session,
        cwd,
        provider,
        worktreeName = worktree,
        "Creating agent in {cwd} ({provider}){with}"
    );
}

pub fn created(session: &Session, agent: &str, provider: &str) {
    say!(info, session, agentId = agent, provider, "Created agent");
}

pub fn permission_forwarded(session: &Session, agent: &str) {
    say!(
        debug,
        session,
        agentId = agent,
        "Permission response forwarded to agent {agent}"
    );
}

pub fn phone_registered(session: &Session) {
    say!(info, session, "Registered push token");
}

/// `cwd` is what the client asked for.
pub fn project_opened(session: &Session, cwd: &str, answer: &OpenProjectResponseMessage) {
    let answer = &answer.payload;
    if let Some(workspace) = &answer.workspace {
        say!(
            info,
            session,
            requestedCwd = cwd,
            workspaceCwd = workspace.workspace_directory,
            workspaceId = workspace.id,
            workspaceKind = ?Json(&workspace.workspace_kind),
            projectId = ?Json(&workspace.project_id),
            projectKind = ?Json(&workspace.project_kind),
            "Project opened"
        );
    } else if answer.error_code.flatten().is_some() {
        say!(
            info,
            session,
            requestedCwd = cwd,
            reason = "directory_not_found",
            "Open project rejected"
        );
    }
}

pub fn project_added(session: &Session, cwd: &str, answer: &ProjectAddResponse) {
    let answer = &answer.payload;
    if let Some(project) = &answer.project {
        say!(
            info,
            session,
            requestedCwd = cwd,
            projectId = project.project_id,
            projectKind = ?Json(&project.project_kind),
            "Project added"
        );
    } else if answer.error_code.flatten().is_some() {
        say!(
            info,
            session,
            requestedCwd = cwd,
            reason = "directory_not_found",
            "Add project rejected"
        );
    }
}

/// A client wants to stop what an agent does. The log says how that goes.
pub struct Canceling<'a> {
    session: &'a Session,
    agent: &'a str,
    /// `None` if there is nothing to stop.
    since: Option<Instant>,
}

impl<'a> Canceling<'a> {
    /// `now` is how the agent is before that. There is none if nobody knows it.
    pub fn of(session: &'a Session, agent: &'a str, now: Option<&Agent>) -> Self {
        let runs = now.is_some_and(|now| now.turn().is_some());
        let lifecycle = now.map(|now| debug(Json(describe_agent::status(now.status()))));
        match now {
            None => say!(
                trace,
                session,
                agentId = agent,
                "cancelAgentRunCommand: agent not found"
            ),
            Some(_) if !runs => say!(
                trace,
                session,
                agentId = agent,
                lifecycle,
                hasInFlightRun = false,
                "cancelAgentRunCommand: skipping because agent is not running"
            ),
            Some(_) => say!(
                debug,
                session,
                agentId = agent,
                lifecycle,
                hasInFlightRun = true,
                "cancelAgentRunCommand: interrupting"
            ),
        }
        Self {
            session,
            agent,
            since: runs.then(Instant::now),
        }
    }

    pub fn done(self, canceled: &Result<(), AgentError>) {
        let (Some(since), session) = (self.since, self.session) else {
            return;
        };
        let cancellation = match canceled {
            Ok(()) => "settled",
            Err(AgentError::StillRunning { .. }) => "refused",
            // Something else went wrong, and the answer to the client says what.
            Err(_) => return,
        };
        say!(
            debug,
            session,
            agentId = self.agent,
            cancellation,
            durationMs = since.elapsed().as_millis() as u64,
            "cancelAgentRunCommand: cancelAgentRun completed"
        );
    }
}

/// What becomes of the settings of a project.
#[derive(Clone, Copy)]
pub enum Config<'a> {
    Missing,
    Writing,
    NotWritten(&'a Wrong),
    Written,
}

pub fn project_config(session: &Session, root: &str, request: &str, config: Config) {
    let (outcome, text) = match config {
        Config::Missing => ("missing_project_config", "Project config missing"),
        Config::Writing => ("write_attempt", "Writing project config"),
        Config::NotWritten(wrong) => (code(wrong), "Project config write did not complete"),
        Config::Written => ("written", "Project config written"),
    };
    say!(
        debug,
        session,
        repoRoot = root,
        requestId = request,
        outcome,
        "{text}"
    );
}

fn code(wrong: &Wrong) -> &'static str {
    match wrong {
        Wrong::ProjectNotFound(_) => "project_not_found",
        Wrong::InvalidProjectConfig(_) => "invalid_project_config",
        Wrong::StaleProjectConfig(_) => "stale_project_config",
        Wrong::WriteFailed(_) => "write_failed",
    }
}

pub fn wants_workspaces(session: &Session, request: &FetchWorkspacesRequestMessage) {
    say!(
        debug,
        session,
        requestId = request.request_id,
        subscribeRequested = request.subscribe.is_some(),
        filter = ?Json(&request.filter),
        sort = ?Json(&request.sort),
        page = ?Json(&request.page),
        "fetch_workspaces_request_received"
    );
}

pub fn has_workspaces(session: &Session, answer: &FetchWorkspacesResponseMessage) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let answer = &answer.payload;
    let page = &answer.page_info;
    say!(
        debug,
        session,
        requestId = answer.request_id,
        filteredCount = page.total_count,
        returnedCount = answer.entries.len(),
        hasMore = page.has_more,
        nextCursor = ?Json(&page.next_cursor),
        "fetch_workspaces_entries_listed"
    );
    let workspaces = answer.entries.iter().map(|entry| {
        json!({
            "id": entry.id,
            "projectId": entry.project_id,
            "projectDisplayName": entry.project_display_name,
            "name": entry.name,
            "status": entry.status,
            "workspaceKind": entry.workspace_kind,
            "activityAt": entry.activity_at,
        })
    });
    let workspaces: Vec<_> = workspaces.collect();
    let mut projects: Vec<_> = vec![];
    let mut statuses = BTreeMap::<String, usize>::new();
    for workspace in &workspaces {
        let project = &workspace["projectId"];
        if project.is_string() && !projects.contains(&project) {
            projects.push(project);
        }
        let status = workspace["status"].as_str().unwrap_or_default();
        *statuses.entry(status.into()).or_default() += 1;
    }
    let payload = json!({
        "count": workspaces.len(),
        "projectIds": projects,
        "statusCounts": statuses,
        "workspaces": workspaces,
    });
    say!(
        debug,
        session,
        requestId = answer.request_id,
        subscriptionId = answer.subscription_id.as_ref().and_then(Option::as_ref),
        pageInfo = ?Json(page),
        payload = ?Json(&payload),
        "fetch_workspaces_response_ready"
    );
}

/// Follows what all agents do, whether or not a client looks at them.
pub fn follow(updates: &Updates, sessions: Sessions) {
    updates.listen(move |update| {
        if tracing::enabled!(tracing::Level::TRACE) {
            told(update, &sessions);
        }
        true
    });
}

/// Each client gets a line of its own. As in Paseo, that is before anybody looks at what it wants.
fn told(update: &Update, sessions: &Sessions) {
    match update {
        Update::Agent(agent) | Update::AsSaved(agent) => {
            agent_log::shows(agent);
            for session in sessions.all() {
                say!(
                    trace,
                    session,
                    agentId = agent.id,
                    provider = agent.provider,
                    providerSessionId = Some(&*agent.session.id).filter(|id| !id.is_empty()),
                    turnId = agent.turn().map(|turn| &*turn.id),
                    lifecycle = ?Json(agent.status()),
                    "agent.session.forward_update"
                );
            }
        }
        Update::Stream(news) => {
            let Ok(told) = describe_agent::stream(news, None, true) else {
                return;
            };
            let told = &told.payload;
            let place = json!({
                "seq": told.seq,
                "epoch": told.epoch,
                "timestamp": told.timestamp,
            });
            let (turn, event) = (news.turn.as_deref(), json!(told.event));
            agent_log::tells(&news.agent, &news.provider, turn, &place, &event);
            for session in sessions.all() {
                say!(
                    trace,
                    session,
                    agentId = news.agent,
                    provider = news.provider,
                    turnId = turn,
                    seq = told.seq,
                    epoch = told.epoch,
                    event = ?Json(&event),
                    "agent.session.forward_stream"
                );
            }
        }
        _ => {}
    }
}

/// The start of a message, cut as in Paseo. Half of a letter at the end is left out.
fn start(text: &str) -> &str {
    let mut length = 0;
    let end = text.char_indices().find(|(_, letter)| {
        length += letter.len_utf16();
        length > START_OF_TEXT
    });
    end.map_or(text, |(end, _)| &text[..end])
}

/// How long a message is as text, as JavaScript counts it.
fn length(message: &impl Serialize) -> usize {
    serde_json::to_string(message).map_or(0, |text| text.encode_utf16().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_and_counted_as_javascript_does() {
        assert_eq!(start("short"), "short");
        let long = "ä".repeat(START_OF_TEXT + 1);
        assert_eq!(start(&long), "ä".repeat(START_OF_TEXT));
        // This letter counts as two, and only one of them has room.
        let split = format!("{}😀", "a".repeat(START_OF_TEXT - 1));
        assert_eq!(start(&split), "a".repeat(START_OF_TEXT - 1));
        assert_eq!(length(&"😀"), 4);
    }
}
