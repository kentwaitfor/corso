//! What agents get to of the web pages of a window, and what not. Each limit has a test of its own.

use std::cell::RefCell;
use std::num::NonZeroU16;
use std::rc::Rc;
use std::time::Duration;

use corso_browser::{BrowserId, Gate, GateState, Profiles};
use corso_browser_link::{Ask, PageAsk, PageId, PageTell, Place, View};
use corso_browser_view::names as browser;
use corso_protocol::{
    BrowserAutomationExecuteRequest, BrowserAutomationExecuteResponsePayload,
    BrowserHostRegisterRequest,
};
use corso_screens::{Hear, LetsAgentsBrowse, follow_gate};
use corso_shortcuts::Action;
use corso_ui::question::QUESTION;
use corso_ui::storage::Storage as _;
use corso_workspaces::Subject;
use corso_workspaces_view::names as list;
use gpui::Task;
use serde_json::{Value, json};

use super::browsing::{Program, browsing};
use super::hosts::SECOND;
use super::panes::{kept, tab};
use super::{Agent, App, Asked, Heard, Memory, WIDE, agent, agent_tab, host, listen, row, tell};

/// What windows offered to their daemons, in this order, and what came of it.
#[derive(Default)]
pub struct Lent {
    offers: RefCell<Vec<BrowserHostRegisterRequest>>,
    asks: Heard<BrowserAutomationExecuteRequest>,
    answers: RefCell<Vec<Value>>,
}

impl LetsAgentsBrowse for Asked {
    fn let_agents_browse(
        &self,
        lender: BrowserHostRegisterRequest,
        hear: Hear<BrowserAutomationExecuteRequest>,
        cx: &mut gpui::App,
    ) -> Task<()> {
        let mut offers = self.browsing.offers.borrow_mut();
        offers.push(lender);
        let id = (offers.len() - 1).to_string();
        listen(&self.browsing.asks, id, hear, cx)
    }

    fn answer_agent(&self, payload: BrowserAutomationExecuteResponsePayload) {
        let payload = serde_json::to_value(payload).expect("JSON");
        self.browsing.answers.borrow_mut().push(payload);
    }
}

pub(super) fn command(name: &str, args: &Value) -> Value {
    json!({ "command": name, "args": args })
}

/// The commands that need a tab.
fn all_for(id: &str) -> Vec<Value> {
    let own = json!({ "browserId": id });
    let mut all = of_page(id);
    all.push(command("close_tab", &own));
    all.push(command(
        "resize",
        &json!({ "browserId": id, "width": 300, "height": 200 }),
    ));
    all
}

/// Those that need its page.
fn of_page(id: &str) -> Vec<Value> {
    let own = json!({ "browserId": id });
    let there = json!({ "browserId": id, "url": "https://example.com/other" });
    let mut all = vec![command("navigate", &there)];
    let alone = [
        "back",
        "forward",
        "reload",
        "screenshot",
        "snapshot",
        "logs",
    ];
    all.extend(alone.map(|name| command(name, &own)));
    let more = json!({
        "wait": { "text": "Hello" }, "type": { "text": "Hello" }, "keypress": { "key": "Enter" },
        "scroll": { "deltaX": 0, "deltaY": 1 }, "evaluate": { "function": "() => 1" },
        "click": { "ref": "@e1" }, "fill": { "ref": "@e1", "value": "" },
        "select": { "ref": "@e1", "value": "" }, "hover": { "ref": "@e1" },
        "drag": { "sourceRef": "@e1", "targetRef": "@e2" },
        "upload": { "ref": "@e1", "filePaths": ["a.txt"] },
    });
    for (name, args) in more.as_object().expect("commands") {
        let mut args = args.clone();
        args["browserId"] = id.into();
        all.push(command(name, &args));
    }
    all
}

fn new_tab(url: &str) -> Value {
    command("new_tab", &json!({ "url": url }))
}

pub(super) fn error(code: &str, message: &str) -> Value {
    json!({ "code": code, "message": message, "retryable": false })
}

fn no_tab(id: &str) -> Value {
    let says = format!("No browser tab found for ID: {id}");
    error("browser_tab_not_found", &says)
}

