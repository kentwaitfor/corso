//! What a plugin puts in the conversation of an agent. Only a screen of the same plugin can draw it.

use corso_core::timeline::Item;
use serde_json::{Map, Value, json};

use crate::sessions::PluginId;

const LARGEST: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotAnItem {
    #[error(
        "Plugin timeline item kind must start with a lowercase letter and contain only lowercase letters, digits, and dashes: {}",
        json!(.0)
    )]
    Kind(String),
    #[error("Plugin timeline item data exceeds {LARGEST} bytes")]
    TooLarge,
}

/// An item that a plugin may add. A later one with the same id takes its place.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginItem(Map<String, Value>);

impl PluginItem {
    pub fn new(
        plugin: &PluginId,
        id: String,
        kind: String,
        version: i64,
        data: Value,
    ) -> Result<Self, NotAnItem> {
        // Screens register what they can draw under names that follow the rule for plugins.
        if !PluginId::new(&*kind).is_valid() {
            return Err(NotAnItem::Kind(kind));
        }
        if data.to_string().len() > LARGEST {
            return Err(NotAnItem::TooLarge);
        }
        let fields = [
            ("type", "plugin".into()),
            ("id", id.into()),
            ("kind", kind.into()),
            ("version", version.into()),
            ("data", data),
            ("pluginId", plugin.as_str().into()),
        ];
        let fields = fields.map(|(name, value)| (name.to_owned(), value));
        Ok(Self(fields.into_iter().collect()))
    }
}

impl From<PluginItem> for Item {
    fn from(item: PluginItem) -> Self {
        Self::Other(item.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, data: Value) -> Result<PluginItem, NotAnItem> {
        PluginItem::new(&PluginId::new("p"), "1".into(), kind.into(), 2, data)
    }

    #[test]
    fn the_daemon_says_which_plugin_an_item_is_from() {
        let item = Item::from(item("review", json!({ "a": 1 })).unwrap());
        assert_eq!(
            json!(item),
            json!({
                "type": "plugin", "id": "1", "pluginId": "p", "kind": "review", "version": 2,
                "data": { "a": 1 },
            })
        );
    }

    #[test]
    fn a_kind_is_named_like_a_plugin() {
        for kind in ["", "Review", "1st", "a_b"] {
            assert_eq!(item(kind, json!({})), Err(NotAnItem::Kind(kind.into())));
        }
        let error = item("A\"", json!({})).unwrap_err().to_string();
        assert!(error.ends_with(r#"digits, and dashes: "A\"""#), "{error}");
    }

    #[test]
    fn the_size_counts_bytes_with_the_marks_around_the_text() {
        assert!(item("k", json!("x".repeat(LARGEST - 2))).is_ok());
        let larger = item("k", json!("x".repeat(LARGEST - 1))).unwrap_err();
        assert_eq!(
            larger.to_string(),
            "Plugin timeline item data exceeds 65536 bytes"
        );
        assert!(item("k", json!("é".repeat(LARGEST / 2))).is_err());
    }
}
