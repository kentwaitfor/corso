//! The apps that let agents use their web pages, and the tools with which agents do that.

use std::collections::HashSet;

use corso_agents::agent_tools::{Found, Said};
use corso_browser_tools::{
    Browser, Caller, CommandName, Task, Told, known, no_workspace, read, tell,
};
use corso_protocol::{
    BrowserAutomationHostCapability, BrowserHostRegisterRequest, BrowserHostRegisterResponse,
    BrowserHostRegisterResponsePayload, DaemonPermission as Permission, SessionOutboundMessage,
};
use serde_json::{Map, Value};
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::Daemon;
use super::outbox::Outbox;
use super::tool_requests::Tools;

/// How much longer the daemon waits than the app does.
const MARGIN: Duration = Duration::from_secs(1);

/// What a client says about its web pages.
struct Offer {
    kind: String,
    label: Option<String>,
    instance: Option<String>,
    commands: HashSet<CommandName>,
}

pub fn register(
    daemon: &Daemon,
    request: BrowserHostRegisterRequest,
    outbox: &Outbox,
) -> SessionOutboundMessage {
    let offer = Offer {
        kind: request.host_kind,
        label: request.label,
        instance: request.instance_id,
        commands: request.supported_commands.into_iter().collect(),
    };
    SessionOutboundMessage::BrowserHostRegisterResponse(Box::new(BrowserHostRegisterResponse {
        r#type: Default::default(),
        payload: BrowserHostRegisterResponsePayload {
            request_id: request.request_id,
            subscription_id: take(daemon, offer, outbox),
        },
    }))
}

/// Clients from before version 0.8 offer their pages when they connect, and get no answer to that.
pub fn register_old(daemon: &Daemon, offer: &BrowserAutomationHostCapability, outbox: &Outbox) {
    let commands = offer.supported_commands.iter();
    let commands: HashSet<_> = commands.filter_map(|name| known(name)).collect();
    if !outbox.session.rights().has(Permission::WorkspaceWrite) {
        return;
    }
    let kind = offer.host_kind.clone();
    let offer = Offer {
        kind: kind.unwrap_or_else(|| "browser host".into()),
        label: offer.label.clone(),
        instance: offer.instance_id.clone(),
        commands,
    };
    take(daemon, offer, outbox);
}

/// Agents can use the pages until the client leaves or releases the subscription that this returns.
fn take(daemon: &Daemon, offer: Offer, outbox: &Outbox) -> String {
    let subscription = Uuid::new_v4().to_string();
    let (requests, mut asked) = mpsc::unbounded_channel();
    let registration = daemon.browsers.register(Browser {
        subscription: subscription.clone(),
        kind: offer.kind,
        label: offer.label,
        instance: offer.instance,
        commands: offer.commands,
        requests,
    });
    outbox.offer_browser(subscription.clone(), registration);
    let (outbox, id) = (outbox.clone(), subscription.clone());
    let name = outbox.form.old.is_none().then(|| id.clone());
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = outbox.gone() => break,
                request = asked.recv() => {
                    let Some(mut request) = request else { break };
                    request.subscription_id.clone_from(&name);
                    let request = SessionOutboundMessage::BrowserAutomationExecuteRequest(Box::new(request));
                    outbox.send(request).await;
                }
            }
        }
        outbox.release(&id);
    });
    subscription
}

pub fn shown(told: Told) -> Found {
    Found {
        facts: told.facts,
        said: Some(Said {
            text: told.text,
            picture: told.picture,
        }),
    }
}

impl Tools {
    /// Does something in a tab of the caller's workspace. The command is a tool's name without `browser_`.
    pub(super) async fn browse(
        &self,
        command: &str,
        mut given: Map<String, Value>,
    ) -> Result<Found, String> {
        let agent = match &self.caller {
            Some(id) => self.daemon.agents.get(id).await.ok(),
            None => None,
        };
        let mut caller = Caller {
            agent: self.caller.clone(),
            ..Caller::default()
        };
        if let Some(agent) = agent {
            caller.cwd = Some(agent.cwd);
            caller.workspace = agent.workspace_id;
        }
        if caller.workspace.as_ref().is_none_or(String::is_empty) {
            return Ok(shown(no_workspace(&caller)));
        }
        let text = |given: Option<Value>| Some(given?.as_str()?.to_owned());
        let host = text(given.remove("browserHostId"));
        let tab = text(given.get("browserId").cloned());
        let limit = given.get("timeoutMs").and_then(Value::as_u64);
        let command = read(command, given).map_err(|error| error.to_string())?;
        let task = Task {
            caller: caller.clone(),
            command,
            host,
            limit: limit.map(|limit| Duration::from_millis(limit) + MARGIN),
        };
        let answer = self.daemon.browsers.execute(task).await;
        Ok(shown(tell(answer, &caller, tab.as_deref())))
    }
}
