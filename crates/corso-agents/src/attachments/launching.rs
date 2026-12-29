//! How what others give gets to the provider.

use corso_core::agents::{Agent, Plan, Visibility};
use corso_providers::{Opened, Opening, Provider, TOOL_SERVER};

use super::{Abilities, Attachments, Extras, Facts, OpenReason, OpenRequest, Purpose, Together};
use crate::AgentError;

/// Whose conversation opens, and why.
pub(crate) struct Occasion<'a> {
    pub provider: &'a dyn Provider,
    /// The provider's name in the settings.
    pub name: &'a str,
    pub reason: OpenReason,
    pub facts: Facts,
    /// The agent works for the daemon itself.
    pub is_internal: bool,
}

impl From<&Agent> for Facts {
    fn from(agent: &Agent) -> Self {
        let title = agent.title.as_deref().or_else(|| agent.title_to_open());
        Self {
            workspace_id: agent.workspace_id.clone(),
            title: title.map(str::to_owned),
            background: agent.visibility == Visibility::Background,
            labels: agent.labels.clone(),
            metadata: agent.metadata.clone(),
        }
    }
}

impl From<&Plan> for Facts {
    fn from(plan: &Plan) -> Self {
        Self {
            workspace_id: plan.workspace_id.clone(),
            title: plan.title.clone(),
            background: plan.visibility == Visibility::Background,
            labels: plan.labels.clone(),
            metadata: plan.metadata.clone(),
        }
    }
}

impl Attachments {
    /// Asks everybody about this opening. What they give counts once [`Self::launch`] worked.
    pub(crate) async fn prepare(
        &self,
        occasion: Occasion<'_>,
        opening: Opening,
    ) -> Result<Opening, AgentError> {
        let Occasion {
            provider,
            name,
            reason,
            facts,
            is_internal,
        } = occasion;
        let rules = self.givers().rules(name);
        let variables = opening.variables.iter();
        let variables = variables.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let request = OpenRequest {
            agent_id: opening.agent.clone(),
            provider: name.to_owned(),
            cwd: opening.cwd.clone(),
            reason,
            purpose: Purpose::Interactive,
            capabilities: Abilities {
                tools: rules.are_on && !is_internal && provider.takes_tool_servers(),
                disabled_tools: rules.disabled,
                append_system_prompt: provider.takes_instructions(),
                mcp_servers: provider.takes_tool_servers(),
            },
            facts,
            extras: Extras {
                env: variables.collect(),
                ..Extras::default()
            },
        };
        let agent = opening.agent.clone();
        let together = self.open(request).await.map_err(AgentError::Refused)?;
        let fits = match &together.wrap {
            Some(_) if !provider.takes_wrap() => Err(AgentError::NoWrap(name.to_owned())),
            _ => with(opening, together).map_err(AgentError::Refused),
        };
        fits.inspect_err(|_| self.launch_failed(&agent))
    }

    /// The same as the last time, for a conversation whose program ended.
    pub(crate) fn prepare_again(&self, opening: Opening) -> Result<Opening, AgentError> {
        match self.launched_with(&opening.agent) {
            Some(together) => with(opening, together).map_err(AgentError::Refused),
            None => Ok(opening),
        }
    }

    /// Opens what [`Self::prepare`] made.
    pub(crate) async fn launch(
        &self,
        provider: &dyn Provider,
        opening: Opening,
    ) -> Result<Opened, AgentError> {
        let agent = opening.agent.clone();
        match provider.open(opening).await {
            Ok(opened) => {
                self.launched(&agent);
                Ok(opened)
            }
            Err(error) => {
                self.launch_failed(&agent);
                Err(error.into())
            }
        }
    }
}

fn with(mut opening: Opening, together: Together) -> Result<Opening, String> {
    opening.variables = together.env.into_iter().collect();
    opening.added_instructions = together.instructions;
    opening.wrap = together.wrap;
    if together.servers.is_empty() {
        return Ok(opening);
    }
    let servers = opening.config.tool_servers.get_or_insert_default();
    for (name, (owner, server)) in together.servers {
        let other = match servers.contains_key(&name) {
            true => Some("agent saved configuration"),
            false => (name == TOOL_SERVER).then_some("Paseo internal MCP server"),
        };
        if let Some(other) = other {
            return Err(format!(
                "MCP server '{name}' from plugin {owner} collides with {other}"
            ));
        }
        servers.insert(name, server);
    }
    Ok(opening)
}