impl App {
    /// An agent of this workspace asks the daemon with this number.
    pub(super) fn agent_asks(&mut self, daemon: usize, workspace: Option<&str>, command: &Value) {
        let mut asked = json!({
            "type": "browser.automation.execute.request", "requestId": "ask", "agentId": "a",
            "command": command,
        });
        if let Some(workspace) = workspace {
            asked["workspaceId"] = workspace.into();
        }
        let asked = serde_json::from_value(asked).expect("what a daemon asks");
        let asks = self.asked.browsing.asks.clone();
        self.driver
            .update(|_, cx| tell(&asks, &daemon.to_string(), asked, cx));
        self.driver.wait(Duration::from_millis(50));
    }

    pub(super) fn answered(&self) -> Option<Value> {
        let mut answers = self.asked.browsing.answers.take();
        assert!(answers.len() < 2, "{answers:?}");
        let answer = answers.pop()?;
        assert_eq!(answer["requestId"], "ask");
        Some(answer)
    }

    pub(super) fn agent_gets(&mut self, workspace: &str, command: &Value) -> Value {
        self.agent_asks(0, Some(workspace), command);
        let answer = self.answered().expect("an answer");
        assert_eq!(answer["ok"], true, "{answer}");
        answer["result"].clone()
    }

    pub(super) fn agent_fails(&mut self, workspace: Option<&str>, command: &Value) -> Value {
        self.agent_asks(0, workspace, command);
        let answer = self.answered().expect("an answer");
        assert_eq!(answer["ok"], false, "{answer}");
        answer["error"].clone()
    }

    pub(super) fn lent_tabs(&mut self, workspace: &str) -> Vec<String> {
        let tabs = self.agent_gets(workspace, &command("list_tabs", &json!({})));
        let tabs = tabs["tabs"].as_array().expect("tabs").iter();
        let id = |tab: &Value| tab["browserId"].as_str().expect("an id").to_owned();
        tabs.map(id).collect()
    }

    /// The person opens a tab. Gives its id.
    fn opens_tab(&mut self) -> String {
        let before = self.web_tabs();
        self.act(Action::NewBrowser);
        let mut new = self.web_tabs();
        new.retain(|tab| !before.contains(tab));
        let Some((Subject::Browser(id), _)) = new.pop() else {
            panic!("no new tab");
        };
        id
    }
}

fn agents() -> Vec<Agent> {
    vec![agent("a", "one", &json!({})), agent("c", "two", &json!({}))]
}

/// The person has workspace "one" open, with a tab.
pub(super) fn with_tab() -> (App, Program, String) {
    let (mut app, program) = browsing(&Rc::default());
    app.tell(agents());
    let id = app.opens_tab();
    program.take();
    (app, program, id)
}

/// The agent gets to no tab with this id, and nothing happens to any page.
fn is_out_of_reach(app: &mut App, program: &Program, workspace: &str, id: &str) {
    program.take();
    for command in all_for(id) {
        assert_eq!(app.agent_fails(Some(workspace), &command), no_tab(id));
    }
    assert_eq!(program.take(), []);
}

#[test]
fn an_agent_uses_a_tab_that_the_person_has_opened() {
    let (mut app, program, id) = with_tab();
    let listed = app.agent_gets("one", &command("list_tabs", &json!({})));
    let own = json!({
        "browserId": id, "workspaceId": "one", "url": "about:blank", "title": "", "isActive": true,
        "isLoading": false, "canGoBack": false, "canGoForward": false,
    });
    assert_eq!(listed, json!({ "command": "list_tabs", "tabs": [own] }));
    let own = json!({ "browserId": id });
    let reloaded = app.agent_gets("one", &command("reload", &own));
    assert_eq!(reloaded, json!({ "command": "reload", "browserId": id }));
    let asked = [PageAsk::HearConsole, PageAsk::Reload { anew: false }];
    assert_eq!(program.asks(), asked);
    // Nobody is asked whether it may.
    assert!(!app.is_there(&QUESTION));

    app.driver.click(&agent_tab("a"));
    let listed = app.agent_gets("one", &command("list_tabs", &json!({})));
    assert_eq!(listed["tabs"][0]["isActive"], false);
}

#[test]
fn an_agent_does_not_reach_the_tabs_of_another_workspace() {
    let (mut app, program, id) = with_tab();
    assert_eq!(app.lent_tabs("two"), [""; 0]);
    is_out_of_reach(&mut app, &program, "two", &id);
    // Also not while the person is there.
    app.driver.click(&row("two"));
    is_out_of_reach(&mut app, &program, "two", &id);
    assert_eq!(app.lent_tabs("one"), [id]);
}

