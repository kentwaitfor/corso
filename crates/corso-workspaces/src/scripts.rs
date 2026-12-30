//! Starts and stops the scripts and services of workspaces, each in a terminal of its own.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use corso_core::project_config;
use corso_core::scripts::{
    Kind, NameClash, Port, PortError, PortSource, Ports, Run, Runs, Script, Shown, Stage, TRIES,
    Work, configured, of_service, show, tell_apart,
};
use corso_core::workspaces::Workspace;
use corso_events::{Event, EventBus};
use corso_system::preparing::{Preparing, TerminalSource};
use corso_system::service_ports::{self, NoPort, Place};
use corso_terminal_host::terminals::{FIRST_OUTPUT, Failed, Happened, Terminals, Wish};
use corso_terminals::{Environment, Id};
use futures_util::future::join_all;
use tokio::sync::Mutex as Turn;
use uuid::Uuid;

use crate::project_configs::ProjectConfigs;

/// How often somebody looks whether the services listen.
const LOOK: Duration = Duration::from_secs(3);

/// The workspace that a script works in.
#[derive(Debug, Clone)]
pub struct Home {
    pub workspace: String,
    pub folder: String,
    pub branch: Option<String>,
}

/// Why a script did not start or stop. The texts are Paseo's, because clients show them.
#[derive(Debug, thiserror::Error)]
pub enum ScriptError {
    /// The project's file is no use, or the daemon's own.
    #[error("{0}")]
    Settings(String),
    #[error("Script '{0}' is not configured in paseo.json")]
    Unknown(String),
    #[error("Script '{0}' is already running")]
    Runs(String),
    #[error("Script '{0}' is not running")]
    Rests(String),
    #[error("Terminal for script '{0}' is no longer available")]
    NoTerminal(String),
    #[error(transparent)]
    Names(#[from] NameClash),
    #[error(transparent)]
    Ports(#[from] PortError),
    #[error(transparent)]
    NoPort(#[from] NoPort),
    #[error(transparent)]
    Terminal(#[from] Failed),
}

/// What projects configure, by the folder of the workspace.
#[derive(Debug, Default)]
pub struct Configured(HashMap<String, Vec<(String, Script)>>);

pub struct Scripts {
    pub configs: ProjectConfigs,
    updates: Arc<EventBus>,
    runs: Arc<Mutex<Runs>>,
    ports: Mutex<Ports>,
    /// Held while the ports of a workspace are planned.
    planning: Mutex<HashMap<String, Arc<Turn<()>>>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is a single step, so what is inside is whole after a panic.
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Scripts {
    pub fn new(updates: Arc<EventBus>) -> Self {
        Self {
            configs: ProjectConfigs::new(Arc::clone(&updates)),
            updates,
            runs: Arc::default(),
            ports: Mutex::default(),
            planning: Mutex::default(),
        }
    }

    /// Reads what the projects in these folders configure. This can wait for the disk.
    pub async fn read(&self, folders: impl IntoIterator<Item = &str>) -> Configured {
        let folders = folders.into_iter().map(async |folder| {
            let config = self.configs.shown(folder).await;
            (folder.to_owned(), configured(&config))
        });
        Configured(join_all(folders).await.into_iter().collect())
    }

    /// The scripts of a workspace as they are now.
    pub fn shown(&self, configured: &Configured, workspace: &Workspace) -> Vec<Shown> {
        let configured = configured.0.get(&workspace.cwd);
        let configured = configured.map_or(&[][..], Vec::as_slice);
        show(configured, lock(&self.runs).of(&workspace.workspace_id))
    }

    pub async fn of(&self, workspace: &Workspace) -> Vec<Shown> {
        let configured = self.read([workspace.cwd.as_str()]).await;
        self.shown(&configured, workspace)
    }

    /// Whether the terminal belongs to a script, also after that has stopped.
    pub fn has_terminal(&self, workspace: &str, terminal: &Id) -> bool {
        lock(&self.runs).has_terminal(workspace, &terminal.to_string())
    }

    /// Where a service runs. `None` if it does not, or if it is no service.
    pub fn port(&self, workspace: &str, name: &str) -> Option<Port> {
        match lock(&self.runs).get(workspace, name)?.stage {
            Stage::Running(Work::Service { port, .. }) => Some(port),
            _ => None,
        }
    }

    /// Starts a script and returns its terminal. `alone` says that only this computer reaches the
    /// daemon. `usual` is how the user wants ports to be chosen if the project does not say it.
    pub async fn start(
        &self,
        terminals: &Terminals,
        preparing: &dyn Preparing,
        home: &Home,
        name: &str,
        alone: bool,
        usual: impl FnOnce() -> Result<PortSource, String>,
    ) -> Result<String, ScriptError> {
        let usual = usual().map_err(ScriptError::Settings)?;
        let config = self.configs.now(&home.folder).await;
        let config = config.map_err(ScriptError::Settings)?;
        let all = configured(&config);
        let script = all.iter().find(|(other, _)| other == name);
        let (_, script) = script.ok_or_else(|| ScriptError::Unknown(name.into()))?;
        let before = lock(&self.runs).get(&home.workspace, name).cloned();
        if before.as_ref().is_some_and(Run::is_running) {
            return Err(ScriptError::Runs(name.into()));
        }
        let (work, environment) = match script.kind {
            Kind::Script => (Work::Script, Environment::new()),
            Kind::Service { .. } => {
                let own = config["worktree"].get("servicePorts");
                let source = own.map_or(usual, PortSource::read);
                let renewed = before.as_ref().map(|_| name);
                let ports = self.plan(preparing, home, &all, renewed, &source).await?;
                // The plan has every service of the project.
                let port = ports.get(name).copied().unwrap_or(Port(0));
                let environment = of_service(port, &ports, alone);
                (Work::service(port, Instant::now()), environment)
            }
        };
        let earlier = before.map(|run| Id::new(&run.terminal));
        let earlier = earlier.filter(|id| work == Work::Script && terminals.has(id));
        let is_new = earlier.is_none();
        let terminal = match earlier {
            Some(terminal) => terminal,
            None => {
                let wish = Wish {
                    cwd: home.folder.clone(),
                    workspace: home.workspace.clone(),
                    name: Some(name.into()),
                    title: Some(name.into()),
                    environment,
                    command: None,
                    palette: None,
                    size: None,
                    source: TerminalSource::Script,
                    input: Some(script.command.clone()),
                };
                // No client owns its colors.
                terminals.open(wish, Uuid::nil()).await?.opened.id
            }
        };
        self.register(terminals, home, name, &terminal, work);
        if is_new {
            terminals.first_output(&terminal, FIRST_OUTPUT).await;
        }
        terminals.input(&terminal, &format!("{}\r", script.command));
        tracing::info!(script = name, %terminal, "started a script");
        self.changed(&home.workspace);
        Ok(terminal.to_string())
    }

    /// The script runs from now on, until its terminal says something else.
    fn register(&self, terminals: &Terminals, home: &Home, name: &str, terminal: &Id, work: Work) {
        let is_service = work != Work::Script;
        let run = Run {
            terminal: terminal.to_string(),
            stage: Stage::Running(work),
        };
        lock(&self.runs).set(&home.workspace, name, run);
        self.updates.publish(Event::ScriptTerminals);
        let stop = {
            let (runs, updates) = (Arc::clone(&self.runs), Arc::clone(&self.updates));
            let (workspace, name) = (home.workspace.clone(), name.to_owned());
            let terminal = terminal.to_string();
            move |code| {
                let stopped = lock(&runs).stop(&workspace, &name, &terminal, code);
                if stopped {
                    tracing::info!(script = name, code, terminal, "a script stopped");
                    updates.publish(Event::ScriptTerminals);
                    updates.publish(Event::Scripts(workspace.clone()));
                }
            }
        };
        let gone = stop.clone();
        let follows = terminals.follow_up(terminal, move |happened| match happened {
            // A service goes on until its terminal ends.
            Happened::CommandEnded(_) if is_service => true,
            Happened::CommandEnded(code) | Happened::Ended(code) => {
                stop(code);
                false
            }
        });
        if !follows {
            gone(None);
        }
    }

    /// Finds a port for every service of the project that has none yet. The `renewed` one gets
    /// another port.
    async fn plan(
        &self,
        preparing: &dyn Preparing,
        home: &Home,
        scripts: &[(String, Script)],
        renewed: Option<&str>,
        source: &PortSource,
    ) -> Result<BTreeMap<String, Port>, ScriptError> {
        let services = scripts
            .iter()
            .filter_map(|(name, script)| match script.kind {
                Kind::Service { port } => Some((name.clone(), port)),
                Kind::Script => None,
            });
        let services: Vec<_> = services.collect();
        tell_apart(services.iter().map(|(name, _)| name.as_str()))?;
        let turn = {
            let mut planning = lock(&self.planning);
            planning.retain(|_, turn| Arc::strong_count(turn) > 1);
            Arc::clone(planning.entry(home.workspace.clone()).or_default())
        };
        let _turn = turn.lock().await;
        let mut draft = lock(&self.ports).begin(&home.workspace, &services, renewed)?;
        let mut tries = 0;
        while let Some(service) = draft.next().map(str::to_owned) {
            let unavailable = lock(&self.ports).unavailable(&draft);
            let place = Place {
                service: &service,
                workspace: &home.workspace,
                branch: home.branch.as_deref(),
                folder: &home.folder,
            };
            let port = match service_ports::find(source, place, &unavailable, preparing).await {
                Ok(port) => port,
                Err(error) => {
                    lock(&self.ports).give_up(draft);
                    return Err(error.into());
                }
            };
            tries += 1;
            if lock(&self.ports).take(&mut draft, port) {
                tries = 0;
            } else if tries == TRIES {
                lock(&self.ports).give_up(draft);
                return Err(PortError::NoneFree(service).into());
            }
        }
        Ok(lock(&self.ports).finish(draft)?)
    }

    /// Ends the terminal of a script. Returns when its programs have ended. `first` is done before that, once it is
    /// certain that there is something to end.
    pub async fn stop(
        &self,
        terminals: &Terminals,
        workspace: &str,
        name: &str,
        first: impl Future<Output = ()>,
    ) -> Result<(), ScriptError> {
        let run = lock(&self.runs).get(workspace, name).cloned();
        let run = run.filter(Run::is_running);
        let run = run.ok_or_else(|| ScriptError::Rests(name.into()))?;
        let terminal = Id::new(&run.terminal);
        if !terminals.has(&terminal) {
            return Err(ScriptError::NoTerminal(name.into()));
        }
        first.await;
        // No client asked to see it end sooner.
        terminals.end(&terminal, "").await?;
        self.changed(workspace);
        Ok(())
    }

    /// Forgets the scripts of a workspace that was put away.
    pub fn put_away(&self, workspace: &str) {
        lock(&self.runs).forget_all_of(workspace);
        lock(&self.ports).release(workspace);
        self.updates.publish(Event::ScriptTerminals);
    }

    fn changed(&self, workspace: &str) {
        self.updates.publish(Event::Scripts(workspace.to_owned()));
    }

    /// Looks again and again whether the services listen.
    pub async fn look_after(&self) {
        let mut ticks = tokio::time::interval(LOOK);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            let due = lock(&self.runs).to_probe(Instant::now());
            let looks = due.into_iter().map(async |probe| {
                let listens = service_ports::listens(probe.port).await;
                (probe, listens)
            });
            let found = join_all(looks).await;
            let changed = lock(&self.runs).probed(found);
            for workspace in changed {
                self.changed(&workspace);
            }
        }
    }
}

/// How the user wants ports to be chosen, from `config.json`.
pub fn usual_ports(settings: &serde_json::Value) -> Result<PortSource, String> {
    let Some(ports) = settings["worktrees"].get("servicePorts") else {
        return Ok(PortSource::Any);
    };
    let ports = project_config::service_ports(ports);
    let ports = ports.ok_or("config.json: worktrees.servicePorts is not right")?;
    Ok(PortSource::read(&ports))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use corso_system::preparing::AsItIs;

    use super::*;

    #[tokio::test]
    async fn services_keep_their_ports_until_they_start_again() {
        let scripts = Scripts::new(Arc::default());
        let home = Home {
            workspace: "w".into(),
            folder: "/".into(),
            branch: None,
        };
        let service = |port| Script {
            command: "c".into(),
            kind: Kind::Service { port },
        };
        let all = [
            ("web".to_owned(), service(None)),
            ("api".to_owned(), service(None)),
            ("fixed".to_owned(), service(Some(Port(7)))),
        ];
        let plan =
            async |renewed, source| scripts.plan(&AsItIs, &home, &all, renewed, &source).await;
        let first = plan(None, PortSource::Any).await.unwrap();
        assert_eq!((first.len(), first["fixed"]), (3, Port(7)));
        let same = plan(None, PortSource::Any).await.unwrap();
        assert_eq!(same, first);

        // Nothing changes if there is no new port.
        let missing = PortSource::Program("/nowhere/at/all".into());
        let refused = plan(Some("web"), missing).await.unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Service port script '/nowhere/at/all' failed: spawn /nowhere/at/all ENOENT"
        );
        assert_eq!(lock(&scripts.ports).of("w"), first);
        let renewed = plan(Some("web"), PortSource::Any).await.unwrap();
        assert_eq!(renewed.len(), 3);
        assert_eq!(renewed["api"], first["api"]);
        scripts.put_away("w");
        assert!(lock(&scripts.ports).of("w").is_empty());
    }

    #[test]
    fn the_user_can_choose_the_ports_of_all_projects() {
        let ports = |settings| usual_ports(&json!({ "worktrees": settings }));
        assert_eq!(ports(json!({})), Ok(PortSource::Any));
        let range = json!({ "servicePorts": { "range": " 1-2 " } });
        assert_eq!(ports(range), Ok(PortSource::Range(1..=2)));
        assert!(ports(json!({ "servicePorts": { "range": "2-1" } })).is_err());
    }
}
