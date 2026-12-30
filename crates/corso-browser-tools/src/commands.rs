//! The commands, as an agent's tool names them.

use corso_protocol::{
    BrowserAutomationCommand as Command, BrowserHostRegisterRequestSupportedCommandsItem,
};
use serde::Deserialize;
use serde::de::IntoDeserializer;
use serde::de::value::{Error, StrDeserializer};
use serde_json::{Map, Value, json};

/// The name of a command that an app can say it supports.
pub type CommandName = BrowserHostRegisterRequestSupportedCommandsItem;

/// The arguments do not fit the tool, although its schema let them through.
pub type Unreadable = serde_json::Error;

/// `None` for the name of a command that this version does not have.
pub fn known(name: &str) -> Option<CommandName> {
    let name: StrDeserializer<Error> = name.into_deserializer();
    CommandName::deserialize(name).ok()
}

/// The command of a tool such as `browser_click`, without the tool's `browser_`. What the agent left out
/// is filled in, because apps count on it. Fields that no command has are left behind.
pub fn read(name: &str, mut given: Map<String, Value>) -> Result<Command, Unreadable> {
    let usual = match name {
        "click" => json!({ "button": "left", "doubleClick": false, "modifiers": [] }),
        "screenshot" => json!({ "fullPage": false }),
        "logs" => json!({ "maxEntries": 50 }),
        _ => json!({}),
    };
    for (field, value) in usual.as_object().into_iter().flatten() {
        given.entry(field).or_insert_with(|| value.clone());
    }
    serde_json::from_value(json!({ "command": name, "args": given }))
}
