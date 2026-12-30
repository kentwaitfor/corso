//! What agents do with their tools on daemons on other machines.

mod old_lists;

use std::time::Duration;

use corso_agents::agent_tools::{Arguments, Failure, creation};
use corso_agents::followers::Follow;
use corso_core::agents::caller::check_labels;
use corso_core::agents::following::Beginning;
use corso_core::agents::news::QUEUED;
use corso_core::agents::{parent_labels, patch};
use corso_core::timeline::{Item, activity_of};
use corso_protocol::{
    AgentSnapshotPayload, CreationSnapshotWorkspace as Workspace,
    FetchAgentsResponseMessagePayload, FetchWorkspacesResponseMessagePayload,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::agent_making::{FOR_THE_USER, NOT_FOLLOWED, is_hidden};
use super::far::{Setback, Visit};
use super::far_watch::view_of;
use super::tool_requests::{DISPATCHED, Target, Tools, row};
use super::workspace_tools::{self, details, far_summary};

/// How long the other daemon may take until an agent has a message.
const DELIVERY: Duration = Duration::from_secs(150);
/// Rows of a list that are asked for at a time.
const PAGE: i64 = 200;

const NO_ID: &str = "workspaceId is required when targeting a remote host";
const NEEDS_WORKTREE: &str = "Worktree options require isolation worktree";
const OF_WORKTREES: [&str; 7] = [
    "mode",
    "worktreeSlug",
    "branchName",
    "baseBranch",
    "branch",
    "prNumber",
    "forge",
];

type Done = Result<Value, Setback>;

impl From<Setback> for Failure {
    fn from(setback: Setback) -> Self {
        Self {
            text: setback.text,
            code: setback.code,
            is_unknown: setback.is_unknown,
            facts: None,
        }
    }
}

impl From<String> for Setback {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

/// How a list is asked for, without the values that are not there.
struct Search {
    filter: Map<String, Value>,
    background: bool,
    limit: usize,
}

impl Search {
    fn read(arguments: &Arguments, texts: &[&str]) -> Self {
        let mut filter = Map::new();
        for name in texts {
            if let Some(text) = named(arguments, name) {
                filter.insert((*name).into(), text.into());
            }
        }
        let background = arguments.get("includeBackground") == Some(&Value::Bool(true));
        if background {
            filter.insert("includeBackground".into(), true.into());
        }
        let limit = arguments.get("limit").and_then(Value::as_f64);
        Self {
            filter,
            background,
            limit: limit.unwrap_or(20.0) as usize,
        }
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.filter.get(name)?.as_str()
    }
}

/// Text that is not empty.
fn named<'a>(arguments: &'a Arguments, name: &str) -> Option<&'a str> {
    let text = arguments.get(name)?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn read<T: DeserializeOwned>(answer: Value) -> Result<T, Setback> {
    serde_json::from_value(answer).map_err(|error| Setback::new(error.to_string()))
}

/// What an answer brings under this name. Its error is an error here.
fn brought<T: DeserializeOwned>(mut answer: Value, name: &str) -> Result<Option<T>, Setback> {
    if let Some(error) = answer["error"].as_str().filter(|error| !error.is_empty()) {
        return Err(Setback::new(error));
    }
    read(answer[name].take())
}

/// For requests that the other daemon can turn down.
fn accepted(answer: &Value, what: &str) -> Result<(), Setback> {
    if answer["accepted"] == true {
        return Ok(());
    }
    let error = answer["error"].as_str().map(str::to_owned);
    Err(Setback::new(
        error.unwrap_or_else(|| format!("{what} rejected")),
    ))
}

impl Visit {
    fn needs(&self, feature: &str, otherwise: &str) -> Result<(), Setback> {
        match self.offers(feature) {
            true => Ok(()),
            false => Err(Setback::new(otherwise)),
        }
    }

    fn needs_background(&self) -> Result<(), Setback> {
        let error = "Update the host to use background workspaces.";
        self.needs("backgroundWorkspaces", error)
    }

    pub async fn agent(&mut self, id: &str) -> Result<Option<AgentSnapshotPayload>, Setback> {
        let request = json!({ "type": "fetch_agent_request", "agentId": id });
        brought(self.ask(request).await?, "agent")
    }

    async fn known_agent(&mut self, id: &str) -> Result<AgentSnapshotPayload, Setback> {
        let agent = self.agent(id).await?;
        agent.ok_or_else(|| Setback::new(format!("Agent {id} not found")))
    }

    async fn agents(
        &mut self,
        search: &Search,
        more: Value,
    ) -> Result<FetchAgentsResponseMessagePayload, Setback> {
        read(self.list("fetch_agents_request", search, more).await?)
    }

    async fn workspaces(
        &mut self,
        search: &Search,
        more: Value,
    ) -> Result<FetchWorkspacesResponseMessagePayload, Setback> {
        read(self.list("fetch_workspaces_request", search, more).await?)
    }

    async fn list(&mut self, kind: &str, search: &Search, more: Value) -> Done {
        let mut request = json!({ "type": kind, "filter": search.filter });
        if search.background {
            self.needs_background()?;
            request["includeBackground"] = true.into();
        }
        if let (Some(request), Value::Object(more)) = (request.as_object_mut(), more) {
            request.extend(more);
        }
        self.ask(request).await
    }

    /// Looks through all workspaces, as Paseo does for daemons of any age.
    async fn find_workspace(&mut self, id: &str) -> Result<Option<Workspace>, Setback> {
        let mut filter = Map::from_iter([("query".into(), id.into())]);
        let background = self.offers("backgroundWorkspaces");
        if background {
            filter.insert("includeBackground".into(), true.into());
        }
        let search = Search {
            filter,
            background: false,
            limit: 0,
        };
        let mut page = json!({ "limit": PAGE });
        loop {
            let found = self.workspaces(&search, json!({ "page": page })).await?;
            if let Some(found) = found.entries.into_iter().find(|entry| entry.id == id) {
                return Ok(Some(found));
            }
            match found.page_info.next_cursor {
                Some(cursor) => page["cursor"] = cursor.into(),
                None => return Ok(None),
            }
        }
    }

    async fn known_workspace(&mut self, id: &str) -> Result<Workspace, Setback> {
        let found = self.find_workspace(id).await?;
        found.ok_or_else(|| Setback::new(format!("Workspace {id} not found")))
    }
}

impl Tools {
    pub(super) async fn do_there(&self, server: &str, tool: &str, given: Arguments) -> Done {
        let mut there = Visit::begin(&self.daemon, server).await?;
        let there = &mut there;
        match tool {
            "create_agent" => self.create_there(server, there, given).await,
            "create_workspace" => self.new_workspace_there(there, given).await,
            "list_workspaces" => workspaces(there, &given).await,
            "inspect_workspace" => workspace(there, &given).await,
            "update_workspace" => change_workspace(there, &given).await,
            "send_agent_prompt" => self.send_there(server, there, &given).await,
            "get_agent_status" => {
                let agent = there.known_agent(text(&given, "agentId")).await?;
                Ok(json!({ "status": agent.status, "snapshot": agent }))
            }
            "get_agent_activity" => activity(there, &given).await,
            "list_agents" => agents(there, given).await,
            _ => Err(Setback::new(format!("{tool} only works on this host"))),
        }
    }

    /// The agent that somebody here wants to follow.
    pub(super) async fn target_there(&self, server: &str, id: &str) -> Result<Target, String> {
        let there = Visit::begin(&self.daemon, server).await;
        let mut there = there.map_err(|setback| setback.text)?;
        let agent = there.known_agent(id).await;
        let agent = agent.map_err(|setback| setback.text)?;
        let view = view_of(&agent, server);
        if view.is_archived {
            return Err(format!("Agent {} is archived", agent.id));
        }
        Ok(Target {
            active: view.is_active(),
            last: view.token(),
            status: agent.status,
            waits_for: view.waits_for.unwrap_or_default(),
            id: agent.id,
        })
    }

    async fn create_there(&self, server: &str, there: &mut Visit, given: Arguments) -> Done {
        let (asked, key) = creation::read_for_another(given)?;
        if self.caller.is_some() {
            check_labels(&asked.labels).map_err(|error| Setback::new(error.to_string()))?;
        }
        let caller = self.calling().await?;
        let settings = asked.settings;
        // The other daemon does not see the caller, so what comes from it is decided here.
        let same = caller.as_ref();
        let same = same.filter(|caller| caller.provider == asked.provider);
        let mode = same.and_then(|caller| caller.session.mode.clone());
        let creation::Place::Existing { workspace: id, .. } = asked.place else {
            return Err(Setback::new(NO_ID));
        };
        let workspace = there.known_workspace(&id).await?;
        let mut labels = asked.labels;
        if let Some(caller) = caller.as_ref().filter(|_| !asked.detached) {
            let home = &self.daemon.identity.server_id;
            labels.extend(parent_labels(home, &caller.id));
        }
        let mut request = json!({
            "type": "agent.create.request",
            "config": without_nulls(json!({
                "provider": asked.provider,
                "model": asked.model,
                "cwd": workspace.workspace_directory,
                "title": asked.title,
                "modeId": settings.mode_id.or(mode),
                "thinkingOptionId": settings.thinking_option_id,
                "featureValues": settings.features,
            })),
            "workspaceId": id,
            "labels": labels,
            "initialPrompt": asked.prompt,
            "idempotencyKey": key.unwrap_or_else(|| Uuid::new_v4().to_string()),
            "subscribe": true,
        });
        let hidden = caller.as_ref().is_some_and(is_hidden);
        // Older daemons refuse any word about it.
        if asked.background.unwrap_or(hidden) {
            let error = "Update the host to use background agents.";
            there.needs("backgroundAgents", error)?;
            request["background"] = true.into();
        }
        let made = there.ask_patiently(request).await.map_err(Setback::known)?;
        let made: Option<AgentSnapshotPayload> = brought(made, "agent")?;
        let agent = made.ok_or_else(|| Setback::new("Agent creation failed"))?;
        let mut answer = json!({
            "agentId": agent.id.as_str(),
            "type": agent.provider,
            "status": agent.status,
            "cwd": agent.cwd,
        });
        if let Some(workspace) = agent.workspace_id {
            answer["workspaceId"] = workspace.into();
        }
        answer["currentModeId"] = json!(agent.current_mode_id);
        answer["availableModes"] = json!(agent.available_modes);
        answer["detached"] = asked.detached.into();
        let follow = asked.follow.unwrap_or(!asked.detached);
        answer["subscribed"] = (follow && caller.is_some()).into();
        answer["guidance"] = match &caller {
            None => FOR_THE_USER.into(),
            Some(_) if !follow => NOT_FOLLOWED.into(),
            Some(caller) => {
                let follow = Follow {
                    follower: caller.id.clone(),
                    followed: agent.id,
                    server: Some(server.into()),
                    by_birth: Some(!asked.detached),
                    last: None,
                    beginning: Beginning {
                        active: true,
                        first: true,
                    },
                };
                let following = self.daemon.followers.follow(follow).await;
                let following = following
                    .ok_or_else(|| Setback::new("Agent subscriptions are not configured"))?;
                following.map_err(|error| Setback::new(error.to_string()))?;
                self.about_following(&caller.id).await.into()
            }
        };
        Ok(answer)
    }

    async fn send_there(&self, server: &str, there: &mut Visit, given: &Arguments) -> Done {
        // Nothing is sent before this, so its errors leave no doubt.
        let agent = there.known_agent(text(given, "agentId")).await;
        let agent = agent.map_err(Setback::known)?;
        let mode = given.get("sessionMode").filter(|mode| mode.is_string());
        let mut request = json!({
            "type": "send_agent_message_request",
            "agentId": agent.id,
            "text": given.get("prompt"),
            "messageId": Uuid::new_v4().to_string(),
        });
        let behavior = given.get("activeTurnBehavior").and_then(Value::as_str);
        let behavior = match &self.caller {
            Some(caller) => {
                let error = "Update the Paseo host to send messages with agent provenance.";
                there.needs("agentMessageProvenance", error)?;
                let error =
                    "Update the Paseo host to send messages with a qualified agent address.";
                there.needs("agentMessageBatching", error)?;
                request["sourceAgentId"] = caller.as_str().into();
                request["sourceAgentServerId"] = self.daemon.identity.server_id.as_str().into();
                if let Some(mode) = mode {
                    request["sessionMode"] = mode.clone();
                }
                match behavior {
                    _ if there.offers("agentActiveTurnBehaviors") => behavior,
                    Some("steer") => {
                        return Err(Setback::new(
                            "Update the Paseo host to steer a running turn from an agent. Leave the behavior out \
                             to queue the message, or use interrupt.",
                        ));
                    }
                    behavior => behavior.filter(|behavior| *behavior == "interrupt"),
                }
            }
            None => {
                if let Some(mode) = mode {
                    let request = json!({
                        "type": "set_agent_mode_request", "agentId": agent.id, "modeId": mode,
                    });
                    accepted(&there.ask(request).await?, "setAgentMode")?;
                }
                if behavior == Some("queue") {
                    let error = "Update the Paseo host to queue a message behind a running turn without an agent \
                                 sender.";
                    there.needs("nonAgentMessageQueue", error)?;
                }
                behavior
            }
        };
        if let Some(behavior) = behavior {
            request["activeTurnBehavior"] = behavior.into();
        }
        let sent = there.ask_for(request, DELIVERY).await?;
        accepted(&sent, "sendAgentMessage")?;
        let mut answer = json!({ "success": true });
        for name in ["deliveryStatus", "activeTurnBehavior", "messageId"] {
            if let Some(fact) = sent[name].as_str().filter(|fact| !fact.is_empty()) {
                answer[name] = fact.into();
            }
        }
        answer["status"] = json!(agent.status);
        let (follows, news) = match &self.caller {
            Some(caller) => self.about_news(caller, &agent.id, Some(server)).await,
            None => Default::default(),
        };
        answer["subscribed"] = follows.into();
        let queued = sent["deliveryStatus"] == "queued";
        answer["guidance"] = match (&self.caller, queued) {
            (None, true) => QUEUED.into(),
            (None, false) => DISPATCHED.into(),
            (Some(_), true) => {
                let told = sent["guidance"].as_str().filter(|told| !told.is_empty());
                let told = told.unwrap_or("Queued for delivery after the current turn ends.");
                format!("{told} {news}").into()
            }
            (Some(_), false) => format!("Dispatch acknowledged. {news}").into(),
        };
        Ok(answer)
    }

    async fn new_workspace_there(&self, there: &mut Visit, given: Arguments) -> Done {
        let source = source(&given)?;
        let caller = self.calling().await?;
        let hidden = caller.as_ref().is_some_and(is_hidden).then_some(true);
        let asked = given.get("background").and_then(Value::as_bool);
        let mut request = json!({
            "type": "workspace.create.request",
            "idempotencyKey": Uuid::new_v4().to_string(),
            "subscribe": true,
        });
        if source["kind"] == "managed_directory" {
            let error = "Update the host to use projectless workspaces.";
            there.needs("projectlessWorkspaces", error)?;
        }
        request["source"] = source;
        if let Some(background) = asked.or(hidden) {
            there.needs_background()?;
            request["background"] = background.into();
        }
        if let Some(Value::Object(notes)) = given.get("metadata") {
            there.needs("entityMetadata", "Update the host to use metadata.")?;
            let mut metadata = Map::new();
            patch(&mut metadata, notes);
            request["metadata"] = metadata.into();
        }
        if let Some(title) = given.get("title") {
            request["title"] = title.clone();
        }
        let made = there.ask_patiently(request).await.map_err(Setback::known)?;
        let made: Option<Workspace> = brought(made, "workspace")?;
        let made = made.ok_or_else(|| Setback::new("Workspace creation failed"))?;
        Ok(far_summary(&made))
    }
}

fn text<'a>(given: &'a Arguments, name: &str) -> &'a str {
    given.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn without_nulls(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    value
}

