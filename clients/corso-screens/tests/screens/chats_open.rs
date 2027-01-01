//! An open chat while other things happen, from browser tests of the original.

use std::task::Waker;

use corso_client::chat::{Content, Image, Prompt, Reply, Row};
use corso_ui::link_menu::{LINK_MENU, OPEN, OPEN_IN_PASEO};

use super::archiving::{REOPEN, archived, close_agent, gone, there, with_agents};
use super::files::{file_tab, of_files};
use super::links;
use super::rewind::{FRAME, ROW, said, show_row};
use super::*;

fn prompt(id: &str) -> Row {
    let prompt = Prompt {
        text: format!("Prompt {id}"),
        message_id: Some(id.into()),
        ..Prompt::default()
    };
    Row {
        id: id.into(),
        ..said(Content::Prompt(prompt))
    }
}

/// `agent-message-rewind.spec.ts`: what the agent went back from is gone for good.
#[test]
fn a_chat_that_went_back_stays_so_through_a_reload_and_an_archive() {
    let shows = |app: &mut App| {
        app.settle();
        ["first", "second", "third"].map(|id| app.is_there(&chat::prompt(id)))
    };
    let mut own = there("a");
    own.said.capabilities.supports_rewind_conversation = Some(true);
    let mut app = with_agents(vec![own, there("b")]);
    app.load_rows("a", vec![prompt("first"), prompt("second")]);
    app.settle();
    app.driver.click(&chat::rewind("second"));
    app.driver.click(&chat::REWIND_CONVERSATION);
    app.driver.wait(FRAME);
    let asked = app.asked.take();
    assert_eq!(asked, ["rewind a to second with Conversation"]);
    app.load_rows("a", vec![prompt("first")]);
    assert_eq!(shows(&mut app), [true, false, false]);
    let after = || vec![prompt("first"), prompt("third")];
    app.load_rows("a", after());

    app.driver.right_click(&agent_tab("a"));
    let own = Subject::Agent("a".into());
    app.driver.click(&list::tab_menu_item(&own, "reload-agent"));
    app.driver.wait(FRAME);
    assert_eq!(app.asked.take(), ["reload a"]);
    assert_eq!(app.said(), "Reloaded agent");
    app.load_rows("a", after());
    assert_eq!(shows(&mut app), [true, false, true]);

    close_agent(&mut app, "a");
    app.tell(vec![gone("a"), there("b")]);
    app.driver.press(REOPEN);
    app.load_rows("a", after());
    assert!(app.is_there(&names::ARCHIVED));
    assert_eq!(shows(&mut app), [true, false, true]);
    app.asked.take();
    app.driver.click(&names::UNARCHIVE);
    assert_eq!(archived(&app), ["bring back known a"]);
    app.tell(vec![there("a"), there("b")]);
    assert!(app.is_there(&composer::TEXT));
    assert_eq!(shows(&mut app), [true, false, true]);
}

/// `rewind-menu.ui-contract.spec.ts`: a picture that is gone does not keep the text away.
#[test]
fn a_message_comes_back_without_a_picture_that_is_gone() {
    let mut app = App::open(WIDE);
    let mut own = there("a");
    own.said.capabilities.supports_rewind_conversation = Some(true);
    app.tell(vec![own]);
    app.driver.click(&row("one"));
    let picture = json!({
        "id": "p", "fileName": "shot.svg", "mimeType": "image/svg+xml", "size": 1,
        "path": "/there/shot.svg",
    });
    let prompt = Prompt {
        text: "Look at it".into(),
        message_id: Some("m".into()),
        images: vec![Image::Uploaded(from(picture))],
        ..Prompt::default()
    };
    // The daemon can't read the picture, but does all else.
    app.asked.is_broken.set(true);
    show_row(&mut app, Content::Prompt(prompt));
    let holds = app.asked.holds.clone();
    holds.replace(Some(Waker::noop().clone()));
    app.asked.take();
    app.driver.click(&chat::rewind(ROW));
    app.driver.click(&chat::REWIND_CONVERSATION);
    app.driver.wait(FRAME);
    assert_eq!(app.asked.take(), ["read /there/shot.svg in /"]);
    app.asked.is_broken.set(false);
    holds.take().expect("it is on its way").wake();
    app.driver.wait(FRAME);
    assert_eq!(app.asked.take(), ["rewind a to m with Conversation"]);
    assert_eq!(app.said(), "Some images could not be restored.");
    assert_eq!(app.written(), "Look at it");
    assert!(!app.is_there(&composer::TRAY));
    app.driver.press("enter");
    assert_eq!(app.asked.take(), ["send a: Look at it"]);
}

/// `sandbox-file-links.spec.ts`: Codex writes such links.
#[test]
fn a_link_into_the_sandbox_opens_the_file_behind_it() {
    let mut app = links::said("[Sandbox link](sandbox:/repo/guide.md)");
    assert_eq!(
        links::press(&mut app),
        [
            "list guide.md in /repo",
            "open guide.md in /repo",
            "look at guide.md"
        ]
    );
    assert!(app.is_there(&file_tab("guide.md")));
}

fn of_file(action: &str) -> Name {
    Name::of(LINK_MENU.as_str(), action)
}

