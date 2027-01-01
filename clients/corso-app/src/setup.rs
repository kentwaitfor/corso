//! The setup that opens over a daemon without projects, at the first start of the app.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use corso_client::connection::State;
use corso_client::daemon_config::unchanged;
use corso_client::directory::Progress;
use corso_client::projects::NewProject;
use corso_devices::Access;
use corso_devices_view::{Devices, Reach};
use corso_network::{Client, Status};
use corso_protocol::{
    MutableDaemonConfig, MutableDaemonConfigPatch, MutableDaemonConfigPatchMcp,
    MutableDaemonToolsConfigPatch, ProjectSuggestion, ProjectSuggestionsRequest,
};
use corso_settings_view::{Choices, CommandLine, SkillsForSetup, turn_command};
use corso_setup::{Host, RECORD, Record, Suggestion, Visit};
use corso_setup_view::{FirstSetup, SetupEvent, Wanted, names::SETUP};
use corso_ui::content::Picture;
use corso_ui::shell::{Asked, Shell};
use corso_ui::storage::Storage;
use corso_ui::toast::{self, Toast};
use gpui::prelude::*;
use gpui::{AnyView, App, AsyncApp, Context, Entity, SharedString, Task, WeakEntity, Window};

use crate::adding::reason;
use crate::devices::{RemoteDevices, access};
use crate::hosts::{Hosts, now};
use crate::icons::folder_icon;
use crate::project_config::projects;

/// The feature of daemons that keep the tools apart from their server for MCP.
const HAS_TOOLS: &str = "daemonToolsConfig";

/// The feature of daemons that know in which folders the user worked.
const SUGGESTS: &str = "projectSuggestions";

/// Leads the setup. The daemon that it is for is the first one that the app knows.
pub(crate) struct Guide {
    shell: WeakEntity<Shell>,
    setup: Entity<FirstSetup>,
    /// How a phone gets to the daemon.
    devices: Entity<Devices>,
    hosts: Entity<Hosts>,
    storage: Rc<dyn Storage>,
    client: Option<Client>,
    skills: SkillsForSetup,
    command: Option<Rc<dyn CommandLine>>,
    /// The folders of the daemon's projects.
    projects: Vec<SharedString>,
    /// The folders whose icon was asked for.
    pictured: HashSet<String>,
    /// Asks for suggestions while the setup is open.
    suggesting: Option<Task<()>>,
    _projects: Option<Task<()>>,
    /// Whether the daemon is there, and what it lets this app do.
    _reach: Option<Task<()>>,
}

impl Guide {
    pub(crate) fn new(
        shell: &Entity<Shell>,
        choices: Entity<Choices>,
        (providers, skills): (AnyView, SkillsForSetup),
        hosts: Entity<Hosts>,
        storage: Rc<dyn Storage>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let record = storage.read(RECORD).and_then(|text| Record::read(&text));
        // As in Paseo, a phone app is set up from a computer.
        let is_done = cfg!(target_os = "ios") || record.is_some();
        let devices = cx.new(|cx| Devices::new(shell, cx));
        let setup = {
            let parts = (skills.clone(), devices.clone());
            cx.new(|cx| FirstSetup::new(is_done, choices, providers, parts, window, cx))
        };
        let shell = shell.downgrade();
        cx.new(|cx| {
            cx.subscribe_in(&setup, window, Self::hear).detach();
            Self {
                shell,
                setup,
                devices,
                hosts,
                storage,
                client: None,
                skills,
                command: None,
                projects: vec![],
                pictured: HashSet::new(),
                suggesting: None,
                _projects: None,
                _reach: None,
            }
        })
    }

    /// The setup offers this command too.
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    pub(crate) fn set_command(&mut self, command: Rc<dyn CommandLine>, cx: &mut Context<Self>) {
        self.command = Some(command);
        self.setup.update(cx, |setup, _| setup.offer_command());
    }

    /// Whether the setup may still open. Until then the logo stays, so that nobody sees an empty
    /// app before it.
    pub(crate) fn is_deciding(&self, cx: &App) -> bool {
        self.setup.read(cx).is_deciding()
    }

