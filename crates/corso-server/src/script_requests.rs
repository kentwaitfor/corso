//! Answers to requests about the scripts and services of a workspace.

use std::sync::Arc;

use corso_config::listening::Address;
use corso_core::git::simplify;
use corso_core::remotes::{Address as Remote, is_github};
use corso_core::scripts::Port;
use corso_core::workspaces::Workspace;
use corso_events::Event;
use corso_protocol::{
    SessionOutboundMessage as Answer, StartWorkspaceScriptRequest,
    StartWorkspaceScriptResponseMessage, StartWorkspaceScriptResponseMessagePayload,
    WorkspaceScriptListRequest, WorkspaceScriptListResponseMessage,
    WorkspaceScriptListResponseMessagePayload as Payload, WorkspaceScriptPayload,
    WorkspaceScriptStartRequest, WorkspaceScriptStartResponseMessage, WorkspaceScriptStopRequest,
    WorkspaceScriptStopResponseMessage, WorkspaceScriptTunnelCloseRequest,
    WorkspaceScriptTunnelCloseResponseMessage, WorkspaceScriptTunnelOpenRequest,
    WorkspaceScriptTunnelOpenResponseMessage,
};
use corso_system::service_ports;
use corso_tunnels::{Place, Service, TunnelError};
use corso_workspaces::scripts::{Home, ScriptError, usual_ports};
use corso_workspaces::{Entry, folder_name};
use tokio::sync::watch;

use super::{Daemon, describe};