#[test]
fn an_agent_does_not_reach_the_tabs_of_another_host() {
    let (mut app, program, id) = with_tab();
    app.add_second();
    assert_eq!(app.asked.browsing.offers.borrow().len(), 2);
    for command in all_for(&id) {
        app.agent_asks(1, Some("one"), &command);
        assert_eq!(app.answered().expect("an answer")["error"], no_tab(&id));
    }
    app.turn_to(SECOND);
    app.agent_asks(1, Some("one"), &command("list_tabs", &json!({})));
    let answer = app.answered().expect("an answer");
    assert_eq!(answer["result"]["tabs"], json!([]));
    assert_eq!(program.take(), []);
    assert_eq!(app.lent_tabs("one"), [id]);
}

/// Workspace "one" has a tab with a web page behind the one that shows.
fn with_unseen() -> (App, Program) {
    let memory = kept(
        &[tab("agent", "a"), tab("browser", "x")],
        &[tab("agent", "b")],
    );
    let record = json!({
        "browserId": "x", "url": "https://example.com/", "title": "", "isLoading": false,
        "canGoBack": false, "canGoForward": false, "faviconUrl": null, "lastError": null,
        "viewport": { "mode": "responsive" }, "createdAt": 5,
    });
    let state = json!({ "state": { "browsersById": { "x": record } }, "version": 0 });
    memory.write("workspace-browser-store", &state.to_string());
    browsing(&memory)
}

#[test]
fn an_agent_does_not_reach_a_page_that_this_window_has_not_shown() {
    let (mut app, program) = with_unseen();
    assert_eq!(app.lent_tabs("one"), [""; 0]);
    for command in of_page("x") {
        assert_eq!(app.agent_fails(Some("one"), &command), no_tab("x"));
    }
    assert_eq!(program.take(), []);
    app.driver.click(&list::tab(&Subject::Browser("x".into())));
    assert_eq!(app.lent_tabs("one"), ["x"]);
}

/// As in the original.
#[test]
fn an_agent_resizes_and_closes_tabs_without_a_page() {
    let (mut app, program) = with_unseen();
    let size = json!({ "browserId": "x", "width": 300, "height": 200 });
    let resized = app.agent_gets("one", &command("resize", &size));
    let wanted = json!({ "command": "resize", "browserId": "x", "width": 300, "height": 200 });
    assert_eq!(resized, wanted);
    let own = json!({ "browserId": "x" });
    let closed = app.agent_gets("one", &command("close_tab", &own));
    assert_eq!(closed, json!({ "command": "close_tab", "browserId": "x" }));
    assert_eq!(app.web_tabs(), []);
    assert_eq!(program.take(), []);
}

#[test]
fn an_agent_does_not_reach_a_page_that_only_another_window_shows() {
    let (mut app, _program, id) = with_tab();
    // Another window begins where this one is.
    app.driver.click(&agent_tab("a"));
    let mut other = app.beside();
    assert_eq!(other.lent_tabs("one"), [""; 0]);
    for command in of_page(&id) {
        assert_eq!(other.agent_fails(Some("one"), &command), no_tab(&id));
    }
    assert_eq!(app.lent_tabs("one"), [id]);
}

#[test]
fn an_agent_does_not_reach_the_windows_of_a_page() {
    let (mut app, program, id) = with_tab();
    let place = Place {
        x: Some(0),
        y: Some(0),
        width: Some(300),
        height: Some(200),
    };
    let page = PageId(1 << 20);
    app.page_tells(&program, 1, PageTell::Popup { page, place });
    assert_eq!(app.lent_tabs("one"), [id]);
    is_out_of_reach(&mut app, &program, "one", &format!("window-{}", page.0));
}

#[test]
fn an_agent_does_not_reach_a_tab_that_is_closed() {
    let (mut app, program, id) = with_tab();
    let tab = Subject::Browser(id.clone());
    app.driver.click(&list::tab(&tab));
    app.driver.click(&list::close_tab(&tab));
    is_out_of_reach(&mut app, &program, "one", &id);
}

