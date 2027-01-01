//! What agents do in the page of a tab, once it is clear that they may.

use std::path::PathBuf;
use std::time::Duration;

use corso_browser::{
    AgentTab, Click, Failure, Function, HeldKeys, Loaded, Logged, MouseButton, Spot, logs,
};
use corso_browser_view::{Awaited, Came, Files, Logs, ReadPage, Writes};
use corso_protocol::{
    BrowserAutomationClickCommandArgs, BrowserAutomationClickCommandArgsButton as Button,
    BrowserAutomationClickCommandArgsModifiersItem as Modifier, BrowserAutomationClickResult,
    BrowserAutomationCommand as Command, BrowserAutomationConsoleLogEntry,
    BrowserAutomationDragResult, BrowserAutomationEvaluateResult, BrowserAutomationFillResult,
    BrowserAutomationHoverResult, BrowserAutomationKeypressResult, BrowserAutomationLogsResult,
    BrowserAutomationNetworkLogEntry, BrowserAutomationResult as Outcome,
    BrowserAutomationScrollResult, BrowserAutomationSelectResult, BrowserAutomationSnapshotResult,
    BrowserAutomationSnapshotResultFormat, BrowserAutomationSnapshotStats,
    BrowserAutomationTypeResult, BrowserAutomationUploadResult, BrowserAutomationWaitResult,
    BrowserAutomationWaitResultMatched as Matched, Number,
};
use corso_ui::composing::is_composing;
use corso_workspaces::WorkspaceKey;
use gpui::{App, Context};

use super::{Coming, NOT_SUPPORTED, failed, told};
use crate::screens::Screens;

/// How many lines an agent gets if it does not say.
const LINES: i64 = 50;

/// The tab that a command is for. `None` for the ones that are not from here.
pub(super) fn page_of(command: &Command) -> Option<&String> {
    Some(match command {
        Command::Wait(own) => &own.args.browser_id,
        Command::Type(own) => &own.args.browser_id,
        Command::Keypress(own) => &own.args.browser_id,
        Command::Scroll(own) => &own.args.browser_id,
        Command::Evaluate(own) => &own.args.browser_id,
        Command::Logs(own) => &own.args.browser_id,
        Command::Snapshot(own) => &own.args.browser_id,
        Command::Click(own) => &own.args.browser_id,
        Command::Fill(own) => &own.args.browser_id,
        Command::Select(own) => &own.args.browser_id,
        Command::Hover(own) => &own.args.browser_id,
        Command::Drag(own) => &own.args.browser_id,
        Command::Upload(own) => &own.args.browser_id,
        _ => return None,
    })
}

fn both(spot: Spot) -> (Option<Number>, Option<Number>) {
    (Some(spot.x.into()), Some(spot.y.into()))
}

/// For what may be about no element.
fn sides(spot: Option<Spot>) -> (Option<Number>, Option<Number>) {
    spot.map_or((None, None), both)
}

fn count(asked: i64) -> usize {
    usize::try_from(asked).unwrap_or_default()
}

fn click(args: &BrowserAutomationClickCommandArgs) -> Click {
    let keys = args.modifiers.as_deref().unwrap_or_default();
    let holds = |key| keys.contains(&key);
    Click {
        button: match args.button {
            None | Some(Button::Left) => MouseButton::Left,
            Some(Button::Right) => MouseButton::Right,
            Some(Button::Middle) => MouseButton::Middle,
        },
        is_double: args.double_click.unwrap_or_default(),
        held: HeldKeys {
            alt: holds(Modifier::Alt),
            control: holds(Modifier::Control),
            meta: holds(Modifier::Meta),
            shift: holds(Modifier::Shift),
        },
    }
}

fn snapshot(browser_id: String, workspace: String, read: ReadPage) -> Outcome {
    let ReadPage {
        url,
        title,
        snapshot,
    } = read;
    Outcome::Snapshot(Box::new(BrowserAutomationSnapshotResult {
        command: Default::default(),
        browser_id,
        workspace_id: Some(workspace),
        url,
        title,
        format: BrowserAutomationSnapshotResultFormat::default(),
        snapshot: snapshot.text,
        truncated: snapshot.is_cut,
        stats: BrowserAutomationSnapshotStats {
            node_count: snapshot.nodes,
            ref_count: snapshot.elements,
            text_length: snapshot.length,
            iframe_count: snapshot.iframes,
            max_depth: snapshot.depth,
        },
    }))
}

fn console(Logged { line, at }: Logged) -> BrowserAutomationConsoleLogEntry {
    BrowserAutomationConsoleLogEntry {
        level: logs::number(line.level).into(),
        message: line.text,
        source: Some(line.source).filter(|source| !source.is_empty()),
        line: Some(line.number.into()),
        timestamp: (at as f64).into(),
    }
}

