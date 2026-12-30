//! The plugins that the user has: installing and updating them, turning them on and off, and what they print.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use corso_config::Settings;
use corso_events::{Event, EventBus};
use corso_protocol::{
    PluginListItem, PluginStatus, WorkspaceArchiveWarning, WorkspaceArchiveWarningPlugin,
};
use corso_tunnels::{TunnelProvider, Tunnels};
use futures_util::future::{FutureExt, join_all};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch};

use crate::compiler::Compiler;
use crate::hook_rules::accept;
use crate::log_tails::{Line, Lines, LogTails};
use crate::messages::{Content, Initialize};
use crate::node::NodeHost;
use crate::process::{Launch, Stream};
use crate::providers::PluginProviders;
use crate::running::{NoAnswer, Note, Plugin};
use crate::sessions::{PluginId, Server};
use crate::source::Source;
use crate::sources::registry::Registries;
use crate::sources::{Candidate, Identity, Preview, Proposal, Selection, Sources, Wanted};
use crate::subscriptions::Subscription;

/// The plugins that Paseo brings with it. No other plugin can have their names, also where this daemon lacks one.
const PASEOS: [&str; 21] = [
    "antigravity-provider",
    "claude-usage-source",
    "cloudflared-tunnel",
    "codex-usage-source",
    "copilot-usage-source",
    "cursor-usage-source",
    "fx-provider",
    "goose-provider",
    "grok-usage-source",
    "hermes-provider",
    "hoplite-provider",
    "kimi-usage-source",
    "minimax-usage-source",
    "mistral-vibe-provider",
    "muse-provider",
    "omp-usage-source",
    "opencode-go-usage-source",
    "openrouter-host-usage-source",
    "tailscale-funnel",
    "worktree-include",
    "zai-usage-source",
];

/// Why something was not done with a plugin, in Paseo's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct NotDone(pub String);

pub(crate) fn not_done(why: impl std::fmt::Display) -> NotDone {
    NotDone(why.to_string())
}

/// What the app gets of a plugin that runs.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientPart {
    pub id: String,
    /// JavaScript, and empty if the plugin has nothing for the app.
    pub bundle: String,
    pub hash: String,
    pub requirements: Option<Value>,
}

pub struct Setup {
    /// The daemon's version, as plugins see it.
    pub version: String,
    pub user_home: PathBuf,
    /// Has a folder for the settings of each plugin.
    pub settings_folder: PathBuf,
    /// The plugins that the daemon got from Git, npm or a list.
    pub sources: Sources,
    /// Plugins of Paseo's that are a part of this daemon. They always run.
    pub built_in: Vec<PluginId>,
    pub settings: Arc<Settings>,
    pub server: Arc<dyn Server>,
    pub updates: Arc<EventBus>,
    /// Where the tunnel providers of plugins go.
    pub tunnels: Arc<Tunnels>,
    /// Where their AI providers go.
    pub providers: Arc<PluginProviders>,
}

/// The hook for an agent whose conversation is about to open.
const OPENS: &str = "agent.open.before";

pub struct Plugins {
    setup: Setup,
    host: Option<NodeHost>,
    compiler: Compiler,
    logs: Arc<LogTails>,
    running: Mutex<BTreeMap<PluginId, Loaded>>,
    /// Why a plugin does not run.
    errors: Mutex<HashMap<PluginId, String>>,
    /// Plugins that are being turned off or removed. Whoever waits hears of the end when the sender is dropped.
    leaving: Mutex<HashMap<PluginId, (u64, watch::Receiver<()>)>>,
    /// Changes wait for each other.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Whether the switch for all plugins was on when we looked last.
    are_on: Mutex<bool>,
    /// While plugins still end because all were turned off.
    ending: Mutex<Option<watch::Receiver<()>>>,
    /// Nothing starts now, whatever the settings say.
    is_blocked: AtomicBool,
    /// The daemon is ending.
    is_over: AtomicBool,
    /// Each hook that a plugin still works on holds a receiver.
    hooks: watch::Sender<()>,
    /// Each plugin that ends only to start again holds a receiver.
    restarts: watch::Sender<()>,
    /// The same for those that the daemon must not work without.
    needed_restarts: watch::Sender<()>,
    /// Why the daemon has to end, once one of these is gone.
    failure: watch::Sender<Option<String>>,
    /// All had their turn after the start of the daemon.
    has_started: AtomicBool,
    count: AtomicU64,
}

/// A plugin that runs.
struct Loaded {
    key: u64,
    /// As people see it.
    name: String,
    folder: PathBuf,
    client: ClientPart,
    /// `None` for one that is only for the app.
    process: Option<(Arc<Plugin>, watch::Receiver<()>)>,
}

impl Loaded {
    fn tunnel_providers(&self) -> Vec<Arc<dyn TunnelProvider>> {
        let process = self.process.as_ref();
        process.map_or_else(Vec::new, |(plugin, _)| plugin.tunnel_providers())
    }
}

/// What an agent gets from a tool of a plugin.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolAnswer {
    pub text: Option<String>,
    pub structured_content: Option<Value>,
    pub is_error: Option<bool>,
}

impl ToolAnswer {
    pub fn failed(why: String) -> Self {
        Self {
            text: Some(why),
            is_error: Some(true),
            ..Self::default()
        }
    }
}

/// What a plugin says before a workspace is archived.
#[derive(Deserialize)]
struct Found {
    message: String,
    code: Option<String>,
}

fn archive_check(answer: Content) -> Result<Vec<Found>, String> {
    #[derive(Deserialize)]
    struct Checked {
        warnings: Vec<Found>,
    }
    let wrong = |why: &str| format!("workspace.archive.before returned an invalid result ({why})");
    let Content::Json(answer) = answer else {
        return Err(wrong("result: expected an object"));
    };
    let checked = serde_json::from_value::<Checked>(answer.unwrap_or_default());
    let found = checked.map_err(|error| wrong(&error.to_string()))?.warnings;
    match found.iter().any(|one| one.message.trim().is_empty()) {
        true => Err(wrong("warnings: Expected a message")),
        false => Ok(found),
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Returns when the sender is gone.
async fn gone(mut watched: watch::Receiver<()>) {
    while watched.changed().await.is_ok() {}
}

/// While this exists, a plugin is being turned off or removed.
struct Leaving<'a> {
    plugins: &'a Plugins,
    id: PluginId,
    key: u64,
    _told: watch::Sender<()>,
}

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        let mut all = lock(&self.plugins.leaving);
        if all.get(&self.id).is_some_and(|(key, _)| *key == self.key) {
            all.remove(&self.id);
        }
    }
}

