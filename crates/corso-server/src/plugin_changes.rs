//! Lets plugins change what is about to be made: agents, worktrees, terminals, and the commands of projects.

use std::sync::Arc;

use corso_agents::Changing as ChangesAgents;
use corso_agents::agent_tools::{Rules, Switches, TOOLS};
use corso_agents::attachments::{Extras, Giver, Givers, OpenRequest, ToolRules};
use corso_core::agents::{Config, Plan};
use corso_core::git::WorktreeRequest;
use corso_git::{Changing as ChangesWorktrees, Fresh, Moment};
use corso_plugins::service::Plugins;
use corso_plugins::sessions::PluginId;
use corso_protocol::CreateAgentRequestMessageConfig;
use corso_system::preparing::{NewCommand, NewTerminal, Prepared, Preparing};
use futures_util::future::BoxFuture;
use indexmap::IndexMap;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::agent_requests::{options, tool_policy, tool_servers};
use corso_config::Settings;

const AGENT: &str = "agent.create.before";
const WORKTREE: &str = "worktree.create.before";
const WORKTREE_MADE: &str = "worktree.create.after";
/// The plugin of Paseo that copies ignored files. This daemon does it itself, but at the same place in the order.
const INCLUDES: &str = "worktree-include";

pub struct Changes(Arc<Plugins>, Arc<Settings>);

impl Changes {
    pub fn new(plugins: Arc<Plugins>, settings: Arc<Settings>) -> Self {
        Self(plugins, settings)
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        hook: &'static str,
        request: &impl Serialize,
    ) -> Result<T, String> {
        let request = serde_json::to_value(request).map_err(|error| error.to_string())?;
        let changed = self.0.before(hook, request).await?;
        serde_json::from_value(changed)
            .map_err(|error| format!("{hook} returned an invalid result ({error})"))
    }
}

impl Preparing for Changes {
    fn terminal(&self, new: NewTerminal) -> BoxFuture<'_, Result<Prepared, String>> {
        Box::pin(async move {
            const HOOK: &str = "terminal.create.before";
            match self.0.may_change(HOOK) {
                true => self.ask(HOOK, &new).await,
                false => Ok(new.env.into()),
            }
        })
    }

    fn command(&self, new: NewCommand) -> BoxFuture<'_, Result<Prepared, String>> {
        Box::pin(async move {
            const HOOK: &str = "command.run.before";
            match self.0.may_change(HOOK) {
                true => self.ask(HOOK, &new).await,
                false => Ok(new.env.into()),
            }
        })
    }
}

impl ChangesWorktrees for Changes {
    fn is_wanted(&self) -> bool {
        self.0.may_change(WORKTREE)
    }

    fn before(&self, request: WorktreeRequest) -> BoxFuture<'_, Result<WorktreeRequest, String>> {
        Box::pin(async move { self.ask(WORKTREE, &request).await })
    }

    fn after(&self, fresh: Fresh, moment: Moment) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let event = json!({ "worktree": {
                "path": fresh.path,
                "branch": fresh.branch,
                "sourceCheckout": fresh.source_checkout,
                "untrusted": fresh.is_untrusted,
            } });
            let fits = |id: &str| (id < INCLUDES) == (moment == Moment::BeforeIncludes);
            self.0.wait(WORKTREE_MADE, &event, fits).await
        })
    }
}

impl ChangesAgents for Changes {
    fn agent(&self, plan: Plan) -> BoxFuture<'_, Result<Plan, String>> {
        Box::pin(async move {
            if !self.0.may_change(AGENT) {
                return Ok(plan);
            }
            let changed = self.0.before(AGENT, describe(&plan)).await?;
            changed_plan(plan, changed)
                .map_err(|error| format!("{AGENT} returned an invalid result ({error})"))
        })
    }
}

impl Givers for Changes {
    fn rules(&self, provider: &str) -> ToolRules {
        let settings = self.1.chosen();
        let rules = Rules::read(&settings, Some(provider));
        ToolRules {
            are_on: rules.are_for_agent() && Switches::read(&settings).are_served,
            disabled: rules.without().to_vec(),
            reserved: TOOLS.iter().map(|tool| tool.name.clone()).collect(),
        }
    }

    fn running(&self) -> Vec<Giver> {
        let openers = self.0.openers().into_iter();
        let giver = |(id, start): (_, u64)| Giver {
            id: PluginId::to_string(&id),
            instance: start.to_string(),
        };
        openers.map(giver).collect()
    }

    fn open<'a>(
        &'a self,
        giver: &'a Giver,
        request: &'a OpenRequest,
    ) -> BoxFuture<'a, Result<Extras, String>> {
        Box::pin(async move {
            let request = serde_json::to_value(request).map_err(|error| error.to_string())?;
            let answer = self.0.before_open(&giver.id, start_of(giver), &request);
            serde_json::from_value(answer.await?)
                .map_err(|error| format!("agent.open.before returned an invalid result ({error})"))
        })
    }

    fn detach(&self, giver: &Giver, agent: &str) {
        let plugin = (&*giver.id, start_of(giver));
        self.0.detach_tools(Some(plugin), agent);
    }

    fn detach_all(&self, agent: &str) {
        self.0.detach_tools(None, agent);
    }

    fn needed(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(self.0.needed_run())
    }

    fn settled(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.0.restarts_are_done())
    }
}

