//! The tools that plugins give to agents.

use corso_agents::agent_tools::{OtherAnswer, Rules, Tool};
use corso_agents::attachments::AttachedTool;
use corso_core::agents::Status;
use corso_plugins::service::ToolAnswer;
use serde_json::{Map, Value};
use tokio::sync::watch;

use super::Daemon;
use super::plugin_changes::start_of;
use super::plugin_hooks::describe_agent;

/// What one request of an agent can use.
pub struct Given {
    tools: Vec<Tool>,
    /// The plugin of each.
    plugins: Vec<String>,
    /// Its sender is dropped once nobody waits for the answer any more.
    stays: watch::Receiver<()>,
}

impl Given {
    pub fn new(given: Vec<AttachedTool>, rules: &Rules, stays: watch::Receiver<()>) -> Self {
        let given = given.into_iter();
        let given = given.filter(|one| rules.allow_other(&one.tool.name));
        let (tools, plugins) = given.map(|one| (described(one.tool), one.giver.id)).unzip();
        Self {
            tools,
            plugins,
            stays,
        }
    }

    pub fn tools(&self) -> &[Tool] {
        &self.tools
    }

    /// The plugin may have started again since the agent heard of the tool, so it is looked up once more.
    pub async fn call(
        &self,
        daemon: &Daemon,
        agent: &str,
        tool: &str,
        input: Map<String, Value>,
    ) -> OtherAnswer {
        let known = self.tools.iter().position(|known| known.name == tool);
        let plugin = known.map(|at| &self.plugins[at]);
        let mut stays = self.stays.clone();
        let gone = async { while stays.changed().await.is_ok() {} };
        let answer = async {
            let live = daemon.agents.get(agent).await;
            let live = live.ok().filter(|agent| agent.status() != Status::Closed);
            let Some(live) = live else {
                return ToolAnswer::failed(format!("Agent is not live: {agent}"));
            };
            let given = daemon.agents.given_tools(agent).await;
            let found = given
                .into_iter()
                .find(|one| Some(&one.giver.id) == plugin && one.tool.name == tool);
            let Some(found) = found else {
                return ToolAnswer::failed(format!("Plugin tool is not available: {tool}"));
            };
            let (plugin, start) = (&found.giver.id, start_of(&found.giver));
            let agent = describe_agent(&live);
            daemon
                .plugins
                .call_tool(plugin, start, agent, tool, input.into())
                .await
        };
        let answer = tokio::select! {
            answer = answer => answer,
            () = gone => ToolAnswer::failed("Nobody waits for the answer any more".into()),
        };
        OtherAnswer {
            text: answer.text,
            facts: answer.structured_content,
            is_error: answer.is_error,
        }
    }
}

fn described(tool: corso_agents::attachments::GivenTool) -> Tool {
    Tool {
        name: tool.name,
        title: tool.title,
        description: tool.description,
        input: tool.input_schema,
    }
}