impl Plugins {
    pub fn new(setup: Setup) -> Arc<Self> {
        let host = NodeHost::find();
        Arc::new(Self {
            compiler: Compiler::new(host.clone()),
            host,
            logs: Arc::default(),
            running: Mutex::default(),
            errors: Mutex::default(),
            leaving: Mutex::default(),
            turn: Arc::default(),
            are_on: Mutex::new(false),
            ending: Mutex::default(),
            is_blocked: AtomicBool::new(true),
            is_over: AtomicBool::new(false),
            hooks: watch::Sender::default(),
            restarts: watch::Sender::default(),
            needed_restarts: watch::Sender::default(),
            failure: watch::Sender::default(),
            has_started: AtomicBool::new(false),
            count: AtomicU64::new(1),
            setup,
        })
    }

    /// Starts all that are on. The daemon must not go on if one does not run that the user marked as required.
    pub async fn start(self: &Arc<Self>) -> Result<(), NotDone> {
        let mut needed = self.ids();
        needed.retain(|id| self.is_needed(id));
        needed.sort();
        if !needed.is_empty() && !self.setup.settings.runs_plugins() {
            let (these, way) = (these_plugins(&needed), way_out(&needed));
            let all = needed.iter().map(PluginId::as_str).collect::<Vec<_>>();
            return Err(NotDone(format!(
                "{these} failed to start because plugins are disabled: {}. Enable plugins with \"paseo daemon config set pluginsEnabled true\", or clear the required flag with \"{way}\" or in config.json.",
                all.join(", ")
            )));
        }
        for id in &self.setup.built_in {
            for text in ["Loading plugin", "Plugin ready"] {
                self.log(id, Stream::Stdout, text);
            }
        }
        let are_on = self.setup.settings.runs_plugins();
        *lock(&self.are_on) = are_on;
        self.is_blocked.store(!are_on, Ordering::SeqCst);
        if !are_on {
            self.has_started.store(true, Ordering::SeqCst);
            return Ok(());
        }
        let ids = self.ids().into_iter().filter(|id| self.is_on(id));
        let starts: Vec<_> = ids
            .map(|id| {
                let own = Arc::clone(self);
                tokio::spawn(async move {
                    own.start_quietly(&id).await;
                    own.tell(&id);
                })
            })
            .collect();
        for start in starts {
            let _ = start.await;
        }
        self.has_started.store(true, Ordering::SeqCst);
        needed.retain(|id| !self.is_running(id));
        if needed.is_empty() {
            return Ok(());
        }
        let (these, way) = (these_plugins(&needed), way_out(&needed));
        let errors = lock(&self.errors).clone();
        let why = |id: &PluginId| {
            errors
                .get(id)
                .map_or("plugin did not start", String::as_str)
        };
        let all = needed.iter().map(|id| format!("{id} ({})", why(id)));
        let all = all.collect::<Vec<_>>().join("; ");
        self.stop_all().await;
        Err(NotDone(format!(
            "{these} failed to start: {all}. Fix the plugin, or clear the required flag with \"{way}\" or in config.json."
        )))
    }

    /// Returns why the daemon has to end, once a plugin that it must not work without is gone.
    pub async fn needed_one_failed(&self) -> String {
        let mut failure = self.failure.subscribe();
        loop {
            let why = failure.borrow_and_update().clone();
            if let Some(why) = why {
                return why;
            }
            if failure.changed().await.is_err() {
                // We have the sender ourselves.
                std::future::pending::<()>().await;
            }
        }
    }

    /// Waits while a plugin starts again that nothing may happen without. An error means that such a one is gone.
    pub async fn needed_run(&self) -> Result<(), String> {
        self.needed_restarts.closed().await;
        match self.failure.borrow().is_some() {
            true => Err("A required plugin failed; daemon is shutting down".into()),
            false => Ok(()),
        }
    }

    /// Whether a plugin may have something to say to this. Then [`Self::before`] has to be asked.
    pub fn may_change(&self, hook: &str) -> bool {
        self.needed_restarts.receiver_count() > 0
            || self.failure.borrow().is_some()
            || self.has_hook(hook)
    }

    /// Only the first failure counts.
    fn fail(&self, id: &PluginId, reason: &str) {
        self.failure.send_if_modified(|failure| {
            let is_first = failure.is_none();
            failure.get_or_insert_with(|| {
                let way = way_out(std::slice::from_ref(id));
                format!(
                    "Required plugin \"{id}\" stopped unexpectedly ({reason}). Stopping daemon to fail closed. Fix the plugin, or clear the required flag with \"{way}\" or in config.json."
                )
            });
            is_first
        });
    }

    /// The same if the daemon still needs the plugin, which the user can change meanwhile.
    async fn fail_if_needed(&self, id: &PluginId, reason: &str) {
        self.wait_for_leaving(id).await;
        if self.is_needed(id) && self.may_run(id) {
            self.fail(id, reason);
        }
    }

    fn is_needed(&self, id: &PluginId) -> bool {
        let source = self.source(id);
        source.is_ok_and(|it| it["enabled"] != false && it["required"] == true)
    }

    /// Who holds this keeps those waiting that need this plugin.
    fn restarting(&self, is_needed: bool) -> (watch::Receiver<()>, Option<watch::Receiver<()>>) {
        let needed = is_needed.then(|| self.needed_restarts.subscribe());
        (self.restarts.subscribe(), needed)
    }

    /// Ends all, and starts none any more.
    pub async fn stop(self: &Arc<Self>) {
        self.is_over.store(true, Ordering::SeqCst);
        self.stop_all().await;
        let _turn = self.turn.lock().await;
        self.stop_all().await;
    }

    /// Does what the switch for all plugins says now.
    pub fn follow_switch(self: &Arc<Self>) {
        let now = self.setup.settings.runs_plugins();
        if std::mem::replace(&mut *lock(&self.are_on), now) == now {
            return;
        }
        let own = Arc::clone(self);
        if now {
            // It asks for its turn now, not when the task begins. Otherwise an installation that follows could be first
            // and find that plugins are still off.
            let turn = Arc::clone(&self.turn).lock_owned();
            let mut turn = Box::pin(tokio::task::unconstrained(turn));
            let at_once = turn.as_mut().now_or_never();
            tokio::spawn(async move {
                let _turn = match at_once {
                    Some(turn) => turn,
                    None => turn.await,
                };
                let ending = lock(&own.ending).clone();
                if let Some(ending) = ending {
                    gone(ending).await;
                }
                own.is_blocked.store(false, Ordering::SeqCst);
                for id in own.ids() {
                    if own.is_on(&id) {
                        own.start_quietly(&id).await;
                    }
                    own.tell(&id);
                }
            });
        } else {
            self.is_blocked.store(true, Ordering::SeqCst);
            let (told, hears) = watch::channel(());
            *lock(&self.ending) = Some(hears);
            let running = std::mem::take(&mut *lock(&self.running));
            tokio::spawn(async move {
                own.end_all(running).await;
                drop(told);
            });
            for id in self.ids() {
                self.tell(&id);
            }
        }
    }

