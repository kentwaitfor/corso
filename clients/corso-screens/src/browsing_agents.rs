//! What agents do with the web pages of a window.
//!
//! Each window offers itself to each of its daemons, as in Paseo. Nobody is asked here: whether agents may browse at all
//! is a setting of the daemon. An agent only gets to the tabs of its own workspace on that daemon, and of those only to
//! the ones whose page this window has opened.

use std::path::PathBuf;

use corso_browser::{AgentTab, AgentWindow, BrowserId, Failure, HostName, Routing};
use corso_browser_view::{Done, Shot, Turn};
use corso_protocol::{
    BrowserAutomationBackResult, BrowserAutomationCloseTabResult, BrowserAutomationCommand,
    BrowserAutomationExecuteRequest, BrowserAutomationExecuteResponsePayload,
    BrowserAutomationForwardResult, BrowserAutomationListTabsResult,
    BrowserAutomationNavigateResult, BrowserAutomationNewTabResult, BrowserAutomationReloadResult,
    BrowserAutomationResizeResult, BrowserAutomationResult as Outcome,
    BrowserAutomationScreenshotResult, BrowserAutomationTabInfo, BrowserHostRegisterRequest,
    BrowserHostRegisterRequestSupportedCommandsItem as Supported,
};
use corso_workspaces::{HostId, Subject, Tabs, WorkspaceKey};
use gpui::{App, Context, Global, Task, Window};
use jiff::Timestamp;
use uuid::Uuid;

use crate::daemon::{Daemon, Hear};
use crate::screens::Screens;

mod using;
mod words;

/// Lets the agents of a daemon use the web pages of a window.
pub trait LetsAgentsBrowse {
    /// Tells what they ask for, until the task is dropped.
    fn let_agents_browse(
        &self,
        lender: BrowserHostRegisterRequest,
        hear: Hear<BrowserAutomationExecuteRequest>,
        cx: &mut App,
    ) -> Task<()>;
    fn answer_agent(&self, payload: BrowserAutomationExecuteResponsePayload);
}

/// What the app can do for them. A daemon tells an agent that anything else is not supported.
const SUPPORTED: [Supported; 22] = [
    Supported::ListTabs,
    Supported::NewTab,
    Supported::Navigate,
    Supported::Back,
    Supported::Forward,
    Supported::Reload,
    Supported::Screenshot,
    Supported::Resize,
    Supported::CloseTab,
    Supported::Wait,
    Supported::Type,
    Supported::Keypress,
    Supported::Scroll,
    Supported::Evaluate,
    Supported::Logs,
    Supported::Snapshot,
    Supported::Click,
    Supported::Fill,
    Supported::Select,
    Supported::Hover,
    Supported::Drag,
    Supported::Upload,
];

/// The daemon does not send what the app has not offered.
const NOT_SUPPORTED: &str = "This browser command is not supported by the desktop app.";

const NO_PLACE: &str = "Browser automation requires a server and workspace context.";
const NO_PLACE_TO_OPEN: &str = "Cannot create a browser tab without a workspace context.";
const NO_PLACE_TO_CLOSE: &str = "Cannot close a browser tab without a workspace context.";
const NO_PLACE_TO_RESIZE: &str = "Cannot resize a browser tab without a workspace context.";

/// The computer that the windows are on, as agents hear of it.
struct Computer {
    name: String,
    /// Tells two apps on the same computer apart.
    code: String,
    windows: usize,
}

impl Global for Computer {}

impl Computer {
    fn new(name: &str) -> Self {
        let name = name.strip_suffix(".local").unwrap_or(name).trim();
        let name: String = name.chars().take(120).collect();
        let code = Uuid::new_v4().simple().to_string();
        Self {
            name: if name.is_empty() {
                "Desktop".into()
            } else {
                name
            },
            code: code[..6].to_uppercase(),
            windows: 0,
        }
    }
}

/// Says what this computer is called, before the first window opens.
pub fn call_computer(name: &str, cx: &mut App) {
    cx.set_global(Computer::new(name));
}

/// A window, as a daemon knows it.
pub(crate) struct Lender {
    label: String,
    instance: String,
}

impl Lender {
    pub(crate) fn new(cx: &mut App) -> Self {
        if !cx.has_global::<Computer>() {
            call_computer("", cx);
        }
        let computer = cx.global_mut::<Computer>();
        computer.windows += 1;
        let Computer {
            name,
            code,
            windows,
        } = computer;
        Self {
            label: format!("{name} · Window {windows} ({code})"),
            instance: Uuid::new_v4().to_string(),
        }
    }