#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("Workspace not found: {0}")]
    NoWorkspace(String),
    #[error("{0}")]
    Blocked(String),
    #[error("Script '{0}' did not produce a status record")]
    NotShown(String),
    #[error("Service '{0}' is not running")]
    NotRunning(String),
    #[error("Service '{0}' is not accepting connections on port {1}")]
    Silent(String, Port),
    #[error(transparent)]
    Tunnel(#[from] TunnelError),
    #[error(transparent)]
    Script(#[from] ScriptError),
}

async fn find(daemon: &Daemon, id: &str) -> Result<Entry, Refusal> {
    let entry = daemon.workspaces.find(id).await;
    entry.ok_or_else(|| Refusal::NoWorkspace(id.into()))
}

/// The scripts of a workspace.
pub async fn all(daemon: &Daemon, id: &str) -> Result<Vec<WorkspaceScriptPayload>, Refusal> {
    let entry = find(daemon, id).await?;
    let scripts = daemon.scripts.of(&entry.workspace).await;
    Ok(describe::scripts(id, scripts, &daemon.tunnels))
}

/// Starts a script and returns how it is now.
pub async fn started(
    daemon: &Daemon,
    id: &str,
    name: &str,
) -> Result<WorkspaceScriptPayload, Refusal> {
    let (workspace, _) = launch(daemon, id, name).await?;
    one(daemon, &workspace, name).await
}

/// Stops a script and returns how it is now.
pub async fn stopped(
    daemon: &Daemon,
    id: &str,
    name: &str,
) -> Result<WorkspaceScriptPayload, Refusal> {
    let entry = find(daemon, id).await?;
    // Nobody should reach the port any more when the service lets go of it.
    let first = async {
        daemon.tunnels.close_service(&Service::new(id, name)).await;
    };
    let scripts = &daemon.scripts;
    scripts.stop(&daemon.terminals, id, name, first).await?;
    one(daemon, &entry.workspace, name).await
}

pub async fn list(daemon: &Daemon, request: WorkspaceScriptListRequest) -> Answer {
    let (scripts, error) = match all(daemon, &request.workspace_id).await {
        Ok(scripts) => (scripts, None),
        Err(error) => (vec![], Some(error.to_string())),
    };
    Answer::WorkspaceScriptListResponse(Box::new(WorkspaceScriptListResponseMessage {
        r#type: Default::default(),
        payload: Payload {
            request_id: request.request_id,
            workspace_id: request.workspace_id,
            script_name: None,
            script: None,
            scripts: Some(scripts),
            error,
        },
    }))
}

/// Returns the script's terminal.
async fn launch(
    daemon: &Daemon,
    workspace: &str,
    name: &str,
) -> Result<(Workspace, String), Refusal> {
    let Entry { workspace, git, .. } = find(daemon, workspace).await?;
    if let Some(source) = workspace.untrusted_source() {
        return Err(Refusal::Blocked(source.warning()));
    }
    let home = Home {
        workspace: workspace.workspace_id.clone(),
        folder: workspace.cwd.clone(),
        branch: git
            .and_then(|git| git.branch)
            .or_else(|| workspace.branch.clone()),
    };
    let listen = daemon.listen.parse::<Address>();
    let alone = listen.is_ok_and(|listen| listen.is_near());
    let usual = || {
        let settings = daemon.settings.saved();
        usual_ports(&settings.map_err(|error| format!("{error:#}"))?)
    };
    let service = Service::new(&home.workspace, name);
    if daemon.scripts.port(&service.workspace, name).is_none() {
        // It leads to the port of an earlier run.
        daemon.tunnels.close_service(&service).await;
    }
    let started = daemon
        .scripts
        .start(
            &daemon.terminals,
            &*daemon.changes,
            &home,
            name,
            alone,
            usual,
        )
        .await;
    let terminal = started.inspect_err(|error| {
        tracing::error!(%error, script = name, "a script did not start");
    })?;
    Ok((workspace, terminal))
}

async fn one(
    daemon: &Daemon,
    workspace: &Workspace,
    name: &str,
) -> Result<WorkspaceScriptPayload, Refusal> {
    let scripts = daemon.scripts.of(workspace).await;
    let scripts = describe::scripts(&workspace.workspace_id, scripts, &daemon.tunnels);
    let mut scripts = scripts.into_iter();
    let script = scripts.find(|script| script.script_name == name);
    script.ok_or_else(|| Refusal::NotShown(name.into()))
}

/// The answer of older daemons, which only says where the script runs.
pub async fn start_old(daemon: &Daemon, request: StartWorkspaceScriptRequest) -> Answer {
    let started = launch(daemon, &request.workspace_id, &request.script_name).await;
    let (terminal_id, error) = match started {
        Ok((_, terminal)) => (Some(terminal), None),
        Err(error) => (None, Some(error.to_string())),
    };
    Answer::StartWorkspaceScriptResponse(Box::new(StartWorkspaceScriptResponseMessage {
        r#type: Default::default(),
        payload: StartWorkspaceScriptResponseMessagePayload {
            request_id: request.request_id,
            workspace_id: request.workspace_id,
            script_name: request.script_name,
            terminal_id,
            error,
        },
    }))
}

pub async fn start(daemon: &Daemon, request: WorkspaceScriptStartRequest) -> Answer {
    let started = started(daemon, &request.workspace_id, &request.script_name).await;
    Answer::WorkspaceScriptStartResponse(Box::new(WorkspaceScriptStartResponseMessage {
        r#type: Default::default(),
        payload: about_one(
            request.request_id,
            request.workspace_id,
            request.script_name,
            started,
        ),
    }))
}

pub async fn stop(daemon: &Daemon, request: WorkspaceScriptStopRequest) -> Answer {
    let stopped = stopped(daemon, &request.workspace_id, &request.script_name).await;
    Answer::WorkspaceScriptStopResponse(Box::new(WorkspaceScriptStopResponseMessage {
        r#type: Default::default(),
        payload: about_one(
            request.request_id,
            request.workspace_id,
            request.script_name,
            stopped,
        ),
    }))
}

pub async fn open_tunnel(daemon: &Daemon, request: WorkspaceScriptTunnelOpenRequest) -> Answer {
    let (id, name) = (&request.workspace_id, &request.script_name);
    let script = tunneled(daemon, id, name, request.provider_id).await;
    Answer::WorkspaceScriptTunnelOpenResponse(Box::new(WorkspaceScriptTunnelOpenResponseMessage {
        r#type: Default::default(),
        payload: about_one(
            request.request_id,
            request.workspace_id,
            request.script_name,
            script,
        ),
    }))
}

/// Opens a tunnel to a service and returns how the service is now.
async fn tunneled(
    daemon: &Daemon,
    id: &str,
    name: &str,
    provider: String,
) -> Result<WorkspaceScriptPayload, Refusal> {
    let Entry { workspace, git, .. } = find(daemon, id).await?;
    let port = daemon.scripts.port(id, name);
    let port = port.ok_or_else(|| Refusal::NotRunning(name.into()))?;
    let host = service_ports::listener(port).await;
    let host = host.ok_or_else(|| Refusal::Silent(name.into(), port))?;
    let (branch, remote) = git.map_or((None, None), |git| (git.branch, git.remote));
    let place = Place {
        host: &host.to_string(),
        port: port.0,
        branch: branch.as_deref().or(workspace.branch.as_deref()),
        project: &project_name(&workspace.cwd, remote.as_deref()),
    };
    let service = Service::new(id, name);
    daemon
        .tunnels
        .open_service(&service, provider, place)
        .await?;
    daemon.updates.publish(Event::Scripts(id.into()));
    one(daemon, &workspace, name).await
}

/// The name of the repository if it is on GitHub, and else that of the folder.
fn project_name(folder: &str, remote: Option<&str>) -> String {
    let remote = remote.and_then(Remote::read);
    let remote = remote.filter(|remote| is_github(&remote.host));
    let name = remote.and_then(|remote| remote.repository());
    let name = name.map(|repository| repository.name);
    let name = name.or_else(|| folder_name(folder)).unwrap_or_default();
    match simplify(&name) {
        name if name.is_empty() => "untitled".into(),
        name => name,
    }
}

pub async fn close_tunnel(daemon: &Daemon, request: WorkspaceScriptTunnelCloseRequest) -> Answer {
    let script = untunneled(daemon, &request.workspace_id, &request.script_name).await;
    Answer::WorkspaceScriptTunnelCloseResponse(Box::new(
        WorkspaceScriptTunnelCloseResponseMessage {
            r#type: Default::default(),
            payload: about_one(
                request.request_id,
                request.workspace_id,
                request.script_name,
                script,
            ),
        },
    ))
}

/// Closes the tunnel to a service, if there is one, and returns how the service is now.
async fn untunneled(
    daemon: &Daemon,
    id: &str,
    name: &str,
) -> Result<WorkspaceScriptPayload, Refusal> {
    let entry = find(daemon, id).await?;
    let service = Service::new(id, name);
    daemon.tunnels.close_service(&service).await;
    daemon.updates.publish(Event::Scripts(id.into()));
    one(daemon, &entry.workspace, name).await
}

/// Closes the tunnel to each service that ends, for as long as the daemon runs.
pub fn close_tunnels_of_ended(daemon: Arc<Daemon>) {
    let (tell, mut told) = watch::channel(());
    daemon.updates.listen(move |update| {
        if **update == Event::ScriptTerminals {
            tell.send_replace(());
        }
        !tell.is_closed()
    });
    tokio::spawn(async move {
        while told.changed().await.is_ok() {
            let daemon = Arc::clone(&daemon);
            // One that is slow to close does not keep the next from it.
            tokio::spawn(async move {
                let runs = |of: &Service| daemon.scripts.port(&of.workspace, &of.name).is_some();
                daemon.tunnels.keep_services(runs).await;
            });
        }
    });
}

fn about_one(
    request_id: String,
    workspace_id: String,
    name: String,
    script: Result<WorkspaceScriptPayload, Refusal>,
) -> Payload {
    let (script, error) = match script {
        Ok(script) => (Some(script), None),
        Err(error) => (None, Some(error.to_string())),
    };
    Payload {
        request_id,
        workspace_id,
        script_name: Some(name),
        script: Some(script),
        scripts: None,
        error,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use corso_protocol::WorkspaceScriptLifecycle as Lifecycle;
    use corso_system::files::TestFolder;
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;
    use crate::lists::tests::daemon;
    use crate::requests::cloudflared;

    #[test]
    fn a_tunnel_is_named_after_the_repository_or_the_folder() {
        let name = |remote| project_name("/a/My App", remote);
        assert_eq!(name(None), "my-app");
        assert_eq!(name(Some("git@github.com:owner/The.Repo.git")), "the-repo");
        assert_eq!(name(Some("https://gitlab.com/owner/other")), "my-app");
        assert_eq!(project_name("/a/日本", None), "untitled");
    }

    async fn closes(daemon: &Daemon) {
        let closed = async {
            while !daemon.tunnels.list().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let limit = Duration::from_secs(20);
        tokio::time::timeout(limit, closed).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_tunnel_lasts_as_long_as_its_service() {
        let folder = TestFolder::new();
        cloudflared(&folder);
        let daemon = Arc::new(daemon(&folder).await);
        close_tunnels_of_ended(Arc::clone(&daemon));
        // The test listens in place of the service.
        let listener = TcpListener::bind("[::1]:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let project = folder.0.join("project");
        fs::create_dir(&project).unwrap();
        let scripts = json!({
            "web": { "type": "service", "command": "sleep 60", "port": port },
            "check": { "command": "sleep 60" },
        });
        let config = json!({ "scripts": scripts }).to_string();
        fs::write(project.join("paseo.json"), config).unwrap();
        let opened = daemon.workspaces.open(project.to_str().unwrap()).await;
        let id = opened.unwrap().workspace.workspace_id;
        let open = async |name| tunneled(&daemon, &id, name, "cloudflared".into()).await;

        let refused = open("web").await.unwrap_err().to_string();
        assert_eq!(refused, "Service 'web' is not running");
        started(&daemon, &id, "check").await.unwrap();
        let refused = open("check").await.unwrap_err().to_string();
        assert_eq!(refused, "Service 'check' is not running");

        started(&daemon, &id, "web").await.unwrap();
        let script = open("web").await.unwrap();
        let url = Some("https://a.trycloudflare.com".to_owned());
        let tunnel = script.tunnel.flatten().unwrap();
        assert_eq!(tunnel.exposure_id, format!("service:{id}:web"));
        assert_eq!((&tunnel.url, &script.proxy_url), (&url, &Some(url.clone())));
        assert_eq!(script.public_proxy_url, Some(url.clone()));
        assert_eq!(script.local_proxy_url, Some(None));
        let target = daemon.tunnels.list().remove(0).target;
        assert_eq!((&*target.host, target.port), ("::1", port.into()));
        assert_eq!(target.label.as_deref(), Some("web"));
        assert_eq!(target.slug.as_deref(), Some("web--project"));
        let again = open("web").await.unwrap_err().to_string();
        assert!(again.ends_with("is already active"), "{again}");

        // Another script that ends does not close it.
        stopped(&daemon, &id, "check").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(daemon.tunnels.list().len(), 1);
        let script = untunneled(&daemon, &id, "web").await.unwrap();
        assert_eq!((script.tunnel, script.proxy_url), (Some(None), Some(None)));
        assert_eq!(script.lifecycle, Lifecycle::Running);
        assert!(daemon.tunnels.list().is_empty());

        open("web").await.unwrap();
        let script = stopped(&daemon, &id, "web").await.unwrap();
        assert_eq!(script.lifecycle, Lifecycle::Stopped);
        assert!(daemon.tunnels.list().is_empty());

        // It ends by itself.
        let script = started(&daemon, &id, "web").await.unwrap();
        open("web").await.unwrap();
        let terminal = corso_terminals::Id::new(&script.terminal_id.flatten().unwrap());
        daemon.terminals.end(&terminal, "").await.unwrap();
        closes(&daemon).await;

        drop(listener);
        started(&daemon, &id, "web").await.unwrap();
        let refused = open("web").await.unwrap_err().to_string();
        let expected = format!("Service 'web' is not accepting connections on port {port}");
        assert_eq!(refused, expected);
    }
}
