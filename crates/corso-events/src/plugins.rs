//! What happens in plugins.

use corso_protocol::PluginNotificationOpenTargetOption;
use indexmap::IndexMap;
use serde_json::Value;

/// Something that a plugin wants the user to know.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginNotice {
    /// The name of the plugin.
    pub plugin: String,
    /// The name of the notice.
    pub id: String,
    pub title: String,
    pub body: String,
    /// What a click on it opens.
    pub open: Option<PluginNotificationOpenTargetOption>,
    /// For the part of the plugin that runs in the client.
    pub data: Option<IndexMap<String, Value>>,
}

impl PluginNotice {
    /// The agent that it is about.
    pub fn agent(&self) -> Option<&str> {
        match &self.open {
            Some(PluginNotificationOpenTargetOption::Agent(agent)) => Some(&agent.agent_id),
            _ => None,
        }
    }
}