/// Where a new workspace comes from.
fn source(given: &Arguments) -> Result<Value, Setback> {
    let has = |name: &&str| given.contains_key(*name);
    let isolation = text(given, "isolation");
    if isolation == "managed" {
        let wrong = [
            (has(&"path"), "path cannot be set when isolation is managed"),
            (
                has(&"projectId"),
                "projectId cannot be set when isolation is managed",
            ),
            (OF_WORKTREES.iter().any(has), NEEDS_WORKTREE),
        ];
        return match wrong.iter().find(|(is_wrong, _)| *is_wrong) {
            Some((_, error)) => Err(Setback::new(*error)),
            None => Ok(json!({ "kind": "managed_directory" })),
        };
    }
    let path = creation::path_for_another(given)?;
    if isolation == "local" {
        return Ok(without_nulls(json!({
            "kind": "directory", "path": path, "projectId": given.get("projectId"),
        })));
    }
    let mode = given.get("mode").and_then(Value::as_str);
    let number = given.get("prNumber");
    if mode == Some("branch-off") && number.is_some() {
        let error = "branch, prNumber, and forge require a checkout mode";
        return Err(Setback::new(error));
    }
    let branches = mode == Some("branch-off") || (mode.is_none() && number.is_none());
    Ok(without_nulls(json!({
        "kind": "worktree",
        "cwd": path,
        "projectId": given.get("projectId"),
        "action": if branches { "branch-off" } else { "checkout" },
        "baseBranch": given.get("baseBranch"),
        "branchName": given.get("branchName"),
        "refName": given.get("branch"),
        "githubPrNumber": number,
        "worktreeSlug": given.get("worktreeSlug"),
    })))
}

