//! The folder that a window was opened with.

use corso_workspaces_view::names as list;

use super::hosts::SECOND;
use super::importing::{with_two_hosts, without_workspaces};
use super::*;

impl App {
    fn open_folder(&mut self, folder: &str, asks: bool) {
        let screens = self.screens.clone();
        self.driver.update(|window, cx| {
            screens.update(cx, |screens, cx| {
                screens.open_launched_folder(folder.into(), asks, window, cx);
            });
        });
    }

    fn added(&mut self) -> Vec<String> {
        self.settle();
        let mut asked = self.asked.take();
        asked.retain(|asked| asked.starts_with("add "));
        asked
    }
}

#[test]
fn a_folder_goes_to_the_only_host() {
    let mut app = App::open(WIDE);
    app.tell(agents());
    app.open_folder(" ", false);
    assert!(app.added().is_empty());
    app.open_folder(" /src/alpha ", false);
    assert_eq!(app.added(), ["add /src/alpha"]);
    assert!(!app.is_there(&list::HOST_PANEL));
    // It is done, whatever the host tells next.
    app.tell(agents());
    assert!(app.added().is_empty());
}

#[test]
fn a_folder_waits_for_the_connection() {
    let mut app = App::open(WIDE);
    app.tell_while(agents(), false);
    app.open_folder("/src/alpha", false);
    assert!(app.added().is_empty());
    app.tell(agents());
    assert_eq!(app.added(), ["add /src/alpha"]);
}

/// The app's own daemon did not start, so the folder may be on another machine than the host.
#[test]
fn the_user_can_be_asked_about_the_only_host() {
    let mut app = App::open(WIDE);
    app.tell(agents());
    app.open_folder("/src/alpha", true);
    assert!(app.added().is_empty());
    app.driver.click(&list::host_row("host"));
    assert_eq!(app.added(), ["add /src/alpha"]);
}

#[test]
fn with_two_hosts_the_user_says_where_a_folder_is() {
    let mut app = with_two_hosts();
    let told = Told {
        directory: without_workspaces(),
        ..App::told(vec![], true)
    };
    app.tell_as(SECOND, told);
    app.open_folder("/src/alpha", false);
    assert!(app.is_there(&list::HOST_PANEL));
    assert!(app.added().is_empty());
    app.driver.click(&list::host_row(SECOND));
    assert_eq!(app.added(), ["add /src/alpha"]);
    assert!(!app.is_there(&list::IMPORTING));

    // Who does not say it, and imports something later, adds nothing.
    app.open_folder("/src/beta", false);
    app.driver.press("escape");
    app.ask_to_import();
    app.driver.click(&list::host_row("host"));
    assert!(app.added().is_empty());
    assert!(app.is_there(&list::IMPORTING));
}

#[test]
fn a_folder_is_tried_once_more_after_a_lost_connection() {
    let mut app = App::open(WIDE);
    app.tell(agents());
    app.asked.is_broken.set(true);
    let (screens, host) = (app.screens.clone(), app.host.clone());
    app.driver.update(|window, cx| {
        screens.update(cx, |screens, cx| {
            screens.open_launched_folder("/src/alpha".into(), false, window, cx);
            screens.follow(&host, App::told(agents(), false), window, cx);
        });
    });
    assert_eq!(app.added(), ["add /src/alpha"]);
    for tries in [1, 0] {
        app.tell(agents());
        assert_eq!(app.added().len(), tries);
    }
}
