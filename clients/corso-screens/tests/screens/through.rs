//! Web pages that come through the computer of the daemon.

use std::num::NonZeroU16;
use std::rc::Rc;
use std::time::Duration;

use corso_browser::{Gate, GateState};
use corso_browser_view::names as browser;
use corso_files_view::names as file;
use corso_screens::{LeadsPages, PageLead, follow_gate};
use corso_shortcuts::Action;
use corso_ui::question::QUESTION;
use corso_workspaces_view::names as list;
use gpui::px;
use serde_json::json;

use super::browsing::{Program, browsing};
use super::files::with_kept_files;
use super::scripts::script;
use super::{App, Asked, agent, host};

const NEAR: &str = "http://localhost:3000/a";

impl LeadsPages for Asked {
    fn page_lead(&self, _: &gpui::App) -> PageLead {
        self.page_lead.get()
    }

    fn offer_tunnels(&self, _: &mut gpui::App) {}
}

impl App {
    pub fn leads(&mut self, is_near: bool, is_connected: bool) {
        self.asked.page_lead.set(PageLead {
            is_near,
            is_open: true,
            ink: None,
        });
        self.tell_while(vec![agent("a", "one", &json!({}))], is_connected);
    }
}

fn away() -> (App, Program) {
    let kept = with_kept_files(&[json!({ "path": "docs/a.md" })]);
    let (mut app, program) = browsing(&kept);
    app.leads(false, true);
    (app, program)
}

#[test]
fn a_page_waits_for_the_daemon_of_its_workspace() {
    let (mut app, program) = browsing(&Rc::default());
    app.leads(true, true);
    app.act(Action::NewBrowser);
    assert!(!app.is_there(&browser::ROUTING));
    program.opened();
    app.leads(false, false);
    let says = app.label(&browser::NO_ROUTE);
    assert_eq!(says.as_deref(), Some("Connecting to host..."));
    app.leads(false, true);
    assert!(program.opened().is_empty());
    let gate = Gate {
        port: NonZeroU16::new(5000),
        state: GateState::Up,
    };
    app.driver.update(|_, cx| follow_gate(&host(), gate, cx));
    app.driver.wait(Duration::from_millis(20));
    assert!(app.is_there(&browser::ROUTING) && !app.is_there(&browser::NO_ROUTE));
    assert_eq!(program.opened(), ["about:blank"]);
}

#[test]
fn a_service_over_there_opens_in_a_tab() {
    let (mut app, _program) = away();
    app.tell_scripts(&json!([script("web", "running")]));
    app.driver.click(&list::SCRIPTS_BUTTON);
    app.press_script("open");
    app.driver.wait(Duration::from_millis(200));
    // Nobody is asked, because no other browser could show it.
    assert!(!app.is_there(&QUESTION));
    assert_eq!(app.page_addresses(), ["http://localhost:3000"]);
    assert_eq!(app.driver.opened_url(), None);
}

#[test]
fn a_link_to_over_there_opens_in_a_tab() {
    let press = |link: &str, is_near: bool| {
        let (mut app, _program) = away();
        app.leads(is_near, true);
        app.find_file("docs/a.md", &format!("[there]({link})"));
        app.look_away();
        let page = app.driver.find(&file::MARKDOWN).expect("the page");
        app.driver
            .click_at(page.origin + gpui::point(px(12.), px(12.)));
        app.driver.wait(Duration::from_millis(200));
        (app.page_addresses(), app.driver.opened_url())
    };
    let (example, nothing) = ("https://example.com/a", Vec::<String>::new());
    assert_eq!(
        press(example, false),
        (nothing.clone(), Some(example.into()))
    );
    assert_eq!(press(NEAR, false), (vec![NEAR.into()], None));
    // Every browser can show what is on this computer.
    assert_eq!(press(NEAR, true), (nothing, Some(NEAR.into())));
}