#[test]
fn an_agent_without_a_workspace_reaches_nothing() {
    let (mut app, program, id) = with_tab();
    let denied = |says: &str| error("browser_denied", says);
    let unsupported = |says: &str| error("browser_unsupported", says);
    for workspace in [None, Some(" ")] {
        let context = "Browser automation requires a server and workspace context.";
        let mut asks = of_page(&id);
        asks.push(command("list_tabs", &json!({})));
        for ask in asks {
            assert_eq!(app.agent_fails(workspace, &ask), denied(context));
        }
        let says = "Cannot create a browser tab without a workspace context.";
        let failed = app.agent_fails(workspace, &new_tab("https://example.com/"));
        assert_eq!(failed, unsupported(says));
        let [.., close, resize] = &all_for(&id)[..] else {
            panic!("two more");
        };
        let says = "Cannot close a browser tab without a workspace context.";
        assert_eq!(app.agent_fails(workspace, close), unsupported(says));
        let says = "Cannot resize a browser tab without a workspace context.";
        assert_eq!(app.agent_fails(workspace, resize), denied(says));
    }
    assert_eq!(program.take(), []);
    assert_eq!(app.web_tabs().len(), 1);
}

#[test]
fn an_agent_goes_only_to_the_web() {
    let (mut app, program, id) = with_tab();
    for url in ["file:///etc/passwd", "javascript:alert(1)", "about:blank"] {
        let there = json!({ "browserId": id, "url": url });
        let failed = app.agent_fails(Some("one"), &command("navigate", &there));
        let says = "Browser navigation only supports http and https URLs.";
        assert_eq!(failed, error("browser_denied", says));
    }
    assert_eq!(program.take(), []);
}

#[test]
fn a_tab_of_an_agent_opens_behind_what_the_person_sees() {
    let (mut app, program, _) = with_tab();
    app.driver.click(&agent_tab("a"));
    let made = app.agent_gets("one", &new_tab("https://example.com/a"));
    let asked = program.take();
    let [Ask::Open { address, view, .. }] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(address, "https://example.com/a");
    let View { width, height, .. } = view;
    assert_eq!((*width, *height), (1280, 800));
    let id = made["browserId"].as_str().expect("an id").to_owned();
    let wanted = json!({
        "command": "new_tab", "browserId": id, "workspaceId": "one", "url": "https://example.com/a",
    });
    assert_eq!(made, wanted);
    assert_eq!(app.web_tabs().len(), 2);
    assert!(!app.is_there(&browser::ADDRESS));
    assert!(app.lent_tabs("one").contains(&id));
    // It can close what it has opened.
    app.agent_gets("one", &command("close_tab", &json!({ "browserId": id })));
    assert_eq!(program.asks().pop(), Some(PageAsk::Close));
    assert_eq!(app.web_tabs().len(), 1);

    // Also in a workspace that the person has not open.
    app.agent_gets("two", &new_tab("https://example.com/b"));
    assert_eq!(app.web_tabs().len(), 1);
    assert_eq!(app.lent_tabs("two").len(), 1);
}

#[test]
fn an_agent_does_not_choose_a_profile() {
    let memory = Rc::new(Memory::default());
    let work = r#"{"version":1,"profiles":[{"slug":"work","name":"Work","color":"teal"}]}"#;
    memory.write(Profiles::NAME, work);
    let (mut app, program) = browsing(&memory);
    app.opens_tab();
    app.driver.click(&browser::PROFILES);
    app.driver.wait(Duration::from_secs(1));
    let work = corso_browser::ProfileSlug::read("work").expect("a slug");
    app.driver.click(&browser::profile(&work));
    app.driver.wait(Duration::from_secs(1));
    let partitions = |program: &Program| {
        let asked = program.take().into_iter();
        let own = |ask| match ask {
            Ask::Open { partition, .. } => Some(partition),
            _ => None,
        };
        asked.filter_map(own).collect::<Vec<_>>()
    };
    assert_eq!(partitions(&program), [None, work.partition()]);
    // It gets to this tab like any other one of its workspace.
    assert_eq!(app.lent_tabs("one").len(), 1);
    let mut new = new_tab("https://example.com/");
    new["args"]["profileSlug"] = "work".into();
    new["args"]["profile"] = "work".into();
    app.agent_gets("one", &new);
    assert_eq!(partitions(&program), [None]);
}

