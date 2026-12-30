//! Others can change an agent before its first conversation begins.

use std::sync::{Arc, OnceLock};

use corso_core::agents::{Agent, Plan, Visibility};
use futures_util::future::BoxFuture;

use crate::catalogs::Catalogs;
use crate::{AgentError, modernize};

/// Is asked about new agents. An error says why there must not be one.
pub trait Changing: Send + Sync {
    fn agent(&self, plan: Plan) -> BoxFuture<'_, Result<Plan, String>>;
}

/// All agents of a daemon share it.
#[derive(Clone, Default)]
pub(crate) struct Changer(Arc<OnceLock<Arc<dyn Changing>>>);

impl Changer {
    pub(crate) fn set(&self, changing: Arc<dyn Changing>) {
        // Only the first one counts.
        let _ = self.0.set(changing);
    }

    /// The plan after others had their say.
    pub(crate) async fn change(
        &self,
        catalogs: &Catalogs,
        mut plan: Plan,
    ) -> Result<Plan, AgentError> {
        let changing = self.0.get();
        let Some(changing) = changing.filter(|_| plan.visibility != Visibility::Internal) else {
            return Ok(plan);
        };
        // They see only the words of this version.
        if let Some(provider) = catalogs.provider(&plan.provider) {
            modernize(&*provider, &mut plan.config);
        }
        changing.agent(plan).await.map_err(AgentError::Refused)
    }

    /// The same for an agent that never had a conversation. Changes the agent, and returns the title for its provider.
    pub(crate) async fn change_again(
        &self,
        catalogs: &Catalogs,
        agent: &mut Agent,
    ) -> Result<Option<String>, AgentError> {
        let title = agent.title_to_open().map(str::to_owned);
        let plan = Plan {
            id: agent.id.clone(),
            provider: agent.provider.clone(),
            cwd: agent.cwd.clone(),
            workspace_id: agent.workspace_id.clone(),
            title: title.clone(),
            passing_title: None,
            labels: agent.labels.clone(),
            metadata: agent.metadata.clone(),
            config: agent.config.clone(),
            variables: agent.variables.clone(),
            visibility: agent.visibility,
        };
        let plan = self.change(catalogs, plan).await?;
        if plan.title != title {
            agent.title.clone_from(&plan.title);
        }
        agent.provider = plan.provider;
        agent.metadata = plan.metadata;
        agent.config = plan.config;
        agent.variables = plan.variables;
        Ok(plan.title)
    }
}