    pub async fn list(&self) -> Vec<PluginListItem> {
        let are_on = self.setup.settings.runs_plugins();
        let mut all = vec![];
        for (id, source) in self.setup.settings.plugins() {
            let path = source["path"].as_str().unwrap_or_default();
            let is_on = source["enabled"] != false;
            let plugin = PluginId::new(&*id);
            let status = match (is_on && are_on, self.is_running(&plugin)) {
                (false, _) => PluginStatus::Disabled,
                (true, true) => PluginStatus::Running,
                (true, false) => PluginStatus::Failed,
            };
            let folder = resolved(path);
            let mut item = json!({
                "id": id,
                "path": path,
                "enabled": is_on,
                "required": source["required"] == true,
                "status": status,
            });
            if let Ok(installation) = self.setup.sources.describe(&plugin, path).await {
                if let Identity::Git { remote, .. } = &installation.identity {
                    item["source"] = "git".into();
                    item["remote"] = remote.as_str().into();
                    item["commit"] = json!(installation.current_revision);
                }
                item["installation"] = json!(installation);
            }
            let error = lock(&self.errors).get(&plugin).cloned();
            if let (PluginStatus::Failed, Some(error)) = (status, error) {
                item["error"] = error.into();
            }
            for (name, value) in shown_of_manifest(&folder).await {
                item[name] = value;
            }
            match serde_json::from_value(item) {
                Ok(item) => all.push(item),
                Err(error) => tracing::error!(%error, pluginId = %plugin, "cannot list a plugin"),
            }
        }
        all.sort_by(|one: &PluginListItem, other| one.id.cmp(&other.id));
        all
    }

    /// What the plugins that run have for the app.
    pub fn catalog(&self) -> Vec<ClientPart> {
        let built_in = self.setup.built_in.iter().map(|id| ClientPart {
            id: id.to_string(),
            bundle: String::new(),
            hash: hash(""),
            requirements: None,
        });
        let running = lock(&self.running);
        let running = running.values().map(|loaded| loaded.client.clone());
        let mut all: Vec<_> = built_in.chain(running).collect();
        all.sort_by(|one, other| one.id.cmp(&other.id));
        all
    }

    pub fn logs(&self, id: &str) -> Result<Vec<Line>, NotDone> {
        let plugin = PluginId::new(id);
        if !self.setup.built_in.contains(&plugin) {
            self.source(&plugin)?;
        }
        Ok(self.logs.of(&plugin))
    }

    /// The id that the plugin in this folder wants to have.
    pub async fn inspect(&self, folder: &str) -> Result<String, NotDone> {
        let manifest = self.compiler.read_manifest(&resolved(folder)).await;
        Ok(manifest.map_err(not_done)?.id)
    }

    pub async fn install(
        self: &Arc<Self>,
        folder: &str,
        wanted: Option<String>,
    ) -> Result<PluginListItem, NotDone> {
        let _turn = self.turn.lock().await;
        let folder = resolved(folder);
        let version = &self.setup.version;
        let manifest = self.compiler.manifest(&folder, version).await;
        let id = PluginId::new(wanted.unwrap_or(manifest.map_err(not_done)?.id));
        self.can_be_taken(&id)?;
        self.change(&id, |before| match before {
            Some(_) => Err(taken(&id)),
            None => Ok(Some(
                json!({ "source": "directory", "path": folder, "enabled": true }),
            )),
        })
        .await?;
        if self.may_run(&id) {
            self.start_quietly(&id).await;
        }
        self.tell(&id);
        let item = self.item(&id).await?;
        if item.status == PluginStatus::Failed {
            let why = item.error;
            return Err(NotDone(
                why.unwrap_or_else(|| format!("Plugin failed to start: {id}")),
            ));
        }
        Ok(item)
    }

    /// Installs from a place as the user writes it, such as `~/plugins:mine`.
    pub async fn install_from(
        self: &Arc<Self>,
        place: &str,
        id: Option<String>,
        revision: Option<String>,
    ) -> Result<PluginListItem, NotDone> {
        if let Some(id) = &id {
            self.can_be_taken(&PluginId::new(&**id))?;
        }
        let revision = revision.filter(|revision| !revision.is_empty());
        let (folder, inside) = match Source::read(place) {
            Source::Folder { folder, inside } => (folder, inside),
            Source::Elsewhere { place, inside } => {
                let wanted = Wanted {
                    place: place.into(),
                    revision,
                    inside: inside.map(str::to_owned),
                };
                return self.install_copy(wanted, id).await;
            }
        };
        let home = &self.setup.user_home;
        let folder = match folder.strip_prefix('~') {
            Some("") => home.clone(),
            Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
            _ => folder.into(),
        };
        let folder = resolved(&folder.to_string_lossy());
        let is_there = tokio::fs::metadata(&folder).await;
        if !is_there.is_ok_and(|it| it.is_dir()) {
            let folder = folder.display();
            return Err(NotDone(format!(
                "Plugin directory does not exist: {folder}"
            )));
        }
        if revision.is_some() {
            return Err(NotDone("Plugin --ref is only valid for Git sources".into()));
        }
        // It has no `..`, so it stays inside.
        let folder = folder.join(inside.unwrap_or_default());
        self.install(&folder.to_string_lossy(), id).await
    }

