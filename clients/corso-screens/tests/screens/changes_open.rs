//! Changes that are open while files and branches change.

use corso_changes::Diff;
use corso_changes_view::names as changes;
use corso_client::checkouts::{CheckoutStatus, Fetched};
use corso_client::directory::{Shown, Workspaces};
use corso_protocol::CheckoutStatusResponsePayload;
use corso_screens::FromCheckout;
use corso_ui::names::diff_header;
use corso_ui::question;
use corso_ui::tree::pressed;
use corso_workspaces::{ExplorerView, Launch};

use super::explorer::{beside, changed, explorer_tab, in_git, sees_changes};
use super::*;

/// As if the first lines of "README.md" had been edited, so many times.
fn edited(times: u64) -> FromCheckout {
    let mut file = changed("README.md");
    file.additions = times;
    FromCheckout::Changes(Diff::Files {
        files: vec![Arc::new(file)],
        is_too_large: false,
    })
}

fn nothing_changed() -> FromCheckout {
    FromCheckout::Changes(Diff::Files {
        files: vec![],
        is_too_large: false,
    })
}

fn on_branch(branch: &str) -> FromCheckout {
    let said: CheckoutStatusResponsePayload = from(json!({
        "cwd": "/repo", "requestId": "r", "error": null, "isGit": true, "hasRemote": false,
        "isPaseoOwnedWorktree": false, "repoRoot": "/repo", "currentBranch": branch,
        "isDirty": false, "baseRef": "main", "aheadBehind": { "ahead": 0, "behind": 0 },
        "aheadOfOrigin": null, "behindOfOrigin": null, "remoteUrl": null,
    }));
    FromCheckout::Status(Fetched {
        value: Some(Arc::new(CheckoutStatus::from(&said))),
        ..Fetched::default()
    })
}

/// The workspaces, of which "one" has a name that its user gave it.
fn with_title(title: &str) -> Shown {
    let mut shown = directory_in("/repo", agents(), &["one", "two"]);
    let all = std::mem::take(&mut shown.workspaces);
    let own = all.iter().map(|own| {
        let mut said = serde_json::to_value(own).expect("it can be written");
        if said["id"] == "one" {
            said["title"] = title.into();
            said["name"] = title.into();
        }
        from(said)
    });
    shown.workspaces = Workspaces::new(all.projects().cloned(), own.collect::<Vec<_>>());
    shown
}

/// `changes-first-edit.spec.ts`: Changes follows the first edit to a clean workspace without
/// reloading, and so does the full diff.
#[test]
fn the_first_edit_shows_in_changes_that_were_empty() {
    let mut app = beside(WIDE);
    app.show_checkout(in_git());
    app.driver.click(&shell::EXPLORER_TOGGLE);
    app.driver.click(&explorer_tab(ExplorerView::Changes));
    app.show_checkout(nothing_changed());
    let file = pressed(&changes::file(0));
    assert!(app.is_there(&changes::MESSAGE));
    assert!(!app.is_there(&file));
    app.of_explorer();

    app.show_checkout(edited(1));
    assert!(app.is_there(&file) && !app.is_there(&changes::MESSAGE));
    let narrow = app.place(&changes::COUNTS).size.width;
    app.show_checkout(edited(200));
    assert!(app.place(&changes::COUNTS).size.width > narrow, "it counts");
    assert!(app.of_explorer().is_empty(), "nobody asked again");

    app.show_checkout(nothing_changed());
    app.driver.click(&changes::OPTIONS);
    app.driver.click(&changes::OPEN_TAB);
    app.settle();
    assert!(app.is_there(&list::tab(&Subject::CHANGES)));
    assert!(!app.is_there(&diff_header(0)));
    app.show_checkout(edited(1));
    app.settle();
    assert!(app.is_there(&diff_header(0)));
}

/// `changes-first-edit.spec.ts`: a directly opened Diff tab follows the first edit without an
/// active Changes tree.
#[test]
fn a_tab_of_changes_needs_no_tree_to_follow_the_first_edit() {
    let kept = Rc::new(Memory::default());
    let mut app = App::open_again(WIDE, &kept);
    app.tell_files(agents(), true);
    app.driver.click(&row("one"));
    app.show_checkout(in_git());
    app.driver.click(&list::NEW_TAB);
    app.driver.click(&list::new_tab(Launch::Diff));
    app.settle();
    let told = app.of_explorer();
    assert!(told.contains(&"changes All".into()), "{told:?}");
    app.show_checkout(nothing_changed());
    let header = diff_header(0);
    assert!(!app.is_there(&header));
    for times in [1, 2] {
        app.show_checkout(edited(times));
        app.settle();
        assert!(app.is_there(&header));
    }
    drop(app);

    let mut app = App::open_again(WIDE, &kept);
    app.tell_files(agents(), true);
    app.settle();
    app.show_checkout(in_git());
    app.show_checkout(edited(2));
    app.settle();
    assert!(app.is_there(&header));
}

/// `branch-switcher.spec.ts`: a custom workspace title stays in the header while the diff panel
/// switches the real branch.
#[test]
fn a_name_that_the_user_gave_stays_while_the_branch_changes() {
    let mut app = sees_changes(&Rc::default());
    let before = app.place(&list::HEADER_TITLE).size.width;
    app.follow(Told {
        directory: with_title("Payments Refactor"),
        ..App::told(agents(), true)
    });
    app.settle();
    let title = app.place(&list::HEADER_TITLE).size.width;
    assert!(title > before, "the name is a longer one");
    let branch = app.label(&changes::BRANCH).expect("a branch");
    assert!(branch.contains("feature"), "{branch}");

    app.show_checkout(on_branch("feature"));
    app.driver.click(&changes::BRANCH);
    let main = Name::of(changes::BRANCHES.as_str(), "option-0");
    app.driver.click(&main);
    if app.is_there(&question::QUESTION) {
        app.driver.press("escape");
    }
    let told = app.of_explorer();
    assert!(told.contains(&"switch main".into()), "{told:?}");
    app.show_checkout(on_branch("main"));
    app.settle();
    let branch = app.label(&changes::BRANCH).expect("a branch");
    assert!(branch.contains("main"), "{branch}");
    assert_eq!(app.place(&list::HEADER_TITLE).size.width, title);
}