fn network(loaded: Loaded) -> BrowserAutomationNetworkLogEntry {
    BrowserAutomationNetworkLogEntry {
        url: loaded.url,
        method: loaded.method,
        status: loaded.status,
        r#type: loaded.kind,
        start_time: loaded.began.into(),
        duration: loaded.took.into(),
        transfer_size: loaded.bytes.map(Into::into),
    }
}

impl Screens {
    /// `from` is the folder that the agent is in.
    pub(super) fn use_in_page(
        &mut self,
        command: Command,
        (place, from): (&WorkspaceKey, Option<PathBuf>),
        at: &AgentTab,
        cx: &mut Context<Self>,
    ) -> Coming {
        let tabs = self.browsing.tabs.clone();
        let browser_id = at.id.0.clone();
        match command {
            Command::Wait(own) => {
                let awaited = Awaited {
                    text: own.args.text,
                    url: own.args.url,
                    patience: (own.args.timeout_ms)
                        .map(|most| Duration::from_millis(most.unsigned_abs())),
                };
                let came = tabs.update(cx, |tabs, cx| tabs.wait_for(at, awaited, cx));
                let tell = |came| {
                    Outcome::Wait(Box::new(BrowserAutomationWaitResult {
                        command: Default::default(),
                        browser_id,
                        matched: match came {
                            Came::Text => Matched::Text,
                            Came::Url => Matched::Url,
                        },
                    }))
                };
                told(came, tell, cx)
            }
            Command::Type(own) => {
                let element = own.args.r#ref;
                let (name, text) = (element.clone(), own.args.text);
                let wrote = tabs.update(cx, |tabs, cx| tabs.write_for_agent(at, name, text, cx));
                let tell = |spot| {
                    let (x, y) = sides(spot);
                    Outcome::Type(Box::new(BrowserAutomationTypeResult {
                        command: Default::default(),
                        browser_id,
                        r#ref: element,
                        x,
                        y,
                    }))
                };
                told(wrote, tell, cx)
            }
            Command::Keypress(own) => {
                let (element, key) = (own.args.r#ref, own.args.key);
                let (name, asked) = (element.clone(), key.clone());
                let pressed = tabs.update(cx, |tabs, cx| tabs.press_for_agent(at, name, asked, cx));
                let tell = |spot| {
                    let (x, y) = sides(spot);
                    Outcome::Keypress(Box::new(BrowserAutomationKeypressResult {
                        command: Default::default(),
                        browser_id,
                        key,
                        r#ref: element,
                        x,
                        y,
                    }))
                };
                told(pressed, tell, cx)
            }
            Command::Scroll(own) => {
                let (element, across, down) = (own.args.r#ref, own.args.delta_x, own.args.delta_y);
                let (name, way) = (element.clone(), (across.0, down.0));
                let scrolled = tabs.update(cx, |tabs, cx| tabs.scroll_for_agent(at, name, way, cx));
                let tell = move |spot| {
                    let (x, y) = both(spot);
                    Outcome::Scroll(Box::new(BrowserAutomationScrollResult {
                        command: Default::default(),
                        browser_id,
                        r#ref: element,
                        delta_x: across,
                        delta_y: down,
                        x,
                        y,
                    }))
                };
                told(scrolled, tell, cx)
            }
            Command::Evaluate(own) => {
                let (function, name) = (Function::new(own.args.function), own.args.r#ref);
                let gave = tabs.update(cx, |tabs, cx| tabs.evaluate(at, function, name, cx));
                let tell = |gave: corso_browser::Evaluated| {
                    Outcome::Evaluate(Box::new(BrowserAutomationEvaluateResult {
                        command: Default::default(),
                        browser_id,
                        result_json: gave.json,
                        truncated: gave.is_cut,
                    }))
                };
                told(gave, tell, cx)
            }
            Command::Logs(own) => {
                let most = count(own.args.max_entries.unwrap_or(LINES));
                let logs = tabs.update(cx, |tabs, cx| tabs.logs(at, most, cx));
                let tell = |logs: Logs| {
                    Outcome::Logs(Box::new(BrowserAutomationLogsResult {
                        command: Default::default(),
                        browser_id,
                        console: logs.console.into_iter().map(console).collect(),
                        network: logs.network.into_iter().map(network).collect(),
                    }))
                };
                told(logs, tell, cx)
            }
            Command::Upload(own) => {
                let files = Files {
                    root: self.folder_for_uploads(place, cx),
                    from,
                    paths: own.args.file_paths.iter().map(PathBuf::from).collect(),
                };
                let r#ref = own.args.r#ref;
                let name = r#ref.clone();
                let gave = tabs.update(cx, |tabs, cx| tabs.upload_for_agent(at, name, files, cx));
                let tell = |file_paths| {
                    Outcome::Upload(Box::new(BrowserAutomationUploadResult {
                        command: Default::default(),
                        browser_id,
                        r#ref,
                        file_paths,
                    }))
                };
                told(gave, tell, cx)
            }
            Command::Snapshot(_) => {
                let read = tabs.update(cx, |tabs, cx| tabs.read_page(at, cx));
                let workspace = place.id.clone();
                told(read, |read| snapshot(browser_id, workspace, read), cx)
            }
            command => self.use_element(command, at, cx),
        }
    }

    /// What an agent does with an element that it has seen.
    fn use_element(&mut self, command: Command, at: &AgentTab, cx: &mut Context<Self>) -> Coming {
        let tabs = self.browsing.tabs.clone();
        let browser_id = at.id.0.clone();
        match command {
            Command::Click(own) => {
                let (click, r#ref, writes) = (click(&own.args), own.args.r#ref, self.writes(cx));
                let name = r#ref.clone();
                let clicked = tabs.update(cx, |tabs, cx| {
                    tabs.click_for_agent(at, name, click, writes, cx)
                });
                let tell = |spot| {
                    let (x, y) = both(spot);
                    Outcome::Click(Box::new(BrowserAutomationClickResult {
                        command: Default::default(),
                        browser_id,
                        r#ref,
                        x,
                        y,
                    }))
                };
                told(clicked, tell, cx)
            }
            Command::Fill(own) => {
                let (r#ref, value) = (own.args.r#ref, own.args.value);
                let name = r#ref.clone();
                let filled = tabs.update(cx, |tabs, cx| tabs.fill_for_agent(at, name, value, cx));
                let tell = |()| {
                    Outcome::Fill(Box::new(BrowserAutomationFillResult {
                        command: Default::default(),
                        browser_id,
                        r#ref,
                    }))
                };
                told(filled, tell, cx)
            }
            Command::Select(own) => {
                let (r#ref, value) = (own.args.r#ref, own.args.value);
                let (name, asked) = (r#ref.clone(), value.clone());
                let chosen = tabs.update(cx, |tabs, cx| tabs.select_for_agent(at, name, asked, cx));
                let tell = |()| {
                    Outcome::Select(Box::new(BrowserAutomationSelectResult {
                        command: Default::default(),
                        browser_id,
                        r#ref,
                        value,
                    }))
                };
                told(chosen, tell, cx)
            }
            Command::Hover(own) => {
                let r#ref = own.args.r#ref;
                let name = r#ref.clone();
                let hovered = tabs.update(cx, |tabs, cx| tabs.hover_for_agent(at, name, cx));
                let tell = |spot| {
                    let (x, y) = both(spot);
                    Outcome::Hover(Box::new(BrowserAutomationHoverResult {
                        command: Default::default(),
                        browser_id,
                        r#ref,
                        x,
                        y,
                    }))
                };
                told(hovered, tell, cx)
            }
            Command::Drag(own) => {
                let (source_ref, target_ref) = (own.args.source_ref, own.args.target_ref);
                let (names, writes) = ((source_ref.clone(), target_ref.clone()), self.writes(cx));
                let dragged =
                    tabs.update(cx, |tabs, cx| tabs.drag_for_agent(at, names, writes, cx));
                let tell = |(source, target)| {
                    let ((source_x, source_y), (target_x, target_y)) = (both(source), both(target));
                    Outcome::Drag(Box::new(BrowserAutomationDragResult {
                        command: Default::default(),
                        browser_id,
                        source_ref,
                        target_ref,
                        source_x,
                        source_y,
                        target_x,
                        target_y,
                    }))
                };
                told(dragged, tell, cx)
            }
            _ => failed(Failure::unsupported(NOT_SUPPORTED)),
        }
    }

    /// Only the files of a workspace on this computer go to a page.
    fn folder_for_uploads(&self, place: &WorkspaceKey, cx: &App) -> Option<PathBuf> {
        let lead = self.hosts.daemon(&place.host)?.page_lead(cx);
        let folder = self.hosts.workspace(place).filter(|_| lead.is_near)?;
        let folder = folder.workspace_directory.as_deref()?.trim();
        (!folder.is_empty()).then(|| folder.into())
    }

    /// Whether the person writes with an input method in this window, while the agent uses it.
    fn writes(&self, cx: &Context<Self>) -> Writes {
        let (window, screens) = (self.window, cx.weak_entity());
        Box::new(move |cx| {
            let writes = window.update(cx, |_, window, cx| {
                let in_terminal = |screens: &Self| {
                    let mut panes = screens.terminals.values();
                    panes.any(|pane| pane.read(cx).is_composing(window, cx))
                };
                is_composing(window, cx)
                    || screens
                        .read_with(cx, |own, _| in_terminal(own))
                        .unwrap_or(false)
            });
            // Without the window nobody writes in it.
            writes.unwrap_or(false)
        })
    }
}