#[test]
fn a_tab_of_an_agent_on_another_computer_opens_only_through_that() {
    let (mut app, program) = browsing(&Rc::default());
    let refused = |app: &mut App, says: &str| {
        let failed = app.agent_fails(Some("one"), &new_tab("http://localhost:3000"));
        assert_eq!(failed, error("browser_unsupported", says));
        assert_eq!(app.web_tabs(), []);
    };
    app.leads(false, false);
    refused(&mut app, "Host is still connecting.");
    app.leads(false, true);
    let port = NonZeroU16::new(5000);
    let follow = |app: &mut App, port, state| {
        let gate = Gate { port, state };
        app.driver.update(|_, cx| follow_gate(&host(), gate, cx));
        app.driver.wait(Duration::from_millis(50));
    };
    follow(&mut app, None, GateState::Failed("No room.".into()));
    refused(&mut app, "No room.");
    assert_eq!(program.take(), []);

    follow(&mut app, port, GateState::Connecting);
    app.agent_asks(0, Some("one"), &new_tab("http://localhost:3000"));
    assert_eq!(app.answered(), None);
    assert_eq!(program.take(), []);
    follow(&mut app, port, GateState::Up);
    let made = app.answered().expect("an answer");
    assert_eq!(made["ok"], true, "{made}");
    let asked = program.take();
    let [Ask::Open { partition, .. }] = &asked[..] else {
        panic!("{asked:?}");
    };
    let partition = partition.as_ref().expect("one for this host");
    assert_eq!(partition.proxy(), port);
}

#[test]
fn a_tab_whose_page_does_not_come_goes_again() {
    let (mut app, program) = browsing(&Rc::default());
    program.is_missing.set(true);
    app.agent_asks(0, Some("one"), &new_tab("https://example.com/"));
    assert_eq!(app.web_tabs().len(), 1);
    app.driver.wait(Duration::from_secs(4));
    assert_eq!(app.answered(), None);
    app.driver.wait(Duration::from_secs(1));
    let answer = app.answered().expect("an answer");
    assert_eq!(answer["error"]["code"], "browser_timeout");
    assert_eq!(answer["error"]["retryable"], true);
    assert_eq!(app.web_tabs(), []);
}

#[test]
fn a_window_offers_itself_with_what_it_can_do() {
    let (app, _program) = browsing(&Rc::default());
    let other = app.beside();
    let offer = |app: &App| {
        let offers = app.asked.browsing.offers.borrow();
        let [offer] = &offers[..] else {
            panic!("{offers:?}");
        };
        serde_json::to_value(offer).expect("JSON")
    };
    let (first, second) = (offer(&app), offer(&other));
    let commands = json!([
        "list_tabs",
        "new_tab",
        "navigate",
        "back",
        "forward",
        "reload",
        "screenshot",
        "resize",
        "close_tab",
        "wait",
        "type",
        "keypress",
        "scroll",
        "evaluate",
        "logs",
        "snapshot",
        "click",
        "fill",
        "select",
        "hover",
        "drag",
        "upload",
    ]);
    assert_eq!(first["supportedCommands"], commands);
    assert_eq!(first["hostKind"], "desktop app");
    let label = |offer: &Value| offer["label"].as_str().expect("a name").to_owned();
    assert!(label(&first).starts_with("Desktop · Window 1 ("));
    assert!(label(&second).starts_with("Desktop · Window 2 ("));
    assert_ne!(first["instanceId"], second["instanceId"]);
}

#[test]
fn an_app_without_web_pages_offers_none() {
    let app = App::open(WIDE);
    assert_eq!(*app.asked.browsing.offers.borrow(), []);
}

#[test]
fn the_offer_ends_with_the_window() {
    let (app, _program) = browsing(&Rc::default());
    let App {
        mut driver,
        screens,
        asked,
        ..
    } = app.beside();
    assert_eq!(asked.browsing.asks.borrow().len(), 1);
    drop(screens);
    driver.update(|window, _| window.remove_window());
    assert_eq!(asked.browsing.asks.borrow().len(), 0);
    assert_eq!(app.asked.browsing.asks.borrow().len(), 1);
}

#[test]
fn the_page_of_an_agent_shows_what_it_is_once_the_person_comes() {
    let (mut app, program, _) = with_tab();
    let made = app.agent_gets("one", &new_tab("https://example.com/a"));
    let id = made["browserId"].as_str().expect("an id").to_owned();
    program.take();
    app.driver.click(&list::tab(&Subject::Browser(id.clone())));
    assert!(app.is_there(&browser::page(&BrowserId(id))));
    // It is the same page, now with the size of its pane.
    let asked = program.take();
    let is_new = |ask: &Ask| matches!(ask, Ask::Open { .. });
    let has_size = |ask: &Ask| matches!(ask, Ask::Page { ask: PageAsk::Resize { view }, .. } if view.width != 1280);
    assert!(!asked.iter().any(is_new), "{asked:?}");
    assert!(asked.iter().any(has_size), "{asked:?}");
}
