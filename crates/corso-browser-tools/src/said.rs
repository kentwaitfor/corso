//! What an agent reads about its command, in Paseo's words.

use std::sync::Arc;

use corso_protocol::{
    BrowserAutomationDialogEvent as Dialog, BrowserAutomationErrorCode as KnownCode,
    BrowserAutomationResult as Outcome, Number,
};
use serde_json::{Value, json};

use crate::answers::{Answer, Code, Done, Fault, OwnCode, Target};
use crate::broker::{Broker, Caller};

/// An answer as the agent gets it.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub text: String,
    /// A picture in PNG, as Base64.
    pub picture: Option<String>,
    /// The same for programs, without the picture.
    pub facts: Value,
}

const NO_WORKSPACE: &str = "This browser tool needs a workspace. Start the agent from a Paseo workspace before calling browser_new_tab or browser_list_tabs.";

/// The apps that are connected.
pub fn hosts(broker: &Broker) -> Told {
    let hosts = broker.hosts();
    let lines = hosts.iter().map(line);
    let lines: Vec<_> = ["Connected browser hosts".to_owned()]
        .into_iter()
        .chain(lines)
        .collect();
    Told {
        text: match hosts.is_empty() {
            true => "No browser hosts are connected.".into(),
            false => lines.join("\n"),
        },
        picture: None,
        facts: json!({ "browserHosts": hosts }),
    }
}

/// The agent is in no workspace, so it has no tabs.
pub fn no_workspace(caller: &Caller) -> Told {
    let fault = Fault::new(KnownCode::BrowserDenied, NO_WORKSPACE);
    tell(fault.into(), caller, None)
}

/// `tab` is the one that the agent named.
pub fn tell(answer: Answer, caller: &Caller, tab: Option<&str>) -> Told {
    let mut context = json!({});
    let known = [
        ("agentId", caller.agent.as_deref()),
        ("cwd", caller.cwd.as_deref()),
        ("workspaceId", caller.workspace.as_deref()),
        ("browserId", tab),
    ];
    for (name, value) in known {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            context[name] = value.into();
        }
    }
    let (text, picture, mut facts, dialogs) = match answer {
        Answer::Done { result, dialogs } => {
            let text = success(&result);
            let (result, picture) = split(result);
            (
                text,
                picture,
                json!({ "ok": true, "result": result }),
                dialogs,
            )
        }
        Answer::Failed { fault, dialogs } => {
            let facts = json!({ "ok": false, "error": fault });
            (failure(&fault), None, facts, dialogs)
        }
    };
    // Paseo does not mention them if there are no tabs.
    let is_empty_list = facts["result"]["tabs"]
        .as_array()
        .is_some_and(Vec::is_empty);
    let shown = dialogs.as_deref().filter(|_| !is_empty_list);
    let text = text + &about(shown.unwrap_or_default());
    if let Some(dialogs) = dialogs {
        facts["dialogs"] = json!(dialogs);
    }
    facts["context"] = context;
    Told {
        text,
        picture,
        facts,
    }
}

/// Takes the picture out of a result.
fn split(result: Done) -> (Value, Option<String>) {
    match result {
        Done::NewTab(tab, at) => {
            let mut tab = json!(tab);
            tab["browserHost"] = json!(at);
            (tab, None)
        }
        Done::Tabs(tabs) => {
            let tabs = tabs.into_iter().map(|(tab, at)| {
                let mut tab = json!(tab);
                tab["browserHost"] = json!(at);
                tab
            });
            let tabs: Vec<_> = tabs.collect();
            (json!({ "command": "list_tabs", "tabs": tabs }), None)
        }
        Done::Other(Outcome::Screenshot(mut shot)) => {
            let picture = std::mem::take(&mut shot.data_base64);
            let mut shot = json!(shot);
            if let Some(shot) = shot.as_object_mut() {
                shot.remove("dataBase64");
            }
            (shot, Some(picture))
        }
        Done::Other(other) => (json!(other), None),
    }
}

fn line(host: &Arc<Target>) -> String {
    let Target {
        browser_host_id: id,
        label,
        can_open_tabs,
    } = &**host;
    let more = if *can_open_tabs {
        ""
    } else {
        " (cannot open tabs)"
    };
    format!("- {label} ({id}){more}")
}

fn failure(fault: &Fault) -> String {
    match fault.code {
        Code::Known(KnownCode::BrowserDisabled) => {
            "Browser tools are disabled. Enable browser tools on the host, then try again.".into()
        }
        Code::Known(KnownCode::BrowserStaleRef) => {
            "That browser element reference is stale. Take a new browser snapshot and try again."
                .into()
        }
        Code::Own(OwnCode::HostAmbiguous) => {
            let mut lines = vec![fault.message.to_string()];
            lines.extend(fault.browser_hosts.iter().flatten().map(line));
            lines.join("\n")
        }
        Code::Known(_) => fault.message.to_string(),
    }
}