async fn agents(there: &mut Visit, given: Arguments) -> Done {
    let mut search = Search::read(&given, &["query", "workspaceId", "cwd"]);
    let archived = given.get("includeArchived") == Some(&Value::Bool(true));
    let filter = &mut search.filter;
    filter.insert("includeArchived".into(), archived.into());
    for name in ["statuses", "labels"] {
        let some = |value: &&Value| {
            let empty = value.as_array().is_some_and(Vec::is_empty);
            !empty && !value.as_object().is_some_and(Map::is_empty)
        };
        if let Some(value) = given.get(name).filter(some) {
            filter.insert(name.into(), value.clone());
        }
    }
    if !there.offers("discoveryQuery") {
        return old_lists::agents(there, search).await;
    }
    let more = json!({ "order": "attention", "page": { "limit": search.limit } });
    let found = there.agents(&search, more).await?;
    let rows: Vec<_> = found
        .entries
        .iter()
        .map(|entry| row(&entry.agent))
        .collect();
    Ok(json!({
        "totalCount": found.page_info.total_count.unwrap_or(rows.len() as i64),
        "agents": rows,
        "hasMore": found.page_info.has_more,
    }))
}

async fn workspaces(there: &mut Visit, given: &Arguments) -> Done {
    let search = Search::read(given, &["query", "projectId", "cwd"]);
    if !there.offers("discoveryQuery") {
        return old_lists::workspaces(there, search).await;
    }
    let more = json!({ "page": { "limit": search.limit } });
    let found = there.workspaces(&search, more).await?;
    let rows: Vec<_> = found.entries.iter().map(workspace_tools::row).collect();
    Ok(json!({
        "totalCount": found.page_info.total_count.unwrap_or(rows.len() as i64),
        "workspaces": rows,
        "hasMore": found.page_info.has_more,
    }))
}

