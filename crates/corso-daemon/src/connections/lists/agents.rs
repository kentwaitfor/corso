//! The list of agents.

use std::collections::{HashMap, HashSet, VecDeque};

use corso_core::agents::{Reach, Visibility};
use corso_core::copies::Tracked;
use corso_protocol::{
    FetchAgentsRequestMessage, FetchAgentsRequestMessageScope, FetchAgentsRequestMessageSync,
    FetchAgentsResponseMessage, FetchAgentsResponseMessagePayload,
    FetchAgentsResponseMessagePayloadPageInfo, SessionOutboundMessage,
};

use super::{Agent, Lists, number};
use crate::connections::agent_requests::ListError;
use crate::connections::outbox::{Outbox, WantedAgents};
use crate::connections::{Daemon, agent_requests, subscription_id};
use crate::updates::{Snapshot, Version};

/// How many of the last states of all agents are remembered, for connections that are behind the others.
const RECENT: usize = 64;

/// The numbered list of agents, and which states of them have a number.
#[derive(Default)]
pub struct Numbered {
    list: Tracked<Agent>,
    /// The newest state of each agent that was noted.
    versions: HashMap<String, Version>,
    recent: VecDeque<Noted>,
}

/// What clients hear of one state of an agent.
struct Noted {
    id: String,
    version: Version,
    /// `None` if the list does not have the agent then.
    entry: Option<Agent>,
    seq: u64,
}

impl Numbered {
    fn is_old(&self, agent: &Snapshot) -> bool {
        let newest = self.versions.get(&agent.id);
        newest.is_some_and(|newest| agent.version() < *newest)
    }

    fn noted(&self, agent: &Snapshot) -> Option<(Option<Agent>, i64)> {
        let is_it = |noted: &&Noted| noted.version == agent.version() && noted.id == agent.id;
        let noted = self.recent.iter().rev().find(is_it)?;
        Some((noted.entry.clone(), number(noted.seq)))
    }

    async fn note(&mut self, daemon: &Daemon, agent: &Snapshot) -> (Option<Agent>, i64) {
        let is_listed = agent_requests::fits(daemon, None, agent)
            && daemon.workspaces.has(agent.workspace_id.as_deref()).await;
        let (entry, seq) = if is_listed {
            let entry = agent_requests::entry(daemon, agent).await;
            let seq = self.list.set(&agent.id, entry.clone());
            (Some(entry), seq)
        } else {
            (None, self.list.remove(&agent.id))
        };
        self.versions.insert(agent.id.clone(), agent.version());
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(Noted {
            id: agent.id.clone(),
            version: agent.version(),
            entry: entry.clone(),
            seq,
        });
        (entry, number(seq))
    }

    fn remove(&mut self, id: &str) -> i64 {
        self.versions.remove(id);
        number(self.list.remove(id))
    }
}

impl Lists {
    /// An agent as it was when `told` was published, and the number of that. `None` if the list does not have it.
    ///
    /// Every connection asks this for itself, and one can be behind another. So an older state never gets a newer
    /// number: it keeps the one it had, or the newest state takes its place.
    pub async fn agent(&self, daemon: &Daemon, told: &Snapshot) -> (Option<Agent>, i64) {
        let mut agents = self.agents.lock().await;
        // The list is locked while the agent is read, so nobody notes a newer state in between.
        let Some(now) = daemon.agents.now(&told.id).await else {
            return (None, agents.remove(&told.id));
        };
        if !agents.is_old(told) {
            return agents.note(daemon, told).await;
        }
        match agents.noted(told) {
            Some(noted) => noted,
            None => agents.note(daemon, &now).await,
        }
    }

    /// The number of the end of an agent.
    pub async fn removed_agent(&self, id: &str) -> i64 {
        self.agents.lock().await.remove(id)
    }
}

pub async fn answer(
    daemon: &Daemon,
    request: FetchAgentsRequestMessage,
    outbox: &Outbox,
) -> Result<SessionOutboundMessage, ListError> {
    let wanted = request.subscribe.as_ref();
    let id = wanted.map(|wanted| subscription_id::new(wanted.subscription_id.as_deref()));
    let reach = agent_requests::reach(&request, outbox.form);
    let count = request.sync.as_ref();
    let count = count.map(|_| daemon.lists.count(reach));
    let filter = request.filter.clone();
    let (answered, held) = match request.sync.clone() {
        Some(sync) => {
            let (payload, held) = agents(daemon, request, id.clone(), reach, &sync).await?;
            (payload, Some(held))
        }
        None => {
            let page = request.page.as_ref();
            let later = page.is_some_and(|page| page.cursor.is_some());
            let payload = agent_requests::list(daemon, request, id.clone(), outbox.form).await?;
            let whole = !later && !payload.page_info.has_more;
            let entries = payload.entries.iter();
            let held = whole.then(|| entries.map(|one| one.agent.id.clone()).collect());
            (payload, held)
        }
    };
    if let Some(subscription) = id {
        outbox.follow_agents(WantedAgents {
            subscription,
            reach,
            count,
            filter,
            held,
        });
    }
    let message = FetchAgentsResponseMessage {
        r#type: Default::default(),
        payload: answered,
    };
    Ok(SessionOutboundMessage::FetchAgentsResponse(Box::new(
        message,
    )))
}

/// Returns the ids of all agents that the client has then, too.
async fn agents(
    daemon: &Daemon,
    request: FetchAgentsRequestMessage,
    subscription: Option<String>,
    reach: Reach,
    sync: &FetchAgentsRequestMessageSync,
) -> Result<(FetchAgentsResponseMessagePayload, HashSet<String>), ListError> {
    if request.scope != Some(FetchAgentsRequestMessageScope::Active) || request.filter.is_some() {
        let need = "Sequenced agent directory reads require scope=active and no filter.";
        return Err(ListError::Invalid(need));
    }
    let lists = &daemon.lists;
    let mut numbered = lists.agents.lock().await;
    let hidden = daemon.workspaces.hidden().await;
    let seen = |entry: &Agent| {
        let workspace = entry.agent.workspace_id.as_ref();
        let visibility = match entry.agent.background {
            Some(true) => Visibility::Background,
            _ => Visibility::Shown,
        };
        reach.has(visibility, workspace.is_some_and(|id| hidden.contains(id)))
    };
    let mut held = HashSet::new();
    let mut entries = vec![];
    for agent in agent_requests::active(daemon, daemon.agents.all(false).await).await {
        numbered.versions.insert(agent.id.clone(), agent.version());
        let entry = agent_requests::entry(daemon, &agent).await;
        if seen(&entry) {
            held.insert(agent.id.clone());
        }
        entries.push((agent.id.clone(), entry));
    }
    numbered.list.set_all(entries);
    let update = numbered.list.read(lists.after(sync, reach));
    drop(numbered);
    let meta = lists.meta(&update, reach);
    let entries = update.entries.into_iter();
    let entries = entries.filter(|(_, entry)| seen(entry));
    let entries = entries.map(|(seq, mut entry)| {
        entry.sync_seq = Some(number(seq));
        entry
    });
    let payload = FetchAgentsResponseMessagePayload {
        request_id: request.request_id,
        subscription_id: subscription.map(Some),
        entries: entries.collect(),
        page_info: FetchAgentsResponseMessagePayloadPageInfo {
            next_cursor: None,
            prev_cursor: None,
            has_more: false,
            total_count: None,
        },
        sync: Some(meta),
    };
    Ok((payload, held))
}