    /// Shows it once more, from its first step.
    pub(crate) fn reopen(&self, cx: &mut Context<Self>) {
        self.setup.update(cx, FirstSetup::reopen);
    }

    /// The setup is for this daemon from now on.
    pub(crate) fn follow(&mut self, client: Client, cx: &mut Context<Self>) {
        let mut directory = client.directory();
        // The last step needs its settings.
        drop(client.daemon_config());
        self._reach = Some(self.follow_reach(&client, cx));
        self.client = Some(client);
        self.pictured.clear();
        if self.setup.read(cx).is_open() {
            self.suggest(cx);
        }
        self._projects = Some(cx.spawn(async move |guide, cx| {
            let mut next = Some(directory.shown());
            while let Some(shown) = next {
                let all = projects("", "", &shown).all;
                let folders: Vec<_> = all.into_iter().map(|project| project.root).collect();
                let told = guide.update(cx, |guide, cx| {
                    guide.look(folders, &shown.workspaces_progress, cx);
                });
                if told.is_err() {
                    break;
                }
                next = directory.changed().await;
            }
        }));
    }

    fn follow_reach(&self, client: &Client, cx: &mut Context<Self>) -> Task<()> {
        let store = RemoteDevices::store(client, &self.hosts);
        self.devices
            .update(cx, |devices, cx| devices.set_store(Some(store), cx));
        let devices = self.devices.downgrade();
        let client = client.clone();
        cx.spawn(async move |_, cx| {
            let mut seen = reach(&client.status());
            loop {
                let (reach_now, access) = seen;
                let told = devices.update(cx, |devices, cx| {
                    devices.set_access(access, reach_now, cx);
                });
                if told.is_err() {
                    break;
                }
                let Some(status) = client.until(|status| reach(status) != seen).await else {
                    break;
                };
                seen = reach(&status);
            }
        })
    }

    fn look(&mut self, projects: Vec<SharedString>, progress: &Progress, cx: &mut Context<Self>) {
        let is_ready = matches!(progress, Progress::Ready);
        let host = Host {
            is_connected: true,
            has_projects: is_ready.then_some(!projects.is_empty()),
        };
        self.projects.clone_from(&projects);
        self.setup.update(cx, |setup, cx| {
            setup.set_projects(projects, cx);
            setup.look_at(host, cx);
        });
        self.picture_projects(cx);
        if !self.is_deciding(cx) || matches!(progress, Progress::Failed(_)) {
            let _ = self.shell.update(cx, |shell, cx| shell.start(cx));
        }
    }