    fn offer(&self) -> BrowserHostRegisterRequest {
        BrowserHostRegisterRequest {
            r#type: Default::default(),
            request_id: String::new(),
            host_kind: "desktop app".into(),
            label: Some(self.label.clone()),
            instance_id: Some(self.instance.clone()),
            supported_commands: SUPPORTED.to_vec(),
        }
    }
}

type Coming = Task<Done<Outcome>>;

fn failed(failure: Failure) -> Coming {
    Task::ready(Err(failure).into())
}

fn done(result: Outcome) -> Coming {
    Task::ready(Ok(result).into())
}

fn told<T: 'static>(
    task: Task<Done<T>>,
    tell: impl FnOnce(T) -> Outcome + 'static,
    cx: &App,
) -> Coming {
    cx.spawn(async move |_| {
        let Done { result, dialogs } = task.await;
        let result = result.map(tell);
        Done { result, dialogs }
    })
}

/// The tab as agents have it that use this window.
fn for_agents(id: BrowserId, cx: &Context<Screens>) -> AgentTab {
    let window = AgentWindow(cx.entity_id().as_u64());
    AgentTab { id, window }
}

/// A side of a page, in its own units.
fn side(asked: i64) -> u32 {
    u32::try_from(asked.max(1)).unwrap_or(u32::MAX)
}

impl Screens {
    /// Lets the agents of a daemon use the pages of this window for as long as the task is there.
    pub(crate) fn lend_pages(
        &self,
        host: &HostId,
        daemon: &dyn Daemon,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        if !self.browsing.is_possible(cx) {
            return Task::ready(());
        }
        let (window, screens, host) = (self.window, cx.weak_entity(), host.clone());
        let hear = move |asked: BrowserAutomationExecuteRequest, cx: &mut App| {
            let (screens, host) = (screens.clone(), host.clone());
            cx.defer(move |cx| {
                // Without the window there is nobody to answer. The daemon knows that it is gone.
                let _ = window.update(cx, |_, window, cx| {
                    screens.update(cx, |screens, cx| {
                        screens.serve_agent(host, asked, window, cx);
                    })
                });
            });
        };
        daemon.let_agents_browse(self.browsing.lender.offer(), Box::new(hear), cx)
    }

    fn serve_agent(
        &mut self,
        host: HostId,
        asked: BrowserAutomationExecuteRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(daemon) = self.hosts.daemon(&host).cloned() else {
            return;
        };
        let workspace = asked.workspace_id.as_deref().map(str::trim);
        let workspace = workspace.filter(|id| !id.is_empty());
        let place = workspace.map(|id| WorkspaceKey {
            host,
            id: id.into(),
        });
        let from = asked.cwd.as_deref().map(str::trim);
        let from = from.filter(|from| !from.is_empty()).map(PathBuf::from);
        let outcome = self.perform(asked.command, place, from, window, cx);
        let request = asked.request_id;
        cx.spawn(async move |_, _| daemon.answer_agent(words::answer(request, outcome.await)))
            .detach();
    }

