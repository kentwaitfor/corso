//! The message box while what is around it changes, from browser tests of the original.

use corso_screens::Reach;
use corso_ui::storage::Storage;
use corso_workspaces_view::new_workspace::names as fields;

use super::hosts::SECOND;
use super::new_agents::NEW_AGENT;
use super::new_workspace::{open_page, told};
use super::rewind::FRAME;
use super::*;

/// Chat "a", whose agent has a command.
fn with_command(size: Size<Pixels>) -> App {
    let mut app = App::open(size);
    *app.asked.commands.borrow_mut() = Ok(vec!["help".into()]);
    app.tell(agents());
    if size == PHONE {
        app.driver.click(&shell::MENU_BUTTON);
        app.driver.wait(Duration::from_secs(1));
    }
    app.driver.click(&row("one"));
    app.driver.wait(Duration::from_secs(1));
    app.load("a", Status::Ready, true);
    app.driver.click(&composer::TEXT);
    app.driver.type_text("/");
    app.settle();
    app
}

fn is_over_the_box(app: &mut App) -> bool {
    let list = app.driver.find(&composer::COMPLETION).expect("the list");
    let own = app.driver.find(&composer::BOX).expect("the box");
    let is_close = |one: Pixels, other: Pixels| (one - other).abs() <= px(4.);
    is_close(list.left(), own.left())
        && is_close(list.size.width, own.size.width)
        && list.bottom() <= own.top()
}

/// `composer-autocomplete.spec.ts`.
#[test]
fn the_offered_commands_stay_over_the_box() {
    let mut app = with_command(size(px(1928.), px(1044.)));
    assert!(is_over_the_box(&mut app));
    for toggle in [shell::EXPLORER_TOGGLE, shell::EXPLORER_TOGGLE] {
        let before = app.driver.find(&composer::BOX);
        app.driver.click(&toggle);
        app.settle();
        app.driver.click(&composer::TEXT);
        app.settle();
        assert_ne!(app.driver.find(&composer::BOX), before);
        assert!(app.is_there(&composer::completion("/help")));
        assert!(is_over_the_box(&mut app));
    }
}

/// `composer-autocomplete.spec.ts`.
#[test]
fn on_a_phone_the_sidebar_is_over_the_offered_commands() {
    let mut app = with_command(PHONE);
    let offered = composer::completion("/help");
    assert!(app.is_there(&offered));
    app.driver.click(&shell::MENU_BUTTON);
    app.driver.wait(Duration::from_secs(1));
    assert!(app.is_there(&row("one")));
    assert!(!app.is_there(&offered));
    app.driver.click(&row("one"));
    app.driver.wait(Duration::from_secs(1));
    app.driver.click(&composer::TEXT);
    app.settle();
    assert!(app.is_there(&offered));
}

/// `composer-control-density.spec.ts`: no picture shows the buttons folded first.
#[test]
fn another_tab_has_its_buttons_in_place_at_once() {
    let modes = json!([{ "id": "ask", "label": "Ask" }, { "id": "do", "label": "Do" }]);
    let own = json!({ "currentModeId": "ask", "availableModes": modes });
    let mut app = App::open(WIDE);
    app.tell(["a", "b"].map(|id| agent(id, "one", &own)).into());
    app.driver.click(&row("one"));
    app.look_away();
    app.provide();
    app.load_all(&["a", "b"]);
    app.driver.press(NEW_AGENT);
    let draft = list::tab(&app.draft());
    app.pick_first_model();
    app.settle();
    for tab in [agent_tab("a"), agent_tab("b"), draft, agent_tab("a")] {
        app.driver.click(&tab);
        let mut shown = vec![];
        for _ in 0..30 {
            app.driver.wait(FRAME);
            shown.push([composer::MODEL, composer::MODE].map(|name| app.driver.find(&name)));
        }
        shown.dedup();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(shown[0].iter().all(Option::is_some), "{shown:?}");
    }
}

/// Keeps for the next new agent what an older app wrote.
fn with_last_used(last: &Value) -> App {
    let kept = Rc::new(Memory::default());
    kept.write(corso_composer::LastUsed::NAME, &last.to_string());
    let mut app = App::open_again(WIDE, &kept);
    app.tell(vec![agent("a", "one", &json!({}))]);
    app.driver.click(&row("one"));
    app
}

/// `workspace-draft-thinking-preferences.spec.ts`: the model has another name now.
#[test]
fn a_model_that_was_renamed_keeps_its_level() {
    let mut app = with_last_used(&json!({
        "provider": "mock",
        "providerPreferences": { "mock": {
            "model": "old", "thinkingByModel": { "old": "medium" },
        } },
    }));
    let levels = ["low", "medium", "high"].map(|id| json!({ "id": id, "label": id }));
    let provider = from(json!({
        "provider": "mock", "status": "ready", "defaultModeId": null, "modes": [],
        "models": [{
            "provider": "mock", "id": "new", "label": "New", "aliases": ["old"],
            "thinkingOptions": levels, "defaultThinkingOptionId": "low",
        }],
    }));
    let screens = app.screens.clone();
    app.driver.update(|window, cx| {
        let all = vec![provider].into();
        screens.update(cx, |own, cx| {
            own.follow_providers(folder("/"), all, window, cx)
        });
    });
    app.driver.press(NEW_AGENT);
    app.settle();
    assert_eq!(app.model(), "Select model (New)");
    let level = app.driver.heard(&composer::THINKING).expect("a button");
    let level = level.label.expect("its words");
    assert!(level.contains("Medium"), "{level}");
}

fn offline() -> Told {
    Told {
        host: None,
        is_connected: false,
        reach: Reach::Offline,
        ..Told::default()
    }
}

/// `new-workspace-preselect.spec.ts`: the first host is saved, but can't be reached.
#[test]
fn a_new_workspace_is_for_the_host_that_is_there() {
    let mut app = App::open(WIDE);
    app.add_second();
    app.tell_as("host", offline());
    app.tell_as(SECOND, told());
    app.driver.click(&list::row(&WorkspaceKey {
        host: HostId(SECOND.into()),
        id: "one".into(),
    }));
    app.look_away();
    app.driver.click(&shell::SIDEBAR_NEW_WORKSPACE);
    app.settle();
    assert_eq!(app.made_on(), Some(HostId(SECOND.into())));
}

/// `new-workspace-entry.spec.ts`: the project of the last time is gone.
#[test]
fn a_project_that_is_gone_leaves_the_page_usable() {
    let mut app = open_page(WIDE);
    app.driver.type_text("Go");
    let projects = |ids: &[&str]| {
        let mut shown = directory(vec![]);
        let project = |id: &&str| {
            from(json!({
                "projectId": id, "projectDisplayName": id, "projectRootPath": format!("/{id}"),
                "projectKind": "git", "projectCustomName": null,
            }))
        };
        shown.workspaces = Workspaces::new(ids.iter().map(project), []);
        Told {
            directory: shown,
            ..told()
        }
    };
    app.follow(projects(&["other"]));
    app.settle();
    assert_eq!(app.written(), "Go");
    let other = corso_workspaces::ProjectKey(json!(["host", "other"]).to_string());
    app.pick(&fields::PROJECT, &fields::project(&other));
    app.driver.click(&composer::TEXT);
    app.driver.press("backspace backspace");
    app.driver.click(&composer::CREATE);
    assert_eq!(app.source()["path"], "/other");
}