    fn hear(
        &mut self,
        setup: &Entity<FirstSetup>,
        event: &SetupEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SetupEvent::Opened => {
                let setup = setup.clone();
                let _ = self.shell.update(cx, |shell, cx| {
                    shell.open_sheet(SETUP, setup, window, cx);
                });
                self.picture_projects(cx);
                self.suggest(cx);
            }
            SetupEvent::AddProject => {
                let _ = self.shell.update(cx, |_, cx| cx.emit(Asked::AddProject));
            }
            SetupEvent::Apply { wanted, visit } => self.apply(*wanted, *visit, window, cx),
            SetupEvent::AddFolders { roots, visit } => self.add(roots.clone(), *visit, cx),
            SetupEvent::Completed => {
                self.suggesting = None;
                self.storage.write(RECORD, &Record::new(now()).to_text());
            }
        }
    }

    /// Asks each provider on its own in which folders the user worked, for as long as the setup is
    /// open. One that can't answer adds nothing.
    fn suggest(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let can = |client: &Client| {
            let server = client.status().server;
            server.is_some_and(|server| server.can(SUGGESTS))
        };
        let setup = self.setup.clone();
        if can(&client) {
            setup.update(cx, |setup, cx| setup.suggest(jiff::Timestamp::now(), cx));
        }
        self.suggesting = Some(cx.spawn(async move |guide, cx| {
            let mut providers = client.providers(None);
            let mut asked = vec![];
            while let Some(told) = providers.changed().await {
                let Ok(catalog) = told else { continue };
                if !can(&client) {
                    continue;
                }
                let enabled = catalog.iter().filter(|own| own.enabled != Some(false));
                let enabled = enabled.map(|own| own.provider.clone()).collect();
                let new = setup.update(cx, |setup, cx| {
                    setup.suggest(jiff::Timestamp::now(), cx);
                    setup.set_suggesting(enabled, cx)
                });
                asked.extend(new.into_iter().map(|provider| {
                    let (client, guide) = (client.clone(), guide.clone());
                    cx.spawn(async move |cx| {
                        let found = folders_of(&client, &provider).await;
                        let _ = guide.update(cx, |guide, cx| guide.offer(&provider, found, cx));
                    })
                }));
            }
        }));
    }

    fn offer(&mut self, provider: &str, found: Vec<Suggestion>, cx: &mut Context<Self>) {
        self.picture(found.iter().map(|own| own.root.clone()).collect(), cx);
        self.setup
            .update(cx, |setup, cx| setup.suggested(provider, found, cx));
    }

    /// Nobody sees them while the setup is closed.
    fn picture_projects(&mut self, cx: &mut Context<Self>) {
        if self.setup.read(cx).is_open() {
            self.picture(self.projects.iter().map(ToString::to_string).collect(), cx);
        }
    }

    /// Asks for the icons of these folders, each only once.
    fn picture(&mut self, roots: Vec<String>, cx: &mut Context<Self>) {
        let Some(client) = &self.client else { return };
        for root in roots {
            if !self.pictured.insert(root.clone()) {
                continue;
            }
            let (client, setup) = (client.clone(), self.setup.downgrade());
            let renderer = cx.svg_renderer();
            cx.spawn(async move |_, cx| {
                // Without an icon the letter stays.
                let Ok(Some(icon)) = folder_icon(&client, root.clone()).await else {
                    return;
                };
                let picture = cx.background_spawn(async move {
                    let bytes = icon.bytes();
                    bytes.map_or(Picture::Unavailable, |bytes| {
                        Picture::read(bytes, &renderer)
                    })
                });
                let picture = picture.await;
                let _ = setup.update(cx, |setup, cx| setup.set_icon(root, picture, cx));
            })
            .detach();
        }
    }

    /// One after the other, so that they come into the list in the order that the user sees.
    fn add(&self, roots: Vec<String>, visit: Visit, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let setup = self.setup.downgrade();
        cx.spawn(async move |_, cx| {
            let mut failures = HashMap::new();
            for root in roots {
                let added = match &client {
                    Some(client) => client.add_project(&NewProject::Folder(root.clone())).await,
                    None => return,
                };
                if let Err(why) = added {
                    failures.insert(root, reason(why));
                }
            }
            // The app may be closed by now.
            let _ = setup.update(cx, |setup, cx| setup.folders_added(visit, failures, cx));
        })
        .detach();
    }

    fn apply(&self, wanted: Wanted, visit: Visit, window: &mut Window, cx: &mut Context<Self>) {
        let skills = self.skills.apply(window, cx);
        let command = self.command.clone().zip(wanted.command);
        let command = cx.spawn(async move |_, cx| match command {
            Some((command, is_wanted)) => use_command(command.as_ref(), is_wanted, cx).await,
            None => true,
        });
        let client = self.client.clone();
        let setup = self.setup.downgrade();
        cx.spawn(async move |_, cx| {
            let has_worked = match client {
                Some(client) => turn_tools(&client, wanted.tools).await,
                None => false,
            };
            if !has_worked {
                cx.update(|cx| toast::show(Toast::error("Unable to update tools."), cx));
            }
            let has_worked = skills.await && has_worked;
            let has_worked = command.await && has_worked;
            // The app may be closed by now.
            let _ = setup.update(cx, |setup, cx| {
                setup.applied(visit, has_worked, cx);
            });
        })
        .detach();
    }
}

