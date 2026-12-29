//! What others give to an agent each time its conversation opens: variables, instructions, tools, and a program around
//! the provider's.
//!
//! One of them can start again while the conversation goes on. Then only that one is asked again, and its tools change at
//! once. Everything else needs the conversation to open again, which the agent does before its next turn.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use corso_core::agents::ToolServer;
use corso_system::preparing::{Variables, Wrap};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenReason {
    Create,
    Resume,
    Refresh,
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// Somebody works with the agent.
    Interactive,
    /// Only to read what was said.
    History,
}

/// What of all this the agent can have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Abilities {
    pub tools: bool,
    pub disabled_tools: Vec<String>,
    pub append_system_prompt: bool,
    pub mcp_servers: bool,
}

/// What can change about an agent while its conversation is open.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Facts {
    pub workspace_id: Option<String>,
    pub title: Option<String>,
    pub background: bool,
    pub labels: Map<String, Value>,
    pub metadata: Map<String, Value>,
}

/// A tool as somebody describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GivenTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    pub input_schema: Value,
}

/// What everybody can change. Tools and servers are only one's own, and the rest is that of those before too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extras {
    pub env: Variables,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_system_prompt: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap: Option<Wrap>,
    pub tools: Vec<GivenTool>,
    pub mcp_servers: BTreeMap<String, ToolServer>,
}

impl Extras {
    /// What the next one gets.
    fn passed_on(&self) -> Self {
        Self {
            env: self.env.clone(),
            append_system_prompt: self.append_system_prompt.clone(),
            wrap: self.wrap.clone(),
            ..Self::default()
        }
    }

    fn passes_same(&self, other: &Self) -> bool {
        let prompt = |one: &Self| one.append_system_prompt.clone().unwrap_or_default();
        self.env == other.env && self.wrap == other.wrap && prompt(self) == prompt(other)
    }
}

/// A conversation that is about to open.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub agent_id: String,
    pub provider: String,
    pub cwd: String,
    pub reason: OpenReason,
    pub purpose: Purpose,
    pub capabilities: Abilities,
    #[serde(flatten)]
    pub facts: Facts,
    #[serde(flatten)]
    pub extras: Extras,
}

/// Somebody who runs and wants to be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Giver {
    pub id: String,
    /// Another one each time that it starts.
    pub instance: String,
}

/// What the user wants to be done with tools for the agents of a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolRules {
    pub are_on: bool,
    pub disabled: Vec<String>,
    /// Names of the daemon's own tools, also of those that are off. Nobody else may use them.
    pub reserved: HashSet<String>,
}

/// Those who give something to agents.
pub trait Givers: Send + Sync {
    fn rules(&self, provider: &str) -> ToolRules;

    /// In the order in which they are asked.
    fn running(&self) -> Vec<Giver>;

    fn open<'a>(
        &'a self,
        giver: &'a Giver,
        request: &'a OpenRequest,
    ) -> BoxFuture<'a, Result<Extras, String>>;

    /// The agent does not use the tools of this one any more.
    fn detach(&self, giver: &Giver, agent: &str);

    fn detach_all(&self, agent: &str);

    /// Waits while some of them start again that no agent may open without. An error means that one of these is gone.
    fn needed(&self) -> BoxFuture<'_, Result<(), String>>;

    /// Waits while any of them start again.
    fn settled(&self) -> BoxFuture<'_, ()>;
}

/// A tool that an agent has, and who gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachedTool {
    pub giver: Giver,
    pub tool: GivenTool,
}

/// What the provider starts with, from all of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Together {
    pub env: Variables,
    pub instructions: Vec<String>,
    pub wrap: Option<Wrap>,
    pub tools: Vec<AttachedTool>,
    /// With who gave each.
    pub servers: BTreeMap<String, (String, ToolServer)>,
}

impl Together {
    /// Whether a conversation that opens with this is like one that opened with the other.
    fn is_like(&self, other: &Self) -> bool {
        let servers = |one: &Self| -> Vec<(String, ToolServer)> {
            let servers = one.servers.iter();
            let servers = servers.map(|(name, (_, server))| (name.clone(), server.clone()));
            servers.collect()
        };
        let tools = |one: &Self| -> Vec<(String, GivenTool)> {
            let tools = one.tools.iter();
            tools
                .map(|one| (one.giver.id.clone(), one.tool.clone()))
                .collect()
        };
        self.env == other.env
            && self.instructions == other.instructions
            && self.wrap == other.wrap
            && servers(self) == servers(other)
            && tools(self) == tools(other)
    }
}