    fn perform(
        &mut self,
        command: BrowserAutomationCommand,
        place: Option<WorkspaceKey>,
        from: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Coming {
        use BrowserAutomationCommand as Command;
        match command {
            Command::NewTab(new) => match place {
                Some(place) => {
                    self.open_for_agent(place, new.args.and_then(|args| args.url), window, cx)
                }
                None => failed(Failure::unsupported(NO_PLACE_TO_OPEN)),
            },
            Command::CloseTab(close) => match place {
                Some(place) => {
                    let id = BrowserId(close.args.browser_id);
                    match self.close_for_agent(&place, &id, window, cx) {
                        true => done(Outcome::CloseTab(Box::new(
                            BrowserAutomationCloseTabResult {
                                command: Default::default(),
                                browser_id: id.0,
                            },
                        ))),
                        false => failed(Failure::no_tab(&id)),
                    }
                }
                None => failed(Failure::unsupported(NO_PLACE_TO_CLOSE)),
            },
            Command::Resize(resize) => match place {
                Some(place) => {
                    let args = resize.args;
                    let size = (side(args.width), side(args.height));
                    self.resize_for_agent(&place, &BrowserId(args.browser_id), size, cx)
                }
                None => failed(Failure::denied(NO_PLACE_TO_RESIZE)),
            },
            command => match place {
                Some(place) => self.use_page(command, &place, from, cx),
                None => failed(Failure::denied(NO_PLACE)),
            },
        }
    }

    /// What needs a tab with a page, and the list of those.
    fn use_page(
        &mut self,
        command: BrowserAutomationCommand,
        place: &WorkspaceKey,
        from: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Coming {
        use BrowserAutomationCommand as Command;
        let id = match &command {
            Command::ListTabs(_) => {
                return done(Outcome::ListTabs(Box::new(self.list_for_agent(place, cx))));
            }
            Command::Navigate(own) => &own.args.browser_id,
            Command::Back(own) => &own.args.browser_id,
            Command::Forward(own) => &own.args.browser_id,
            Command::Reload(own) => &own.args.browser_id,
            Command::Screenshot(own) => &own.args.browser_id,
            command => match using::page_of(command) {
                Some(id) => id,
                None => return failed(Failure::unsupported(NOT_SUPPORTED)),
            },
        };
        let browser_id = id.clone();
        let id = BrowserId(browser_id.clone());
        if !self.is_reached(place, &id, cx) {
            return failed(Failure::no_tab(&id));
        }
        let at = for_agents(id, cx);
        let tabs = self.browsing.tabs.clone();
        let turn =
            |turn, cx: &mut Context<Self>| tabs.update(cx, |tabs, cx| tabs.turn(&at, turn, cx));
        match command {
            Command::Navigate(own) => {
                let url = own.args.url;
                let went = tabs.update(cx, |tabs, cx| tabs.navigate(&at, &url, cx));
                let tell = move |()| {
                    Outcome::Navigate(Box::new(BrowserAutomationNavigateResult {
                        command: Default::default(),
                        browser_id,
                        url,
                    }))
                };
                told(went, tell, cx)
            }
            Command::Back(_) => {
                let tell = move |()| {
                    Outcome::Back(Box::new(BrowserAutomationBackResult {
                        command: Default::default(),
                        browser_id,
                    }))
                };
                told(turn(Turn::Back, cx), tell, cx)
            }
            Command::Forward(_) => {
                let tell = move |()| {
                    Outcome::Forward(Box::new(BrowserAutomationForwardResult {
                        command: Default::default(),
                        browser_id,
                    }))
                };
                told(turn(Turn::Forward, cx), tell, cx)
            }
            Command::Reload(_) => {
                let tell = move |()| {
                    Outcome::Reload(Box::new(BrowserAutomationReloadResult {
                        command: Default::default(),
                        browser_id,
                    }))
                };
                told(turn(Turn::Reload, cx), tell, cx)
            }
            Command::Screenshot(own) => {
                let is_full = own.args.full_page.unwrap_or_default();
                let shot = tabs.update(cx, |tabs, cx| tabs.shoot(&at, is_full, cx));
                let tell = move |shot: Shot| {
                    Outcome::Screenshot(Box::new(BrowserAutomationScreenshotResult {
                        command: Default::default(),
                        browser_id,
                        mime_type: Default::default(),
                        data_base64: shot.png,
                        width: shot.width.into(),
                        height: shot.height.into(),
                    }))
                };
                told(shot, tell, cx)
            }
            command => self.use_in_page(command, (place, from), &at, cx),
        }
    }

    /// Whether an agent of the workspace gets to the page of this tab.
    fn is_reached(&self, place: &WorkspaceKey, id: &BrowserId, cx: &App) -> bool {
        let tab = Subject::Browser(id.0.clone());
        let is_own = self.tabs.get(place).is_some_and(|tabs| tabs.has(&tab));
        is_own && self.browsing.attached.contains(&id.0) && self.browsing.tabs.read(cx).is_there(id)
    }

    fn list_for_agent(
        &self,
        place: &WorkspaceKey,
        cx: &mut Context<Self>,
    ) -> BrowserAutomationListTabsResult {
        let shown = self.tabs.get(place).and_then(Tabs::selected);
        let ids = self.browsing.attached.iter();
        let ids = ids.map(|id| BrowserId(id.clone()));
        let ids: Vec<_> = ids.filter(|id| self.is_reached(place, id, cx)).collect();
        let tabs = ids.into_iter().filter_map(|id| {
            let at = for_agents(id, cx);
            let tab = (self.browsing.tabs).update(cx, |tabs, _| tabs.seen(&at))?;
            let id = at.id;
            let is_active = matches!(shown, Some(Subject::Browser(shown)) if *shown == id.0);
            Some(BrowserAutomationTabInfo {
                browser_id: id.0,
                workspace_id: Some(place.id.clone()),
                url: tab.url,
                title: tab.title,
                is_active: Some(is_active),
                is_loading: Some(tab.is_loading),
                can_go_back: Some(tab.can_go_back),
                can_go_forward: Some(tab.can_go_forward),
            })
        });
        BrowserAutomationListTabsResult {
            command: Default::default(),
            tabs: tabs.collect(),
        }
    }

    /// Opens a tab behind what is to see. It has the profile that new tabs have, and the agent cannot choose one.
    fn open_for_agent(
        &mut self,
        place: WorkspaceKey,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Coming {
        let Some(host) = HostName::new(&place.host.0) else {
            return failed(Failure::unsupported(NO_PLACE_TO_OPEN));
        };
        let way = (self.browsing.tabs).update(cx, |tabs, cx| tabs.prepare_host(&host, cx));
        cx.spawn_in(window, async move |screens, cx| {
            let gone = || Failure::other("");
            let open = async {
                let routing = way.await?;
                let opened = screens.update_in(cx, |screens, window, cx| {
                    screens.open_behind(&place, host, url.as_deref(), routing, window, cx)
                });
                let (id, comes) = opened.map_err(|_| gone())?;
                let is_there = comes.await;
                let url = screens.update_in(cx, |screens, window, cx| {
                    if !is_there {
                        screens.close_for_agent(&place, &id, window, cx);
                        return Err(Failure::no_page(&id));
                    }
                    let tab = screens.browsing.tabs.read(cx).get(&id);
                    let tab = tab.ok_or_else(|| Failure::tab_closed(&id))?;
                    Ok(tab.address.as_str().to_owned())
                });
                let result = BrowserAutomationNewTabResult {
                    command: Default::default(),
                    url: url.map_err(|_| gone())??,
                    browser_id: id.0,
                    workspace_id: place.id,
                };
                Ok(Outcome::NewTab(Box::new(result)))
            };
            open.await.into()
        })
    }

    fn open_behind(
        &mut self,
        place: &WorkspaceKey,
        host: HostName,
        url: Option<&str>,
        routing: Option<Routing>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (BrowserId, Task<bool>) {
        let id = BrowserId(Uuid::new_v4().to_string());
        self.tabs_in(place)
            .open_behind(Subject::Browser(id.0.clone()));
        self.browsing.attached.insert(id.0.clone());
        let now = Timestamp::now().as_millisecond();
        let comes = self.browsing.tabs.update(cx, |tabs, cx| {
            tabs.open_for_agent(id.clone(), url, routing, now, cx);
            tabs.settle(&id, host, cx);
            tabs.open_unseen(&id, window.scale_factor(), cx)
        });
        self.show(window, cx);
        (id, comes)
    }

    /// Closes a tab of the workspace, whether it has a page or not. Gives whether there was one.
    fn close_for_agent(
        &mut self,
        place: &WorkspaceKey,
        id: &BrowserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.has_browser(place, id, cx) {
            return false;
        }
        let tab = Subject::Browser(id.0.clone());
        self.tabs_in(place).close(&[tab]);
        self.browsing.close(&id.0, cx);
        self.show(window, cx);
        true
    }

    fn has_browser(&mut self, place: &WorkspaceKey, id: &BrowserId, cx: &App) -> bool {
        let tab = Subject::Browser(id.0.clone());
        let is_known = self.browsing.tabs.read(cx).get(id).is_some();
        is_known && self.tabs_in(place).has(&tab)
    }

    fn resize_for_agent(
        &mut self,
        place: &WorkspaceKey,
        id: &BrowserId,
        (width, height): (u32, u32),
        cx: &mut Context<Self>,
    ) -> Coming {
        if !self.has_browser(place, id, cx) {
            return failed(Failure::no_tab(id));
        }
        let at = for_agents(id.clone(), cx);
        let resized = self.browsing.tabs.update(cx, |tabs, cx| {
            tabs.resize_for_agent(&at, (width, height), cx)
        });
        let result = BrowserAutomationResizeResult {
            command: Default::default(),
            browser_id: id.0.clone(),
            width: width.into(),
            height: height.into(),
        };
        cx.spawn(async move |_, _| {
            resized
                .await
                .map(|()| Outcome::Resize(Box::new(result)))
                .into()
        })
    }
}