    /// Installs what the daemon has to get first. It is not installed if it does not start.
    async fn install_copy(
        self: &Arc<Self>,
        wanted: Wanted,
        id: Option<String>,
    ) -> Result<PluginListItem, NotDone> {
        let _turn = self.turn.lock().await;
        let sources = &self.setup.sources;
        let mut candidate = sources.get(wanted).await?;
        let prepared = async {
            let version = &self.setup.version;
            let manifest = self.compiler.manifest(&candidate.folder, version).await;
            let manifest = manifest.map_err(not_done)?;
            let id = PluginId::new(id.unwrap_or(manifest.id));
            self.can_be_taken(&id)?;
            match self.source(&id) {
                Ok(_) => Err(NotDone(taken(&id))),
                Err(_) => Ok((id, manifest.build)),
            }
        };
        let prepared = prepared.await;
        let (id, build) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                sources.discard(&candidate).await;
                return Err(error);
            }
        };
        candidate = self.prepare(&id, candidate, &build).await?;
        let source = json!({ "source": "directory", "path": candidate.folder, "enabled": true });
        let added = self.change(&id, |before| match before {
            Some(_) => Err(taken(&id)),
            None => Ok(Some(source)),
        });
        if let Err(error) = added.await {
            sources.discard(&candidate).await;
            return Err(error);
        }
        let started = match self.may_run(&id) {
            true => self.start_one(&id).await,
            false => Ok(()),
        };
        if let Err(error) = started.and_then(|()| sources.keep(&id, &candidate)) {
            self.stop_one(&id).await;
            self.change(&id, |_| Ok(None)).await?;
            sources.discard(&candidate).await;
            lock(&self.errors).remove(&id);
            self.tell(&id);
            return Err(error);
        }
        self.tell(&id);
        self.item(&id).await
    }

    /// Builds a version, moves it to its place and compiles it, so that only one that works replaces another. The
    /// version is gone if that fails.
    async fn prepare(
        &self,
        id: &PluginId,
        candidate: Candidate,
        build: &[Vec<String>],
    ) -> Result<Candidate, NotDone> {
        let sources = &self.setup.sources;
        if let Err(error) = self.compiler.build(&candidate.folder, build).await {
            sources.discard(&candidate).await;
            return Err(not_done(error));
        }
        let candidate = sources.place(id, candidate).await?;
        let compiled = self
            .compiler
            .compile(&candidate.folder, &self.setup.version)
            .await;
        let checked = match compiled {
            Ok(_) => sources.verify(id, &candidate).await,
            Err(error) => Err(not_done(error)),
        };
        match checked {
            Ok(()) => Ok(candidate),
            Err(error) => {
                sources.discard(&candidate).await;
                Err(error)
            }
        }
    }

    /// The lists of plugins that the user can look through.
    pub fn registries(&self) -> &Registries {
        self.setup.sources.registries()
    }

    /// Whether there are newer versions of one plugin or of all, with where each is.
    pub async fn check(&self, only: Option<&str>) -> Result<Vec<(String, Preview)>, NotDone> {
        let _turn = self.turn.lock().await;
        let mut ids = match only {
            Some(id) => vec![PluginId::new(id)],
            None => self.ids(),
        };
        ids.sort();
        let mut all = vec![];
        for id in ids {
            let folder = self.folder(&id)?;
            let preview = self.setup.sources.preview(&id, &folder, None).await?;
            all.push((folder, preview));
        }
        Ok(all)
    }

    /// What updates of one plugin or of all would do. A failure is only about its own plugin.
    pub async fn preview(
        &self,
        only: Option<String>,
        selection: Option<Selection>,
    ) -> Result<Vec<(PluginId, Result<Preview, NotDone>)>, NotDone> {
        if selection.is_some() && only.is_none() {
            let why = "An explicit update target requires one plugin ID";
            return Err(NotDone(why.into()));
        }
        let mut ids = only.map_or_else(|| self.ids(), |id| vec![PluginId::new(id)]);
        ids.sort();
        let previews = ids.into_iter().map(async |id| {
            let preview = async {
                let folder = self.folder(&id)?;
                let sources = &self.setup.sources;
                sources.preview(&id, &folder, selection.as_ref()).await
            };
            let preview = preview.await;
            (id, preview)
        });
        Ok(join_all(previews).await)
    }

    /// Updates a plugin to a version that the user has seen. Gives what could not be cleaned up afterwards.
    pub async fn update(
        self: &Arc<Self>,
        proposal: &Proposal,
    ) -> Result<(PluginListItem, Option<String>), NotDone> {
        let id = PluginId::new(&*proposal.id);
        let _turn = self.turn.lock().await;
        let sources = &self.setup.sources;
        let old = self.folder(&id)?;
        let candidate = sources.get_update(proposal, &old).await?;
        let version = &self.setup.version;
        let manifest = self.compiler.manifest(&candidate.folder, version).await;
        let build = match manifest {
            Ok(manifest) => manifest.build,
            Err(error) => {
                sources.discard(&candidate).await;
                return Err(not_done(error));
            }
        };
        let candidate = self.prepare(&id, candidate, &build).await?;
        let is_same = match self.folder(&id) {
            Ok(folder) => sources.is_current(proposal, &folder).await,
            Err(error) => Err(error),
        };
        if let Err(error) = is_same {
            sources.discard(&candidate).await;
            return Err(error);
        }
        let restarts = self.restarting(self.source(&id)?["required"] == true);
        let replaced = self.replace(&id, &old, &candidate).await;
        drop(restarts);
        replaced?;
        lock(&self.errors).remove(&id);
        self.tell(&id);
        let removed = sources.remove_version(&id, &old).await;
        let warning = removed.err().map(|error| {
            format!("Plugin updated, but previous installation cleanup failed: {error}")
        });
        Ok((self.item(&id).await?, warning))
    }

    /// Starts the new version in place of the old one, which comes back if that fails.
    async fn replace(
        self: &Arc<Self>,
        id: &PluginId,
        old: &str,
        candidate: &Candidate,
    ) -> Result<(), NotDone> {
        let was_running = self.is_running(id);
        let is_wanted = self.is_on(id) && self.setup.settings.runs_plugins();
        let new = candidate.folder.to_string_lossy().into_owned();
        if is_wanted {
            self.stop_one(id).await;
        }
        let replaced = async {
            if is_wanted {
                self.start_from(id, &new).await?;
            }
            self.change_own(id, |own| {
                own.insert("path".into(), new.into());
            })
            .await
        };
        let Err(error) = replaced.await else {
            return Ok(());
        };
        if is_wanted {
            self.stop_one(id).await;
        }
        lock(&self.errors).remove(id);
        let restored = match was_running && self.may_run(id) {
            true => self.start_from(id, old).await,
            false => Ok(()),
        };
        self.setup.sources.discard(candidate).await;
        let told = match restored {
            Ok(()) => error,
            Err(again) => {
                self.fail_if_needed(id, &again.0).await;
                NotDone(format!(
                    "Update failed: {error}; restoring previous plugin also failed: {again}"
                ))
            }
        };
        self.tell(id);
        if !self.is_running(id) {
            self.fail_if_needed(id, &told.0).await;
        }
        Err(told)
    }

    pub async fn reload(self: &Arc<Self>, id: &str) -> Result<PluginListItem, NotDone> {
        let id = PluginId::new(id);
        let _turn = self.turn.lock().await;
        let source = self.source(&id)?;
        if source["enabled"] == false {
            return Err(NotDone(format!("Plugin is disabled: {id}")));
        }
        if !self.setup.settings.runs_plugins() {
            return Err(NotDone("Plugins are globally disabled".into()));
        }
        let is_needed = source["required"] == true;
        if is_needed {
            // The one that runs stays if the new one is wrong.
            let folder = resolved(&self.folder(&id)?);
            let compiled = self.compiler.compile(&folder, &self.setup.version).await;
            compiled.map_err(not_done)?;
        }
        lock(&self.errors).remove(&id);
        let restarts = self.restarting(is_needed);
        self.stop_one(&id).await;
        let started = self.start_or_say(&id).await;
        if let Err(error) = &started {
            self.fail_if_needed(&id, &error.0).await;
        }
        drop(restarts);
        started?;
        self.tell(&id);
        self.item(&id).await
    }

    pub async fn enable(self: &Arc<Self>, id: &str) -> Result<PluginListItem, NotDone> {
        let id = PluginId::new(id);
        let mut is_needed = false;
        self.change_own(&id, |own| {
            is_needed = own.get("required") == Some(&true.into());
            own.insert("enabled".into(), true.into());
        })
        .await?;
        let _restarts = is_needed.then(|| self.restarting(true));
        lock(&self.errors).remove(&id);
        let _turn = self.turn.lock().await;
        self.wait_for_leaving(&id).await;
        let source = self.source(&id)?;
        let runs = self.setup.settings.runs_plugins() && !self.is_running(&id);
        if source["enabled"] != false
            && runs
            && let Err(error) = self.start_or_say(&id).await
        {
            if source["required"] == true {
                self.turn_off_again(&id).await;
            }
            return Err(error);
        }
        self.tell(&id);
        self.item(&id).await
    }

    /// A plugin that the daemon needs but that does not start is off, as before.
    async fn turn_off_again(&self, id: &PluginId) {
        let turned_off = self.change_own(id, |own| {
            own.insert("enabled".into(), false.into());
        });
        if let Err(error) = turned_off.await {
            self.fail_if_needed(id, &error.0).await;
        }
    }

    /// Says whether the daemon must not work without this plugin.
    pub async fn set_required(&self, id: &str, required: bool) -> Result<PluginListItem, NotDone> {
        let id = PluginId::new(id);
        let _turn = self.turn.lock().await;
        let source = self.source(&id)?;
        if !required {
            self.change_own(&id, |own| {
                own.shift_remove("required");
            })
            .await?;
            self.tell(&id);
            return self.item(&id).await;
        }
        if !self.setup.settings.runs_plugins() {
            let why = "Cannot mark a plugin as required while plugins are disabled";
            return Err(NotDone(why.into()));
        }
        let is_off = || {
            NotDone(format!(
                "Cannot mark disabled plugin \"{id}\" as required; enable it first"
            ))
        };
        if source["enabled"] == false {
            return Err(is_off());
        }
        if !self.is_running(&id) {
            return Err(NotDone(format!(
                "Cannot mark failed plugin \"{id}\" as required; fix and reload it first"
            )));
        }
        let marked = self.change(&id, |before| {
            let mut own = before.ok_or_else(|| format!("Plugin is not configured: {id}"))?;
            if own["enabled"] == false {
                return Err(is_off().0);
            }
            own["required"] = true.into();
            Ok(Some(own))
        });
        marked.await?;
        if !self.is_running(&id) && self.is_needed(&id) && !self.is_over.load(Ordering::SeqCst) {
            let why = lock(&self.errors).get(&id).cloned();
            let usual = || "Plugin exited while being marked as required".into();
            self.fail(&id, &why.unwrap_or_else(usual));
            return Err(NotDone(format!(
                "Required plugin \"{id}\" exited while saving configuration; daemon is shutting down"
            )));
        }
        self.tell(&id);
        self.item(&id).await
    }

    pub async fn disable(&self, id: &str) -> Result<PluginListItem, NotDone> {
        let id = PluginId::new(id);
        let leaving = self.leave(&id);
        self.change_own(&id, |own| {
            own.shift_remove("required");
            own.insert("enabled".into(), false.into());
        })
        .await?;
        drop(leaving);
        // It does not wait for others that are still starting.
        let (_, _turn) = tokio::join!(self.stop_one(&id), self.turn.lock());
        lock(&self.errors).remove(&id);
        self.tell(&id);
        self.item(&id).await
    }

    /// Forgets a plugin with its settings. A folder of the user stays.
    pub async fn remove(&self, id: &str) -> Result<(), NotDone> {
        let id = PluginId::new(id);
        self.source(&id)?;
        let leaving = self.leave(&id);
        self.change(&id, |_| Ok(None)).await?;
        drop(leaving);
        let (_, _turn) = tokio::join!(self.stop_one(&id), self.turn.lock());
        self.logs.forget(&id);
        lock(&self.errors).remove(&id);
        self.tell(&id);
        self.setup.sources.forget(&id).await?;
        let settings = self.setup.settings_folder.join(id.as_str());
        match tokio::fs::remove_dir_all(settings).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(not_done(error)),
            _ => Ok(()),
        }
    }

    /// Calls something that a plugin offers.
    pub async fn invoke(&self, id: &str, method: &str, input: Content) -> Result<Content, NotDone> {
        let id = PluginId::new(id);
        let unknown = NoAnswer::Unknown(id.clone(), method.into());
        let plugin = self.process_of(&id, unknown)?;
        plugin.invoke(method, input).await.map_err(not_done)
    }

    /// Asks a plugin for news.
    pub async fn subscribe(
        &self,
        id: &str,
        method: &str,
        input: Content,
    ) -> Result<Subscription, NotDone> {
        let id = PluginId::new(id);
        let unknown = NoAnswer::UnknownSubscription(id.clone(), method.into());
        let plugin = self.process_of(&id, unknown)?;
        plugin.subscribe(method, input).await.map_err(not_done)
    }

    /// Whether a plugin wants to hear of this.
    pub fn has_hook(&self, name: &str) -> bool {
        !self.with_hook(name).is_empty()
    }

    fn with_hook(&self, name: &str) -> Vec<(PluginId, Arc<Plugin>)> {
        let mut processes = self.processes();
        processes.retain(|(_, plugin)| plugin.has_hook(name));
        processes
    }

    /// Those that have a process, in the order of their ids.
    pub(crate) fn processes(&self) -> Vec<(PluginId, Arc<Plugin>)> {
        let running = lock(&self.running);
        let processes = running.iter().filter_map(|(id, loaded)| {
            let (plugin, _) = loaded.process.as_ref()?;
            Some((id.clone(), Arc::clone(plugin)))
        });
        processes.collect()
    }

    /// Those who want to be asked when an agent opens, in the order of their ids. Each start of a plugin has a number.
    pub fn openers(&self) -> Vec<(PluginId, u64)> {
        let running = lock(&self.running);
        let openers = running.iter().filter(|(_, loaded)| {
            let process = loaded.process.as_ref();
            process.is_some_and(|(plugin, _)| plugin.has_hook(OPENS))
        });
        openers
            .map(|(id, loaded)| (id.clone(), loaded.key))
            .collect()
    }

    /// The plugin, if it is still the one of this start.
    fn of_start(&self, id: &str, key: u64) -> Option<Arc<Plugin>> {
        let running = lock(&self.running);
        let loaded = running.get(&PluginId::new(id));
        let loaded = loaded.filter(|loaded| loaded.key == key)?;
        loaded
            .process
            .as_ref()
            .map(|(plugin, _)| Arc::clone(plugin))
    }

    /// Asks one plugin about an agent that opens.
    pub async fn before_open(&self, id: &str, key: u64, request: &Value) -> Result<Value, String> {
        let plugin = self.of_start(id, key);
        let plugin = plugin.ok_or_else(|| format!("Plugin is not available: {id}"))?;
        let answer = plugin.hook(OPENS, request.clone()).await;
        match answer.map_err(|error| error.to_string())? {
            Content::Json(answer) => accept(OPENS, request, answer.unwrap_or_default()),
            Content::Bytes(_) => accept(OPENS, request, Value::Null),
        }
    }

    /// Lets an agent use a tool of a plugin. What goes wrong is an answer for the agent too.
    pub async fn call_tool(
        &self,
        id: &str,
        key: u64,
        agent: Value,
        name: &str,
        input: Value,
    ) -> ToolAnswer {
        let Some(plugin) = self.of_start(id, key) else {
            return ToolAnswer::failed(format!("Plugin is not available: {id}"));
        };
        match plugin.call_tool(agent, name, input).await {
            Ok(Content::Json(answer)) => serde_json::from_value(answer.unwrap_or_default())
                .unwrap_or_else(|error| ToolAnswer::failed(error.to_string())),
            Ok(Content::Bytes(_)) => ToolAnswer::failed("The tool returned bytes".into()),
            Err(error) => ToolAnswer::failed(error.to_string()),
        }
    }

    /// The agent does not have the tools of this plugin any more, or of any if there is no name.
    pub fn detach_tools(&self, only: Option<(&str, u64)>, agent: &str) {
        let plugins: Vec<_> = match only {
            Some((id, key)) => self.of_start(id, key).into_iter().collect(),
            None => {
                let running = lock(&self.running);
                let processes = running
                    .values()
                    .filter_map(|loaded| loaded.process.as_ref());
                processes.map(|(plugin, _)| Arc::clone(plugin)).collect()
            }
        };
        for plugin in plugins {
            plugin.detach_tools(agent);
        }
    }

    /// Returns once no plugin is in the middle of starting again.
    pub async fn restarts_are_done(&self) {
        self.restarts.closed().await;
    }

    /// Tells all plugins that want to hear of it, and does not wait for them. What goes wrong is in their logs.
    pub fn tell_hook(&self, name: &'static str, event: &Value) {
        for (id, plugin) in self.with_hook(name) {
            let works = self.hooks.subscribe();
            let answer = plugin.hook(name, event.clone());
            let logs = Arc::clone(&self.logs);
            tokio::spawn(async move {
                if let Err(error) = answer.await {
                    let line = format!("Lifecycle hook {name} failed: {error}");
                    logs.add(&id, Stream::Stderr, line.as_bytes());
                }
                drop(works);
            });
        }
    }

    /// Lets all plugins that want to change this, one after another. An error says which plugin was against it.
    pub async fn before(&self, name: &'static str, mut request: Value) -> Result<Value, String> {
        self.needed_run().await?;
        for (id, plugin) in self.with_hook(name) {
            let failed = |why: String| format!("Plugin {id} {name} failed: {why}");
            let answer = plugin.hook(name, request.clone()).await;
            let answer = match answer.map_err(|error| failed(error.to_string()))? {
                Content::Json(answer) => answer.unwrap_or_default(),
                Content::Bytes(_) => Value::Null,
            };
            request = accept(name, &request, answer).map_err(failed)?;
            if name == "worktree.create.before" {
                let text = |field: &str| request[field].as_str().unwrap_or_default().to_owned();
                let (asked, repository) = (text("path"), text("repoRoot"));
                let home = std::env::home_dir();
                let path =
                    corso_git::destination(&asked, &repository, home.as_deref()).map_err(failed)?;
                request["path"] = path.into();
            }
        }
        Ok(request)
    }

    /// Waits until the plugins whose ids fit did what they do with this, one after another.
    pub async fn wait(
        &self,
        name: &'static str,
        event: &Value,
        fits: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let plugins = self.with_hook(name).into_iter();
        for (id, plugin) in plugins.filter(|(id, _)| fits(&id.to_string())) {
            let done = plugin.hook(name, event.clone()).await;
            done.map_err(|error| format!("Plugin {id} {name} failed: {error}"))?;
        }
        Ok(())
    }

    /// What the user should know before this workspace is archived. All plugins look at the same time.
    pub async fn archive_warnings(&self, workspace: Value) -> Vec<WorkspaceArchiveWarning> {
        const NAME: &str = "workspace.archive.before";
        let event = json!({ "workspace": workspace });
        let checks = self.with_hook(NAME).into_iter().map(|(id, plugin)| {
            let running = lock(&self.running);
            let name = running.get(&id).map(|loaded| loaded.name.clone());
            let by = WorkspaceArchiveWarningPlugin {
                name: name.unwrap_or_else(|| id.to_string()),
                id: id.to_string(),
            };
            let answer = plugin.hook(NAME, event.clone());
            async move {
                let answer = answer.await.map_err(|error| error.to_string());
                let found = answer.and_then(archive_check).unwrap_or_else(|error| {
                    let line = format!("Lifecycle hook {NAME} failed: {error}");
                    self.logs.add(&id, Stream::Stderr, line.as_bytes());
                    vec![Found {
                        message: format!("Couldn't check this workspace: {error}"),
                        code: Some("check_failed".into()),
                    }]
                });
                let warning = |found: Found| WorkspaceArchiveWarning {
                    message: found.message,
                    code: found.code,
                    params: None,
                    plugin: Some(by.clone()),
                };
                found.into_iter().map(warning).collect::<Vec<_>>()
            }
        });
        let checks: Vec<_> = checks.collect();
        join_all(checks).await.concat()
    }

    /// Returns once no plugin works on a hook any more.
    pub async fn hooks_are_done(&self) {
        self.hooks.closed().await;
    }

    /// `unknown` is for a plugin that is only for the app.
    fn process_of(&self, id: &PluginId, unknown: NoAnswer) -> Result<Arc<Plugin>, NotDone> {
        let running = lock(&self.running);
        let loaded = running.get(id);
        let loaded = loaded.ok_or_else(|| NotDone(format!("Plugin is not available: {id}")))?;
        let process = loaded.process.as_ref();
        process
            .map(|(plugin, _)| Arc::clone(plugin))
            .ok_or_else(|| not_done(unknown))
    }

    fn can_be_taken(&self, id: &PluginId) -> Result<(), NotDone> {
        let why = match id.as_str() {
            "paseo" => format!("Plugin ID \"{id}\" is reserved for Paseo"),
            name if PASEOS.contains(&name) || self.setup.built_in.contains(id) => {
                format!("Plugin ID \"{id}\" is reserved for a built-in plugin")
            }
            // It is also the name of a folder.
            _ if !id.is_valid() => format!("Invalid plugin ID: {id}"),
            _ => return Ok(()),
        };
        Err(NotDone(why))
    }

    fn ids(&self) -> Vec<PluginId> {
        let plugins = self.setup.settings.plugins();
        plugins.keys().map(PluginId::new).collect()
    }

    fn source(&self, id: &PluginId) -> Result<Value, NotDone> {
        let source = self.setup.settings.plugins().shift_remove(id.as_str());
        source.ok_or_else(|| NotDone(format!("Plugin is not configured: {id}")))
    }

    fn folder(&self, id: &PluginId) -> Result<String, NotDone> {
        let source = self.source(id)?;
        Ok(source["path"].as_str().unwrap_or_default().to_owned())
    }

    fn is_on(&self, id: &PluginId) -> bool {
        self.source(id).is_ok_and(|it| it["enabled"] != false)
    }

    fn is_running(&self, id: &PluginId) -> bool {
        lock(&self.running).contains_key(id)
    }

    /// Whether the user still wants it to run, which can change while it starts.
    fn may_run(&self, id: &PluginId) -> bool {
        !self.is_over.load(Ordering::SeqCst)
            && !self.is_blocked.load(Ordering::SeqCst)
            && !lock(&self.leaving).contains_key(id)
            && self.setup.settings.runs_plugins()
            && self.is_on(id)
    }

    async fn item(&self, id: &PluginId) -> Result<PluginListItem, NotDone> {
        let mut all = self.list().await.into_iter();
        let item = all.find(|item| item.id == id.as_str());
        item.ok_or_else(|| NotDone(format!("Plugin is not configured: {id}")))
    }

    fn tell(&self, id: &PluginId) {
        self.setup.updates.publish(Event::Plugin(id.to_string()));
    }

    fn log(&self, id: &PluginId, stream: Stream, text: &str) {
        self.logs
            .add(id, stream, format!("[paseo] {text}").as_bytes());
    }

    async fn change(
        &self,
        id: &PluginId,
        change: impl FnOnce(Option<Value>) -> Result<Option<Value>, String>,
    ) -> Result<(), NotDone> {
        let changed = self.setup.settings.change_plugin(id.as_str(), change);
        if changed.await.map_err(not_done)? {
            self.setup.updates.publish(Event::Settings);
        }
        Ok(())
    }

    async fn change_own(
        &self,
        id: &PluginId,
        change: impl FnOnce(&mut Map<String, Value>),
    ) -> Result<(), NotDone> {
        let change = |before| match before {
            Some(Value::Object(mut own)) => {
                change(&mut own);
                Ok(Some(own.into()))
            }
            _ => Err(format!("Plugin is not configured: {id}")),
        };
        self.change(id, change).await
    }

    fn leave(&self, id: &PluginId) -> Leaving<'_> {
        let key = self.count.fetch_add(1, Ordering::Relaxed);
        let (told, hears) = watch::channel(());
        lock(&self.leaving).insert(id.clone(), (key, hears));
        Leaving {
            plugins: self,
            id: id.clone(),
            key,
            _told: told,
        }
    }

    async fn wait_for_leaving(&self, id: &PluginId) {
        loop {
            let leaving = lock(&self.leaving).get(id).cloned();
            let Some((_, hears)) = leaving else { return };
            gone(hears).await;
        }
    }

    /// Starts it if it is on and does not run. What goes wrong is only noted.
    async fn start_quietly(self: &Arc<Self>, id: &PluginId) {
        if self.may_run(id) && !self.is_running(id) {
            lock(&self.errors).remove(id);
            if let Err(error) = self.start_one(id).await
                && self.may_run(id)
            {
                lock(&self.errors).insert(id.clone(), error.0);
            }
        }
    }

    async fn start_or_say(self: &Arc<Self>, id: &PluginId) -> Result<(), NotDone> {
        let started = self.start_one(id).await;
        if let Err(error) = &started
            && self.may_run(id)
        {
            lock(&self.errors).insert(id.clone(), error.0.clone());
            self.tell(id);
        }
        started
    }

    async fn start_one(self: &Arc<Self>, id: &PluginId) -> Result<(), NotDone> {
        self.start_from(id, &self.folder(id)?).await
    }

    async fn start_from(self: &Arc<Self>, id: &PluginId, folder: &str) -> Result<(), NotDone> {
        if self.is_running(id) {
            return Err(NotDone(format!("Plugin is already running: {id}")));
        }
        self.log(id, Stream::Stdout, "Loading plugin");
        let loaded = self.load(id, folder).await.inspect_err(|error| {
            let text = format!("Plugin failed to load: {error}");
            self.log(id, Stream::Stderr, &text);
        })?;
        let unwanted = {
            // Whoever turns it off changes the settings first and looks here then, so one of the two sees the other.
            let mut running = lock(&self.running);
            if !self.may_run(id) {
                Some((loaded, cancelled(id)))
            } else {
                self.log(id, Stream::Stdout, "Plugin ready");
                let tunnels = &self.setup.tunnels;
                let registered = self.register_providers(&loaded);
                let registered = registered.and_then(|()| {
                    let registered = tunnels.register(loaded.tunnel_providers());
                    registered.map_err(not_done)
                });
                match registered {
                    Ok(()) => {
                        running.insert(id.clone(), loaded);
                        None
                    }
                    Err(error) => Some((loaded, error)),
                }
            }
        };
        if let Some((loaded, why)) = unwanted {
            self.end(id, loaded).await;
            return Err(why);
        }
        if self.setup.providers.has_of(id) {
            self.setup.server.providers_changed().await;
        }
        Ok(())
    }

    fn register_providers(&self, loaded: &Loaded) -> Result<(), NotDone> {
        let Some((plugin, _)) = &loaded.process else {
            return Ok(());
        };
        let (way, offers) = (&plugin.way, &plugin.ready.providers);
        let added = self
            .setup
            .providers
            .add(&loaded.folder, way, loaded.key, offers);
        added.map_err(NotDone)
    }

    /// The AI providers of this plugin are gone. Agents keep theirs when the daemon ends.
    async fn forget_providers(&self, id: &PluginId) {
        let had_some = self.setup.providers.remove(id);
        if had_some && !self.is_over.load(Ordering::SeqCst) {
            self.setup.server.providers_changed().await;
        }
    }

    async fn load(self: &Arc<Self>, id: &PluginId, folder: &str) -> Result<Loaded, NotDone> {
        let folder = resolved(folder);
        let compiled = self.compiler.compile(&folder, &self.setup.version).await;
        let compiled = compiled.map_err(not_done)?;
        if !self.may_run(id) {
            return Err(cancelled(id));
        }
        let bundle = compiled.client_bundle.unwrap_or_default();
        let key = self.count.fetch_add(1, Ordering::Relaxed);
        let process = match (compiled.server_bundle, &self.host) {
            (Some(server), Some(host)) => {
                Some(self.run(id, key, &folder, host.plugin(server)).await?)
            }
            _ => None,
        };
        let name = compiled.manifest.name;
        Ok(Loaded {
            key,
            name: name.unwrap_or_else(|| id.to_string()),
            folder,
            client: ClientPart {
                id: id.to_string(),
                hash: hash(&bundle),
                bundle,
                requirements: compiled.manifest.requirements,
            },
            process,
        })
    }

    /// Starts its process, and keeps what it prints from then on.
    async fn run(
        self: &Arc<Self>,
        id: &PluginId,
        key: u64,
        folder: &Path,
        launch: Launch,
    ) -> Result<(Arc<Plugin>, watch::Receiver<()>), NotDone> {
        let settings = self.setup.settings_folder.join(id.as_str());
        let first = Initialize {
            plugin_id: id.to_string(),
            app_version: self.setup.version.clone(),
            plugin_directory: folder.to_string_lossy().into_owned(),
            settings_directory: Some(settings.to_string_lossy().into_owned()),
        };
        let (notes, mut noted) = mpsc::unbounded_channel();
        let (told, is_over) = watch::channel(());
        let (own, name) = (Arc::downgrade(self), id.clone());
        let logs = Arc::clone(&self.logs);
        tokio::spawn(async move {
            let _told = told;
            let mut lines = Lines::default();
            while let Some(note) = noted.recv().await {
                match note {
                    Note::Printed(stream, text) => {
                        lines.take(stream, &text, |line| logs.add(&name, stream, line));
                    }
                    Note::Line(stream, text) => logs.add(&name, stream, text.as_bytes()),
                    Note::Settings(settings) => {
                        if let Some(own) = own.upgrade() {
                            let plugin = name.to_string();
                            let changed = Event::PluginSettings { plugin, settings };
                            own.setup.updates.publish(changed);
                        }
                    }
                    Note::Tunnels => {
                        if let Some(own) = own.upgrade() {
                            own.follow_tunnels(&name, key);
                        }
                    }
                    Note::Ended => break,
                }
            }
            for (stream, line) in lines.end() {
                logs.add(&name, stream, &line);
            }
            if let Some(own) = own.upgrade() {
                own.ended(&name, key).await;
            }
        });
        let server = Arc::clone(&self.setup.server);
        let plugin = Plugin::start(id.clone(), launch, first, server, notes);
        Ok((Arc::new(plugin.await.map_err(not_done)?), is_over))
    }

    /// A plugin has other tunnel providers now.
    fn follow_tunnels(&self, id: &PluginId, key: u64) {
        // One that is not here yet is asked for them later.
        let running = lock(&self.running);
        let Some(loaded) = running.get(id).filter(|loaded| loaded.key == key) else {
            return;
        };
        let (tunnels, name) = (Arc::clone(&self.setup.tunnels), id.to_string());
        let close = tunnels.replace_of(&name, loaded.tunnel_providers());
        drop(running);
        tokio::spawn(close);
    }

    /// A plugin's process is gone. That is a failure if nobody wanted it.
    async fn ended(&self, id: &PluginId, key: u64) {
        let gone = {
            let mut running = lock(&self.running);
            let is_it = running.get(id).is_some_and(|loaded| loaded.key == key);
            is_it.then(|| {
                self.setup.tunnels.forget_of(id.as_str());
                running.remove(id)
            })
        };
        if gone.is_some() {
            let why = format!("Plugin process exited: {id}");
            lock(&self.errors).insert(id.clone(), why.clone());
            let is_over = self.is_over.load(Ordering::SeqCst);
            if self.has_started.load(Ordering::SeqCst) && !is_over && self.is_needed(id) {
                self.fail(id, &why);
            }
            self.forget_providers(id).await;
            self.tell(id);
        }
    }

    async fn stop_one(&self, id: &PluginId) {
        let loaded = lock(&self.running).remove(id);
        if let Some(loaded) = loaded {
            self.end(id, loaded).await;
        }
    }

    async fn stop_all(&self) {
        let running = std::mem::take(&mut *lock(&self.running));
        self.end_all(running).await;
    }

    async fn end_all(&self, running: BTreeMap<PluginId, Loaded>) {
        let ends = running
            .into_iter()
            .map(async |(id, loaded)| self.end(&id, loaded).await);
        join_all(ends).await;
    }

    async fn end(&self, id: &PluginId, loaded: Loaded) {
        self.setup.tunnels.replace_of(id.as_str(), vec![]).await;
        self.log(id, Stream::Stdout, "Stopping plugin");
        if let Some((plugin, _)) = &loaded.process {
            plugin.close_providers();
        }
        self.forget_providers(id).await;
        if let Some((plugin, is_over)) = loaded.process {
            plugin.stop().await;
            gone(is_over).await;
        }
        self.log(id, Stream::Stdout, "Plugin stopped");
    }
}