/// What one of them got and gave.
#[derive(Debug, Clone)]
struct Gift {
    giver: Giver,
    input: Extras,
    output: Extras,
    tools: Vec<GivenTool>,
    /// Whether the giver still has its tools for this agent.
    is_attached: bool,
    /// It gave no answer or a tool that somebody else has. The next opening says so.
    failed: bool,
}

#[derive(Debug, Clone)]
struct Attachment {
    base: OpenRequest,
    /// What the conversation opened with.
    launched: Together,
    gifts: Vec<Gift>,
    is_stale: bool,
}

#[derive(Default)]
struct Known {
    open: HashMap<String, Attachment>,
    /// Openings whose provider has not started yet.
    pending: HashMap<String, Attachment>,
    lanes: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

/// Nobody gives anything.
struct Nobody;

impl Givers for Nobody {
    fn rules(&self, _: &str) -> ToolRules {
        ToolRules::default()
    }

    fn running(&self) -> Vec<Giver> {
        vec![]
    }

    fn open<'a>(
        &'a self,
        _: &'a Giver,
        request: &'a OpenRequest,
    ) -> BoxFuture<'a, Result<Extras, String>> {
        Box::pin(async { Ok(request.extras.clone()) })
    }

    fn detach(&self, _: &Giver, _: &str) {}

    fn detach_all(&self, _: &str) {}

    fn needed(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn settled(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Knows it for all agents.
#[derive(Default)]
pub struct Attachments {
    givers: OnceLock<Arc<dyn Givers>>,
    known: Mutex<Known>,
}

impl Attachments {
    /// Only the first ones count.
    pub fn give_with(&self, givers: Arc<dyn Givers>) {
        let _ = self.givers.set(givers);
    }

    fn givers(&self) -> &dyn Givers {
        self.givers.get().map_or(&Nobody, |givers| &**givers)
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Openings and refreshes of one agent wait for each other.
    fn lane(&self, agent: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut known = self.known();
        // Nobody waits for one that only this map has.
        known.lanes.retain(|_, lane| Arc::strong_count(lane) > 1);
        Arc::clone(known.lanes.entry(agent.to_owned()).or_default())
    }

    /// Asks everybody. The conversation that is open keeps what it has until [`Self::launched`].
    pub async fn open(&self, base: OpenRequest) -> Result<Together, String> {
        self.givers().needed().await?;
        let agent = base.agent_id.clone();
        let lane = self.lane(&agent);
        let _alone = lane.lock().await;
        self.givers().detach_all(&agent);
        if let Some(open) = self.known().open.get_mut(&agent) {
            for gift in &mut open.gifts {
                gift.is_attached = false;
            }
        }
        let opened = self.ask_all(&base).await;
        let (gifts, together) = opened.inspect_err(|_| self.givers().detach_all(&agent))?;
        if base.purpose == Purpose::Interactive {
            let attachment = Attachment {
                base,
                launched: together.clone(),
                gifts,
                is_stale: false,
            };
            self.known().pending.insert(agent, attachment);
        }
        Ok(together)
    }

    async fn ask_all(&self, base: &OpenRequest) -> Result<(Vec<Gift>, Together), String> {
        let mut gifts: Vec<Gift> = Vec::new();
        let mut extras = base.extras.passed_on();
        for giver in self.givers().running() {
            let id = &giver.id;
            let failed = |why: String| format!("Plugin {id} agent.open.before failed: {why}");
            let request = OpenRequest {
                extras: extras.clone(),
                ..base.clone()
            };
            let output = self.givers().open(&giver, &request).await.map_err(failed)?;
            for tool in &output.tools {
                let name = &tool.name;
                let has_it = |gift: &&Gift| gift.tools.iter().any(|other| other.name == *name);
                if let Some(owner) = gifts.iter().find(has_it) {
                    return Err(failed(format!(
                        "Agent tool {name} from plugin {id} collides with plugin {}",
                        owner.giver.id
                    )));
                }
            }
            extras = output.passed_on();
            gifts.push(Gift {
                giver,
                input: request.extras,
                tools: output.tools.clone(),
                output,
                is_attached: true,
                failed: false,
            });
        }
        let together = compose(&base.extras, &gifts)?;
        if base.purpose == Purpose::Interactive && base.capabilities.tools {
            self.check_names(&base.provider, &together)?;
        }
        Ok((gifts, together))
    }

    fn check_names(&self, provider: &str, together: &Together) -> Result<(), String> {
        let reserved = self.givers().rules(provider).reserved;
        let mut tools = together.tools.iter();
        match tools.find(|one| reserved.contains(&one.tool.name)) {
            Some(AttachedTool { giver, tool }) => Err(format!(
                "Agent tool {} from plugin {} collides with Paseo tool {}",
                tool.name, giver.id, tool.name
            )),
            None => Ok(()),
        }
    }

    /// What the open conversation started with, for one whose program ended.
    pub fn launched_with(&self, agent: &str) -> Option<Together> {
        let known = self.known();
        known.open.get(agent).map(|open| open.launched.clone())
    }

    /// The provider started with what the last opening got.
    pub fn launched(&self, agent: &str) {
        let mut known = self.known();
        if let Some(opened) = known.pending.remove(agent) {
            known.open.insert(agent.to_owned(), opened);
        }
    }

    /// It did not. A conversation that is still open keeps what it had.
    pub fn launch_failed(&self, agent: &str) {
        let was_pending = self.known().pending.remove(agent).is_some();
        if was_pending {
            self.givers().detach_all(agent);
        }
    }

    pub fn close(&self, agent: &str) {
        {
            let mut known = self.known();
            known.pending.remove(agent);
            known.open.remove(agent);
        }
        self.givers().detach_all(agent);
    }

    /// The agent's tools from those who run now.
    pub fn tools(&self, agent: &str) -> Vec<AttachedTool> {
        let running = self.givers().running();
        let known = self.known();
        let attachment = known.pending.get(agent).or_else(|| known.open.get(agent));
        let gifts = attachment.map_or(&[][..], |attachment| &attachment.gifts);
        let gifts = gifts
            .iter()
            .filter(|gift| gift.is_attached && running.contains(&gift.giver));
        gifts.flat_map(Gift::attached).collect()
    }

    /// Asks those again that changed since the conversation opened. Says whether it has to open again for the rest.
    /// `facts` are those of now.
    pub async fn refresh(
        &self,
        agent: &str,
        facts: impl AsyncFnOnce() -> Facts,
    ) -> Result<bool, String> {
        self.givers().settled().await;
        self.givers().needed().await?;
        let current = |known: &Known| match known.open.get(agent) {
            // An opening that is under way brings its own.
            Some(open) if !known.pending.contains_key(agent) => {
                match is_current(&open.gifts, &self.givers().running()) {
                    true => Err(open.is_stale),
                    false => Ok(open.clone()),
                }
            }
            _ => Err(false),
        };
        let looked = current(&self.known());
        if let Err(is_stale) = looked {
            return Ok(is_stale);
        }
        let lane = self.lane(agent);
        let _alone = lane.lock().await;
        let looked = current(&self.known());
        let before = match looked {
            Ok(before) => before,
            Err(is_stale) => return Ok(is_stale),
        };
        let (gifts, asked) = self.ask_changed(&before, facts).await;
        let is_stale = gifts.iter().any(|gift| gift.failed)
            || !compose(&before.base.extras, &gifts).is_ok_and(|now| now.is_like(&before.launched));
        let mut known = self.known();
        match known.open.get_mut(agent) {
            Some(open) => {
                (open.gifts, open.is_stale) = (gifts, is_stale);
                Ok(is_stale)
            }
            None => {
                // It closed in the meantime, before they attached their tools again.
                drop(known);
                for giver in asked {
                    self.givers().detach(&giver, agent);
                }
                Ok(false)
            }
        }
    }

    /// Goes through all as an opening would, but keeps the gifts that would be the same.
    async fn ask_changed(
        &self,
        before: &Attachment,
        facts: impl AsyncFnOnce() -> Facts,
    ) -> (Vec<Gift>, Vec<Giver>) {
        let mut facts = Some(facts);
        let mut now = None;
        let mut extras = before.base.extras.passed_on();
        let mut gifts: Vec<(Gift, bool)> = Vec::new();
        for giver in self.givers().running() {
            let known = before.gifts.iter().find(|gift| gift.giver.id == giver.id);
            let same = known.filter(|gift| {
                gift.is_attached && gift.giver == giver && gift.input.passes_same(&extras)
            });
            if let Some(same) = same {
                extras = same.output.passed_on();
                gifts.push((same.clone(), false));
                continue;
            }
            if let Some(facts) = facts.take() {
                now = Some(facts().await);
            }
            let request = OpenRequest {
                reason: OpenReason::Refresh,
                facts: now.clone().unwrap_or_default(),
                extras: extras.clone(),
                ..before.base.clone()
            };
            let answer = self.givers().open(&giver, &request).await;
            let failed = answer.is_err();
            let output = answer.unwrap_or_else(|error| {
                let (plugin, agent) = (&giver.id, &before.base.agent_id);
                tracing::warn!(pluginId = %plugin, agentId = %agent, %error, "Plugin session refresh failed");
                request.extras.clone()
            });
            extras = output.passed_on();
            let gift = Gift {
                giver,
                input: request.extras,
                tools: output.tools.clone(),
                output,
                is_attached: true,
                failed,
            };
            gifts.push((gift, true));
        }
        self.drop_taken_tools(before, &mut gifts);
        let asked = gifts.iter().filter(|(_, is_new)| *is_new);
        let asked = asked.map(|(gift, _)| gift.giver.clone()).collect();
        (gifts.into_iter().map(|(gift, _)| gift).collect(), asked)
    }

    /// Whoever was asked again and wants a name that somebody has keeps no tools. A name stays with the one that had it.
    fn drop_taken_tools(&self, before: &Attachment, gifts: &mut [(Gift, bool)]) {
        let mut taken = self.givers().rules(&before.base.provider).reserved;
        for (gift, _) in gifts.iter().filter(|(_, is_new)| !is_new) {
            taken.extend(gift.names());
        }
        for at in 0..gifts.len() {
            let (gift, is_new) = &gifts[at];
            if !is_new {
                continue;
            }
            let has = |gift: &Gift, name: &str| gift.tools.iter().any(|tool| tool.name == name);
            let is_of_another = |name: &str| {
                let owner = before.gifts.iter().find(|gift| has(gift, name));
                let owner = owner.filter(|owner| owner.giver.id != gift.giver.id);
                owner.is_some_and(|owner| {
                    let mut now = gifts.iter().map(|(gift, _)| gift);
                    now.any(|gift| gift.giver.id == owner.giver.id && has(gift, name))
                })
            };
            let conflict = gift
                .names()
                .find(|name| taken.contains(name) || is_of_another(name));
            let Some(tool) = conflict else {
                taken.extend(gift.names());
                continue;
            };
            let (plugin, agent) = (&gift.giver.id, &before.base.agent_id);
            tracing::warn!(pluginId = %plugin, agentId = %agent, tool, "Refreshed plugin tool collides with another agent tool");
            let gift = &mut gifts[at].0;
            gift.tools.clear();
            gift.failed = true;
        }
    }
}

impl Gift {
    fn names(&self) -> impl Iterator<Item = String> + '_ {
        self.tools.iter().map(|tool| tool.name.clone())
    }

    fn attached(&self) -> impl Iterator<Item = AttachedTool> + '_ {
        self.tools.iter().map(|tool| AttachedTool {
            giver: self.giver.clone(),
            tool: tool.clone(),
        })
    }
}

fn is_current(gifts: &[Gift], running: &[Giver]) -> bool {
    let known = gifts.iter().map(|gift| &gift.giver);
    known.eq(running) && gifts.iter().all(|gift| gift.is_attached)
}

/// What the provider starts with. Two of them must not give servers with the same name.
fn compose(base: &Extras, gifts: &[Gift]) -> Result<Together, String> {
    let last = gifts.last().map_or(base, |gift| &gift.output);
    let mut servers: BTreeMap<String, (String, ToolServer)> = BTreeMap::new();
    for gift in gifts {
        let id = &gift.giver.id;
        for (name, server) in &gift.output.mcp_servers {
            if let Some((owner, _)) = servers.get(name) {
                return Err(format!(
                    "Plugin {id} agent.open.before failed: MCP server {name} from plugin {id} collides with plugin {owner}"
                ));
            }
            servers.insert(name.clone(), (id.clone(), server.clone()));
        }
    }
    Ok(Together {
        env: last.env.clone(),
        instructions: last.append_system_prompt.clone().unwrap_or_default(),
        wrap: last.wrap.clone(),
        tools: gifts.iter().flat_map(Gift::attached).collect(),
        servers,
    })
}

pub(crate) mod launching;
#[cfg(test)]
mod tests;