/// The number that [`Givers::running`] made the name of. No start has the number 0.
pub fn start_of(giver: &Giver) -> u64 {
    giver.instance.parse().unwrap_or_default()
}

/// An agent in the form in which plugins see it.
fn describe(plan: &Plan) -> Value {
    let config = &plan.config;
    // Plugins for older versions of Paseo look for the options here.
    let copied = config.provider_options.as_ref();
    let copied = copied.filter(|options| !options.is_empty());
    let variables: Map<String, Value> = plan
        .variables
        .iter()
        .map(|(name, value)| (name.to_owned(), value.into()))
        .collect();
    let mut about = json!({
        "provider": plan.provider,
        "cwd": plan.cwd,
        "modeId": config.mode,
        "model": config.model,
        "thinkingOptionId": config.thinking,
        "featureValues": copied,
        "title": plan.title,
        "providerOptions": config.provider_options,
        "toolPolicy": config.tool_policy,
        "systemPrompt": config.instructions,
        "mcpServers": config.tool_servers,
    });
    if let Some(fields) = about.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    let mut agent = json!({
        "config": about,
        "metadata": plan.metadata,
        "workspaceId": plan.workspace_id,
    });
    if !variables.is_empty() {
        agent["env"] = variables.into();
    }
    agent
}

fn changed_plan(plan: Plan, mut changed: Value) -> serde_json::Result<Plan> {
    let config: CreateAgentRequestMessageConfig = serde_json::from_value(changed["config"].take())?;
    let env: Option<IndexMap<String, String>> = serde_json::from_value(changed["env"].take())?;
    let metadata: Map<String, Value> = serde_json::from_value(changed["metadata"].take())?;
    let before = plan.config.provider_options.as_ref();
    let before = before.filter(|options| !options.is_empty());
    let provider_options = match before {
        Some(before) => patched(before, config.feature_values, config.provider_options),
        None => options(config.feature_values, config.provider_options),
    };
    Ok(Plan {
        provider: config.provider,
        title: config.title.flatten(),
        metadata,
        variables: env.into_iter().flatten().collect(),
        config: Config {
            model: config.model,
            mode: config.mode_id,
            thinking: config.thinking_option_id,
            provider_options,
            instructions: config.system_prompt.filter(|text| !text.is_empty()),
            tool_servers: tool_servers(config.mcp_servers),
            tool_policy: config.tool_policy.and_then(tool_policy),
        },
        ..plan
    })
}

/// What a plugin did to the copy of the options counts too. `before` is that copy as the plugin got it.
fn patched(
    before: &Map<String, Value>,
    copy: Option<IndexMap<String, Value>>,
    own: Option<IndexMap<String, Value>>,
) -> Option<Map<String, Value>> {
    let copy = copy.unwrap_or_default();
    let mut options: Map<String, Value> = own.into_iter().flatten().collect();
    for name in before.keys().filter(|name| !copy.contains_key(*name)) {
        options.remove(name);
    }
    for (name, value) in copy {
        if before.get(&name) == Some(&value) {
            continue;
        }
        match value.is_null() {
            true => options.remove(&name),
            false => options.insert(name, value),
        };
    }
    Some(options)
}

#[cfg(test)]
mod tests {
    use corso_core::agents::Visibility;

    use super::*;

    fn plan() -> Plan {
        let options = json!({ "fast": true, "effort": "low" });
        Plan {
            id: "a".into(),
            provider: "claude".into(),
            cwd: "/a".into(),
            workspace_id: Some("w".into()),
            title: None,
            passing_title: Some("Hello".into()),
            labels: Map::new(),
            metadata: Map::new(),
            config: Config {
                model: Some("haiku".into()),
                provider_options: options.as_object().cloned(),
                ..Config::default()
            },
            variables: [("KEY".to_owned(), "1".to_owned())].into_iter().collect(),
            visibility: Visibility::Shown,
        }
    }

    #[test]
    fn plugins_see_an_agent_as_paseo_describes_it() {
        let options = json!({ "fast": true, "effort": "low" });
        let expected = json!({
            "config": {
                "provider": "claude", "cwd": "/a", "model": "haiku",
                "featureValues": options, "providerOptions": options,
            },
            "env": { "KEY": "1" }, "metadata": {}, "workspaceId": "w",
        });
        assert_eq!(describe(&plan()), expected);
        let same = changed_plan(plan(), expected).unwrap();
        assert_eq!(same.config, plan().config);
        assert_eq!(same.variables, plan().variables);
        assert_eq!(same.passing_title.as_deref(), Some("Hello"));
    }

    #[test]
    fn changes_of_the_old_and_the_new_options_count() {
        let changed = |change: &dyn Fn(&mut Value)| {
            let mut agent = describe(&plan());
            change(&mut agent["config"]);
            let changed = changed_plan(plan(), agent).unwrap();
            Value::from(changed.config.provider_options.unwrap())
        };
        let old = changed(&|config| config["featureValues"]["fast"] = false.into());
        assert_eq!(old, json!({ "fast": false, "effort": "low" }));
        let new = changed(&|config| config["providerOptions"]["effort"] = "high".into());
        assert_eq!(new, json!({ "fast": true, "effort": "high" }));
        let gone = changed(&|config| {
            config.as_object_mut().unwrap().remove("featureValues");
        });
        assert_eq!(gone, json!({}));
    }
}