/// Nothing if the provider can't read its history.
async fn folders_of(client: &Client, provider: &str) -> Vec<Suggestion> {
    let asked = ProjectSuggestionsRequest {
        r#type: Default::default(),
        request_id: String::new(),
        providers: Some(vec![provider.into()]),
        since: None,
        limit: None,
    };
    let answer = client.ask(asked).await;
    let found = answer.map(|answer| answer.payload.suggestions.clone());
    let read = |own: ProjectSuggestion| Suggestion {
        root: own.root_path,
        name: own.display_name,
        sessions: own.session_count,
        last_used: own.last_activity_at,
    };
    found.unwrap_or_default().into_iter().map(read).collect()
}

/// Whether the daemon is there, and what it lets this app do.
fn reach(status: &Status) -> (Reach, Access) {
    let access = status.server.as_deref().map(access).unwrap_or_default();
    let reach = match status.state {
        State::Connected => Reach::Online,
        _ => Reach::Offline,
    };
    (reach, access)
}

/// False if it can't be installed or removed. A command that somebody else put there may stay.
async fn use_command(command: &dyn CommandLine, is_wanted: bool, cx: &mut AsyncApp) -> bool {
    let found = cx.update(|cx| command.look(cx)).await;
    if found == Ok(is_wanted) {
        return true;
    }
    let turned = cx.update(|cx| turn_command(command, is_wanted, cx)).await;
    turned.is_some_and(|is_there| is_there || !is_wanted)
}

/// False if the daemon did not do it, or did not tell its settings yet.
async fn turn_tools(client: &Client, is_on: bool) -> bool {
    let server = client.status().server;
    let has_tools = server.is_some_and(|server| server.can(HAS_TOOLS));
    if client.daemon_config().shown().config.is_none() {
        return false;
    }
    let changed = client.change_daemon_config(move |config| patch(config, is_on, has_tools));
    changed.await.is_ok()
}

/// What to write, if the tools are not like that already. Which of them there are is up to the
/// settings.
fn patch(
    config: &MutableDaemonConfig,
    is_on: bool,
    has_tools: bool,
) -> Option<MutableDaemonConfigPatch> {
    let tools = config.tools.as_ref().map(|tools| tools.enabled);
    if tools.unwrap_or(config.mcp.inject_into_agents) == is_on {
        return None;
    }
    let mut patch = unchanged();
    if has_tools {
        patch.tools = Some(MutableDaemonToolsConfigPatch {
            enabled: Some(is_on),
            groups: None,
            extra: Default::default(),
        });
    } else {
        patch.mcp = Some(MutableDaemonConfigPatchMcp {
            inject_into_agents: Some(is_on),
            extra: Default::default(),
        });
    }
    Some(patch)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn written(config: Value, is_on: bool, has_tools: bool) -> Value {
        let mut whole = json!({
            "mcp": { "injectIntoAgents": true },
            "browserTools": { "enabled": false },
            "providers": {},
            "metadataGeneration": { "providers": [] },
            "autoArchiveAfterMerge": false,
            "enableTerminalAgentHooks": false,
            "appendSystemPrompt": "",
        });
        let whole_fields = whole.as_object_mut().unwrap();
        whole_fields.extend(config.as_object().unwrap().clone());
        let config = serde_json::from_value(whole).expect("settings");
        serde_json::to_value(patch(&config, is_on, has_tools)).unwrap()
    }

    #[test]
    fn only_the_main_switch_is_written_and_only_if_it_changes() {
        let on = json!({ "tools": { "enabled": true, "groups": { "browser": true } } });
        assert_eq!(written(on.clone(), true, true), Value::Null);
        assert_eq!(
            written(on, false, true),
            json!({ "tools": { "enabled": false } })
        );
        let old = json!({ "mcp": { "injectIntoAgents": false } });
        assert_eq!(written(old.clone(), false, false), Value::Null);
        assert_eq!(
            written(old, true, false),
            json!({ "mcp": { "injectIntoAgents": true } })
        );
    }
}
