//! The rows for what Codex types into a command that runs.

use std::collections::{HashMap, HashSet};

use corso_core::timeline::{Item, ToolCall, ToolStatus};
use serde_json::{Value, json};

use super::conversation::text;
use super::items::without_shell;

/// What Codex typed in one conversation.
#[derive(Default)]
pub struct Typing {
    /// The command of each process.
    commands: HashMap<String, String>,
    /// What was typed before the command was known, by its process.
    unnamed: HashMap<String, Vec<Typed>>,
    /// As in Paseo, the same text for the same process is shown only once.
    seen: HashSet<(String, String)>,
}

struct Typed {
    call: String,
    text: Option<String>,
}

impl Typing {
    /// Notes that a command runs. Gives the rows that can name it now.
    pub fn starts(&mut self, item: &Value) -> Vec<Item> {
        let (Some(process), Some(command)) = (text(&item["processId"]), item["command"].as_str())
        else {
            return vec![];
        };
        let command = without_shell(command).to_owned();
        if item["type"] != "commandExecution" || command.is_empty() {
            return vec![];
        }
        let unnamed = self.unnamed.remove(&process).into_iter().flatten();
        let rows = unnamed.map(|typed| typed.row(Some(&process), Some(&command)));
        let rows = rows.collect();
        self.commands.insert(process, command);
        rows
    }

    /// Codex typed something. `None` if that is known.
    pub fn typed(&mut self, params: &Value) -> Option<Item> {
        let process = match &params["processId"] {
            Value::Number(process) => Some(process.to_string()),
            process => text(process),
        };
        let written = params["stdin"].as_str();
        let key = (
            process.clone().unwrap_or_default(),
            written.unwrap_or_default().to_owned(),
        );
        if !self.seen.insert(key) {
            return None;
        }
        let call = match &process {
            Some(process) => format!("terminal-session-{process}"),
            None => text(&params["itemId"]).unwrap_or_else(|| "terminal-interaction".into()),
        };
        let typed = Typed {
            // Every one that was seen has a number of its own.
            call: format!("{call}-{}", self.seen.len()),
            text: written.map(str::to_owned),
        };
        let command = process.as_ref().and_then(|id| self.commands.get(id));
        let row = typed.row(process.as_deref(), command.map(String::as_str));
        if let Some(process) = process.filter(|_| command.is_none()) {
            self.unnamed.entry(process).or_default().push(typed);
        }
        Some(row)
    }
}

impl Typed {
    fn row(&self, process: Option<&str>, command: Option<&str>) -> Item {
        let mut detail = json!({ "type": "plain_text", "icon": "square_terminal" });
        if let Some(command) = command {
            detail["label"] = command.into();
        }
        if let Some(text) = &self.text {
            detail["text"] = text.as_str().into();
        }
        let metadata = process.map(|process| json!({ "processId": process }));
        Item::from(ToolCall {
            call_id: self.call.clone(),
            agent_message: None,
            name: "terminal".into(),
            mcp: None,
            status: ToolStatus::Completed,
            error: None,
            detail,
            metadata: metadata.and_then(|metadata| metadata.as_object().cloned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(item: Item) -> (String, Value) {
        match item {
            Item::ToolCall(call) => (call.call_id.clone(), call.detail.clone()),
            _ => panic!("not a call"),
        }
    }

    #[test]
    fn a_command_gets_its_name_once_it_is_known() {
        let mut typing = Typing::default();
        let early = typing.typed(&json!({ "processId": 7, "stdin": "a" }));
        let (id, detail) = call(early.unwrap());
        assert_eq!(id, "terminal-session-7-1");
        assert_eq!(detail.get("label"), None);
        let item = json!({
            "type": "commandExecution", "id": "c", "processId": "7", "command": "sh -c 'cat'",
        });
        let mut named = typing.starts(&item);
        let (id, detail) = call(named.remove(0));
        assert_eq!(
            (&*id, &detail["label"]),
            ("terminal-session-7-1", &"cat".into())
        );
        assert!(typing.starts(&item).is_empty());

        assert!(
            typing
                .typed(&json!({ "processId": "7", "stdin": "a" }))
                .is_none()
        );
        let (id, detail) = call(
            typing
                .typed(&json!({ "processId": "7", "stdin": "" }))
                .unwrap(),
        );
        assert_eq!(
            (&*id, &detail["label"]),
            ("terminal-session-7-2", &"cat".into())
        );
        let (id, _) = call(typing.typed(&json!({ "itemId": "c" })).unwrap());
        assert_eq!(id, "c-3");
    }
}