async fn workspace(there: &mut Visit, given: &Arguments) -> Done {
    let id = named(given, "workspaceId").ok_or_else(|| Setback::new(NO_ID))?;
    let found = if there.offers("discoveryQuery") {
        let request = json!({ "type": "fetch_workspace_request", "workspaceId": id });
        let found: Option<Workspace> = brought(there.ask(request).await?, "workspace")?;
        found.ok_or_else(|| Setback::new(format!("Workspace {id} not found")))?
    } else {
        there.known_workspace(id).await?
    };
    Ok(details(&found))
}

async fn change_workspace(there: &mut Visit, given: &Arguments) -> Done {
    let id = named(given, "workspaceId").ok_or_else(|| Setback::new(NO_ID))?;
    let (title, notes) = (given.get("title"), given.get("metadata"));
    if title.is_none() && notes.is_none() {
        let error = "Specify at least one field to update: title or metadata";
        return Err(Setback::new(error));
    }
    // A daemon that has no notes fails here, before the title is changed.
    if let Some(notes) = notes {
        there.needs("entityMetadata", "Update the host to use metadata.")?;
        let request = json!({
            "type": "workspace.metadata.update.request", "workspaceId": id, "patch": notes,
        });
        accepted(&there.ask(request).await?, "setWorkspaceMetadata")?;
    }
    if let Some(title) = title {
        let request = json!({
            "type": "workspace.title.set.request", "workspaceId": id, "title": title,
        });
        accepted(&there.ask(request).await?, "setWorkspaceTitle")?;
    }
    Ok(far_summary(&there.known_workspace(id).await?))
}

async fn activity(there: &mut Visit, given: &Arguments) -> Done {
    let agent = there.known_agent(text(given, "agentId")).await?;
    let limit = given.get("limit").and_then(Value::as_f64);
    let limit = limit.unwrap_or_default().max(0.0) as usize;
    let request = json!({
        "type": "fetch_agent_timeline_request",
        "agentId": agent.id,
        "direction": "tail",
        "limit": limit,
    });
    let entries: Option<Vec<Value>> = brought(there.ask(request).await?, "entries")?;
    let entries = entries.unwrap_or_default().into_iter();
    let items: Result<Vec<Item>, _> = entries
        .map(|mut entry| read(entry["item"].take()))
        .collect();
    let items = items?;
    Ok(json!({
        "agentId": agent.id,
        "updateCount": items.len(),
        "content": activity_of(&items, limit),
        "currentModeId": agent.current_mode_id,
    }))
}