/// The questions of the page that the app answered by itself.
fn about(dialogs: &[Dialog]) -> String {
    if dialogs.is_empty() {
        return String::new();
    }
    let all: Vec<_> = dialogs
        .iter()
        .map(|dialog| {
            let (action, kind) = (json!(dialog.action), json!(dialog.r#type));
            let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            format!(
                "{} {} {}",
                word(&action),
                word(&kind),
                quoted(&dialog.message)
            )
        })
        .collect();
    let s = plural(dialogs.len());
    format!("\nHandled browser dialog{s}: {}.", all.join("; "))
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// As JavaScript writes it, at least in the sizes of a page.
fn number(number: &Number) -> String {
    json!(number).to_string()
}

fn or_untitled(title: &str) -> &str {
    if title.is_empty() { "Untitled" } else { title }
}

fn success(result: &Done) -> String {
    let result = match result {
        Done::Tabs(tabs) if tabs.is_empty() => {
            return "No Paseo browser tabs are open. Call browser_new_tab to create one.".into();
        }
        Done::Tabs(tabs) => {
            let count = tabs.len();
            let first = format!(
                "Found {count} Paseo browser tab{}. Use these browserId values for tab-scoped browser tools.",
                plural(count)
            );
            let lines = tabs.iter().map(|(tab, at)| {
                let active = if tab.is_active == Some(true) {
                    " active"
                } else {
                    ""
                };
                format!(
                    "- browserId={}{active} title={} url={} host={}",
                    tab.browser_id,
                    quoted(or_untitled(&tab.title)),
                    tab.url,
                    quoted(&at.label)
                )
            });
            return [first]
                .into_iter()
                .chain(lines)
                .collect::<Vec<_>>()
                .join("\n");
        }
        Done::NewTab(tab, at) => {
            return format!(
                "Created browser tab browserId={} url={} on {}. Use this browserId for tab-scoped browser tools.",
                tab.browser_id, tab.url, at.label
            );
        }
        Done::Other(result) => result,
    };
    match result {
        Outcome::Select(it) => format!("Selected {} in browser element {}.", it.value, it.r#ref),
        Outcome::Hover(it) => format!("Hovered browser element {}.", it.r#ref),
        Outcome::Drag(it) => format!(
            "Dragged browser element {} to {}.",
            it.source_ref, it.target_ref
        ),
        Outcome::Scroll(it) => {
            let by = format!("by {}, {}.", number(&it.delta_x), number(&it.delta_y));
            match &it.r#ref {
                Some(element) => format!("Scrolled browser element {element} {by}"),
                None => format!("Scrolled browser {by}"),
            }
        }
        Outcome::Resize(it) => {
            format!("Resized browser viewport to {}x{}.", it.width, it.height)
        }
        Outcome::CloseTab(it) => format!("Closed browser tab {}.", it.browser_id),
        Outcome::Click(it) => format!("Clicked browser element {}.", it.r#ref),
        Outcome::Fill(it) => format!("Filled browser element {}.", it.r#ref),
        Outcome::Evaluate(it) => {
            let more = if it.truncated {
                "\nResult was truncated."
            } else {
                ""
            };
            format!("Browser evaluate returned:\n{}{more}", it.result_json)
        }
        Outcome::Logs(it) => {
            let (console, network) = (it.console.len(), it.network.len());
            let entries = if network == 1 { "entry" } else { "entries" };
            format!(
                "Read {console} console log{} and {network} network {entries}.",
                plural(console)
            )
        }
        Outcome::Type(it) => match &it.r#ref {
            Some(element) => format!("Typed into browser element {element}."),
            None => "Typed into the focused browser element.".into(),
        },
        Outcome::Keypress(it) => match &it.r#ref {
            Some(element) => format!("Pressed {} on browser element {element}.", it.key),
            None => format!("Pressed {} in the browser.", it.key),
        },
        Outcome::Navigate(it) => format!("Navigated browser to {}.", it.url),
        Outcome::Screenshot(it) => {
            format!("Captured browser screenshot ({}x{}).", it.width, it.height)
        }
        Outcome::Upload(it) => {
            let count = it.file_paths.len();
            format!(
                "Uploaded {count} file{} to browser element {}.",
                plural(count),
                it.r#ref
            )
        }
        Outcome::Snapshot(it) => {
            let (nodes, refs) = (it.stats.node_count, it.stats.ref_count);
            let s = |count: i64| if count == 1 { "" } else { "s" };
            format!(
                "Snapshot captured {nodes} node{} with {refs} ref{}.\nTitle: {}\nURL: {}\n\n{}",
                s(nodes),
                s(refs),
                or_untitled(&it.title),
                it.url,
                it.snapshot
            )
        }
        Outcome::Wait(it) => {
            let matched = json!(it.matched);
            let matched = matched.as_str().unwrap_or_default();
            format!("Browser wait matched {matched}.")
        }
        Outcome::Back(_)
        | Outcome::Forward(_)
        | Outcome::Reload(_)
        // These two are above.
        | Outcome::ListTabs(_)
        | Outcome::NewTab(_) => format!("Browser {} complete.", result.tag()),
    }
}