/// What a list shows of a plugin's manifest. Nothing if that is wrong, which only the start of the plugin tells.
async fn shown_of_manifest(folder: &Path) -> Vec<(&'static str, Value)> {
    let text = tokio::fs::read(folder.join("paseo-plugin.json")).await;
    let manifest: Value = text
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    let text = |name: &str| {
        let text = manifest[name].as_str().map(str::trim);
        text.filter(|text| !text.is_empty()).map(Value::from)
    };
    let media = manifest["media"].as_array().cloned().map(Value::from);
    let shown = [
        ("name", text("name")),
        ("description", text("description")),
        ("icon", text("icon")),
        ("media", media),
    ];
    let shown = shown.into_iter();
    shown.filter_map(|(name, it)| Some((name, it?))).collect()
}

fn these_plugins(ids: &[PluginId]) -> &'static str {
    match ids {
        [_] => "Required plugin",
        _ => "Required plugins",
    }
}

/// What the user can enter if the daemon does not start because of these.
fn way_out(ids: &[PluginId]) -> String {
    let id = match ids {
        [id] => id.as_str(),
        _ => "<id>",
    };
    format!("paseo plugin unrequire {id} --offline")
}

fn taken(id: &PluginId) -> String {
    format!("Plugin ID \"{id}\" is already configured; choose another ID with --id")
}

fn cancelled(id: &PluginId) -> NotDone {
    NotDone(format!("Plugin start cancelled: {id}"))
}

fn hash(bundle: &str) -> String {
    let hash = Sha256::digest(bundle);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The whole path, without `.` and `..`. Links stay as they are.
pub(crate) fn resolved(folder: &str) -> PathBuf {
    let whole = std::path::absolute(folder).unwrap_or_else(|_| folder.into());
    let mut path = PathBuf::new();
    for part in whole.components() {
        match part {
            Component::ParentDir => {
                path.pop();
            }
            part => path.push(part),
        }
    }
    path
}
