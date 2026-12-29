//! Which of the tools the user leaves on.

use serde_json::{Map, Value};

use super::browsing;

/// The tools that watch pull requests.
const WATCHES: [&str; 2] = ["subscribe_change_request", "unsubscribe_change_request"];

/// The tools for schedules and heartbeats.
const SCHEDULES: [&str; 11] = [
    "create_schedule",
    "create_heartbeat",
    "delete_heartbeat",
    "list_schedules",
    "inspect_schedule",
    "pause_schedule",
    "resume_schedule",
    "delete_schedule",
    "update_schedule",
    "schedule_logs",
    "run_schedule_once",
];

/// What the settings say about one caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    of_agents: bool,
    schedules: bool,
    watches: bool,
    pages: bool,
    /// Whether agents have tools of others, such as plugins.
    of_others: bool,
    without: Vec<String>,
}

/// The switches for all agents. All but one are on unless the user turned them off.
#[derive(Debug, Clone, Copy)]
pub struct Switches {
    /// Whether agents get the tools.
    pub are_on: bool,
    /// The tools that work on other agents, which are almost all there are.
    pub of_agents: bool,
    /// The tools for schedules and heartbeats.
    pub schedules: bool,
    /// The tools that watch pull requests.
    pub watches: bool,
    /// The tools that use web pages in an app. They are off unless the user turned them on.
    pub pages: bool,
    /// Whether the tools can be reached.
    pub are_served: bool,
}

impl Switches {
    pub fn read(settings: &Map<String, Value>) -> Self {
        let is = |path: &str| find(settings, path).and_then(Value::as_bool);
        let are_served = is("mcp/enabled") != Some(false);
        let older = are_served && is("mcp/injectIntoAgents") != Some(false);
        Self {
            are_on: is("tools/enabled").unwrap_or(older),
            of_agents: is("tools/groups/orchestration") != Some(false),
            schedules: is("tools/groups/schedules") != Some(false),
            watches: is("tools/groups/changeRequests") != Some(false),
            pages: is("tools/groups/browser").or(is("browserTools/enabled")) == Some(true),
            are_served,
        }
    }
}

impl Rules {
    /// For an agent of this provider. `None` is the user, who has the tools in any case. The switch
    /// for a kind of tools turns them off for everybody.
    pub fn read(settings: &Map<String, Value>, provider: Option<&str>) -> Self {
        let switches = Switches::read(settings);
        let Some(provider) = provider else {
            return Self {
                of_agents: switches.of_agents,
                schedules: switches.schedules,
                watches: switches.watches,
                // The user has no workspace that a tab could be in.
                pages: false,
                of_others: false,
                without: vec![],
            };
        };
        let providers = settings.get("providers");
        let own = providers.and_then(|all| all.get(provider)?.get("paseoTools"));
        let own = |name: &str| own.and_then(|own| own.get(name));
        let without = own("disabledTools").and_then(Value::as_array);
        let without = without.into_iter().flatten().filter_map(Value::as_str);
        let is_on = switches.are_on && own("enabled") != Some(&Value::Bool(false));
        Self {
            of_agents: is_on && switches.of_agents,
            schedules: is_on && switches.schedules,
            watches: is_on && switches.watches,
            pages: is_on && switches.pages,
            of_others: is_on,
            without: without.map(str::to_owned).collect(),
        }
    }

    /// Whether there is any tool at all.
    pub fn is_on(&self) -> bool {
        self.of_agents || self.schedules || self.watches || self.pages
    }

    /// Whether this agent gets tools, even if every kind of the daemon's own is off.
    pub fn are_for_agent(&self) -> bool {
        self.of_others
    }

    /// Those that the user turned off for this provider.
    pub fn without(&self) -> &[String] {
        &self.without
    }

    /// The same for a tool that is not the daemon's own.
    pub fn allow_other(&self, tool: &str) -> bool {
        self.of_others && !self.without.iter().any(|name| name == tool)
    }

    pub fn allow(&self, tool: &str) -> bool {
        let is_on = if WATCHES.contains(&tool) {
            self.watches
        } else if SCHEDULES.contains(&tool) {
            self.schedules
        } else if browsing::is_one(tool) {
            self.pages
        } else {
            self.of_agents
        };
        is_on && !self.without.iter().any(|name| name == tool)
    }
}

fn find<'a>(settings: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let (part, rest) = path.split_once('/')?;
    settings.get(part)?.pointer(&format!("/{rest}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_user_decides_which_tools_agents_have() {
        let read = |settings: Value, provider| Rules::read(settings.as_object().unwrap(), provider);
        let agent = Some("claude");
        assert!(read(json!({}), agent).allow("list_agents"));
        for off in [
            json!({ "mcp": { "injectIntoAgents": false } }),
            json!({ "tools": { "enabled": false }, "mcp": { "injectIntoAgents": true } }),
            json!({ "providers": { "claude": { "paseoTools": { "enabled": false } } } }),
        ] {
            assert!(!read(off.clone(), agent).is_on(), "{off}");
            assert!(read(off, None).is_on());
        }
        let on = json!({ "tools": { "enabled": true }, "mcp": { "injectIntoAgents": false } });
        assert!(read(on, agent).is_on());
        let without = |kind: &str| json!({ "tools": { "groups": { (kind): false } } });
        for caller in [agent, None] {
            let rules = read(without("orchestration"), caller);
            assert!(!rules.allow("list_agents") && rules.allow(WATCHES[0]) && rules.is_on());
            let rules = read(without("changeRequests"), caller);
            assert!(rules.allow("list_agents") && !rules.allow(WATCHES[0]));
            let rules = read(without("schedules"), caller);
            assert!(rules.allow("list_agents") && !rules.allow("create_schedule"));
            let kinds = ["orchestration", "schedules", "changeRequests"];
            let off: Map<_, _> = kinds
                .map(|kind| (kind.into(), false.into()))
                .into_iter()
                .collect();
            let all = json!({ "tools": { "groups": off } });
            assert!(!read(all, caller).is_on());
        }

        let on = json!({ "tools": { "groups": { "browser": true } } });
        let older = json!({ "browserTools": { "enabled": true } });
        for on in [on, older] {
            assert!(read(on.clone(), agent).allow("browser_click"));
            assert!(!read(on, None).allow("browser_click"));
        }
        let off = json!({
            "tools": { "groups": { "browser": false } }, "browserTools": { "enabled": true },
        });
        for off in [json!({}), off] {
            assert!(!read(off, agent).allow("browser_click"));
        }

        let some = json!({
            "providers": { "claude": { "paseoTools": { "disabledTools": ["kill_agent"] } } },
        });
        let rules = read(some.clone(), agent);
        assert!(rules.allow("list_agents") && !rules.allow("kill_agent"));
        assert!(read(some, Some("codex")).allow("kill_agent"));
    }
}
