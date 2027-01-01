//! Who gets the keyboard after a person was elsewhere than in a terminal.

use corso_command_center::Tab;
use corso_command_center_view::names as center;
use corso_composer_view::names as composer;

use super::center::with;
use super::*;

/// Workspace "one" with the chat of agent "a" or with terminal "t", and "two" with terminal "u",
/// which is open.
fn two_workspaces(has_agent: bool) -> App {
    let mut app = App::open(WIDE);
    let mut agents = vec![];
    if has_agent {
        agents.push(agent("a", "one", &json!({})));
    }
    app.tell(agents);
    app.driver.click(&row("one"));
    if has_agent {
        app.load("a", Status::Ready, true);
    } else {
        app.list("one", &["t"]);
        app.show("t", granted("t"));
    }
    app.driver.click(&row("two"));
    app.list("two", &["u"]);
    app.show("u", granted("u"));
    app.look_away();
    app.settle();
    app.asked.take();
    app
}

impl App {
    /// To the workspace with this number.
    fn goes_to(&mut self, number: u8) {
        with(&mut self.driver, &number.to_string());
        self.settle();
        if number == 2 {
            self.show("u", granted("u"));
        }
        self.settle();
        self.asked.take();
    }
}

/// `terminal-retained-tab-stream.spec.ts`: workspace shortcuts return typing to chat after visiting
/// a terminal.
#[test]
fn a_chat_gets_what_is_typed_after_a_visit_to_a_terminal() {
    let mut app = two_workspaces(true);
    app.driver.update(|window, cx| window.blur(cx));
    app.goes_to(1);
    let mut draft = String::new();
    for word in ["first", "second", "third"] {
        app.goes_to(2);
        app.driver.type_text("x");
        assert_eq!(typed(&app), ["type u x"]);
        // A terminal would take the keys with Control.
        app.driver.update(|window, cx| window.blur(cx));
        app.goes_to(1);
        app.driver.type_text(word);
        draft += word;
        assert_eq!(app.written(), draft);
        assert!(app.driver.has_focus(&composer::TEXT));
        assert_eq!(typed(&app), [""; 0]);
    }
}

/// `terminal-retained-tab-stream.spec.ts`: workspace number shortcuts refocus a retained terminal.
#[test]
fn a_terminal_gets_the_keyboard_back_with_its_workspace() {
    let mut app = two_workspaces(false);
    for (number, terminal) in [(1, "t"), (2, "u"), (1, "t")] {
        app.driver.update(|window, cx| window.blur(cx));
        app.goes_to(number);
        app.driver.type_text("x");
        assert_eq!(typed(&app), [format!("type {terminal} x")]);
    }
}

/// `terminal-retained-tab-stream.spec.ts`: closing an overlay refocuses the terminal below it, also
/// after the focus moved inside the overlay, but does not steal it from a button.
#[test]
fn a_terminal_gets_the_keyboard_back_from_what_was_over_it() {
    let mut app = two_workspaces(false);
    for moves in [false, true] {
        app.driver.click(&shell::SIDEBAR_SEARCH);
        app.settle();
        assert!(app.driver.has_focus(&center::INPUT));
        if moves {
            app.driver.click(&center::tab(Tab::Workspaces));
        }
        app.driver.type_text("y");
        assert_eq!(typed(&app), [""; 0], "it is written above");
        app.driver.press("escape");
        app.settle();
        app.driver.type_text("x");
        assert_eq!(typed(&app), ["type u x"]);
    }
}

/// Not in a test of the original, where the text field of the terminal just stays.
#[test]
fn a_terminal_keeps_the_keyboard_while_its_daemon_is_away() {
    let mut app = two_workspaces(false);
    app.tell_while(vec![], false);
    app.settle();
    app.tell(vec![]);
    app.show("u", granted("u"));
    app.settle();
    app.asked.take();
    app.driver.type_text("x");
    assert_eq!(typed(&app), ["type u x"]);
}

/// `terminal-protocol-query.spec.ts`: lands image pastes in gesture order while typing stays live,
/// and a disconnect during upload reports one failure and input keeps working.
#[test]
fn a_terminal_goes_on_while_files_are_on_their_way() {
    let mut app = with_terminal();
    paste_picture(&mut app, 4);
    paste_picture(&mut app, 5);
    app.asked.take();
    app.driver.type_text("describe");
    assert!(app.is_there(&names::FILE_UPLOADING));
    assert_eq!(typed(&app).len(), "describe".len());
    app.driver.wait(WHILE);
    app.driver.wait(WHILE);
    assert_eq!(typed(&app).len(), 2, "both paths");
    assert_eq!(app.said(), "File uploaded");

    paste_picture(&mut app, 8);
    app.tell_while(vec![], false);
    app.driver.wait(WHILE);
    assert!(!app.is_there(&names::FILE_UPLOADING));
    assert_eq!(app.said(), "Failed to paste file: Host is not connected");
    app.tell(vec![]);
    app.show("t", granted("t"));
    app.driver.wait(WHILE * 2);
    app.asked.take();
    app.driver.type_text("a");
    assert_eq!(typed(&app), ["type t a"], "nothing of the picture");
}