/// `file-link-context-menu.spec.ts`.
#[test]
fn a_link_in_a_chat_offers_what_it_leads_to() {
    let mut app = links::said("[data folder](data)");
    app.asked.files.folders.borrow_mut().insert("data".into());
    links::ask(&mut app);
    assert!(app.is_there(&of_file("reveal-in-files")) && app.is_there(&of_file("copy-path")));
    assert!(!app.is_there(&OPEN) && !app.is_there(&of_file("download")));

    let mut app = links::said("[settings](paseo://settings/general)");
    links::ask(&mut app);
    assert!(app.is_there(&OPEN_IN_PASEO) && !app.is_there(&OPEN));

    let mut app = links::said("[editor](vscode://file/tmp/example.ts)");
    links::ask(&mut app);
    assert_eq!(app.label(&OPEN).as_deref(), Some("Open in external app"));

    for nowhere in ["paseo://pair#offer=secret", "javascript:alert(1)"] {
        let mut app = links::said(&format!("[blocked]({nowhere})"));
        links::ask(&mut app);
        assert!(!app.is_there(&LINK_MENU), "{nowhere}");
        assert!(links::press(&mut app).is_empty(), "{nowhere}");
        assert_eq!(app.driver.opened_url(), None);
    }
}

/// `file-link-context-menu.spec.ts`.
#[test]
fn a_file_of_a_link_is_shown_in_the_explorer_while_the_chat_stays() {
    let mut app = links::said("[report](data/report.csv)");
    links::ask(&mut app);
    app.driver.click(&of_file("reveal-in-files"));
    app.settle();
    let told = of_files(&app);
    assert!(told.contains(&"tree of /repo".to_owned()), "{told:?}");
    assert!(told.contains(&"list data".to_owned()), "{told:?}");
    assert!(app.is_there(&chat::reply("said")));
    assert!(!app.is_there(&file_tab("data/report.csv")));
}

/// `agent-tab-image-stability.spec.ts`: each of these names one file.
#[test]
fn a_picture_can_have_an_odd_path() {
    for (written, path) in [
        ("<My image Мои.png>", "My image Мои.png"),
        (
            "/repo/My%20image%20%D0%9C%D0%BE%D0%B8.png",
            "My image Мои.png",
        ),
        ("literal%2520name.png", "literal%20name.png"),
    ] {
        let mut app = App::open(WIDE);
        let own = agent("a", "one", &json!({ "cwd": "/repo" }));
        app.tell_files(vec![own], true);
        app.driver.click(&row("one"));
        app.asked.take();
        let reply = Reply {
            text: format!("![It]({written})"),
            message_id: None,
        };
        show_row(&mut app, Content::Reply(reply));
        app.settle();
        let asked = app.asked.take();
        let read = asked.iter().find(|asked| asked.starts_with("read"));
        let read = read.map(|read| read.replace("/repo/", ""));
        let wanted = format!("read {path} in /repo");
        assert_eq!(read.as_deref(), Some(&*wanted), "{written}");
    }
}

/// `workspace-agent-title-handoff.spec.ts`: the first message stays in view until the chat is there.
#[test]
fn nothing_covers_the_chat_of_a_new_agent() {
    let mut app = App::with_provider();
    app.driver.click(&list::NEW_TAB);
    app.driver.click(&list::NEW_AGENT);
    let Subject::Draft(draft) = app.draft() else {
        panic!("a draft");
    };
    app.driver.click(&composer::MODEL);
    app.driver.click(&composer::model("mock", "small"));
    app.driver.click(&composer::TEXT);
    app.driver.type_text("Keep it in view");
    app.driver.press("enter");
    let own = chat::prompt(&format!("{draft}:initial-message"));
    let shows = |app: &mut App| {
        app.settle();
        assert!(app.is_there(&own));
        for cover in [&names::CHAT_LOADING, &names::CHAT_FAILED, &names::UPDATING] {
            assert!(!app.is_there(cover), "{}", cover.as_str());
        }
    };
    shows(&mut app);
    app.tell(vec![there("a"), there("new")]);
    shows(&mut app);
    app.finish(Ok("new".into()));
    shows(&mut app);
    let label = app.label(&agent_tab("new"));
    assert_eq!(label.as_deref(), Some("new"));
    for status in [Status::Pending, Status::Ready] {
        app.load("new", status, false);
        shows(&mut app);
    }
    let title = json!({ "title": "A better title" });
    app.tell(vec![there("a"), agent("new", "one", &title)]);
    let label = app.label(&agent_tab("new"));
    assert_eq!(label.as_deref(), Some("A better title"));
}

/// `background-reconnect.spec.ts`.
#[test]
fn a_hidden_app_is_connected_again_when_it_is_looked_at() {
    let mut app = App::open(WIDE);
    app.tell(vec![there("a")]);
    app.driver.click(&row("one"));
    app.load_rows("a", vec![prompt("first")]);
    app.driver.type_text("Not sent");
    app.asked.take();
    app.driver.hide(true);
    app.tell_while(vec![there("a")], false);
    app.settle();
    app.tell_while(vec![there("a")], true);
    app.settle();
    assert!(!app.is_there(&names::RECONNECTING));
    app.driver.hide(false);
    app.settle();
    assert!(!app.is_there(&names::RECONNECTING));
    let asked = app.asked.take();
    assert!(!asked.contains(&"reach again".to_owned()), "{asked:?}");
    assert!(app.is_there(&chat::prompt("first")));
    assert_eq!(app.written(), "Not sent");
}
