//! Removing a project.

use corso_client::workspaces::Removed;
use corso_screens::{Answer, Removal, RemovesProjects};
use corso_ui::question;
use corso_workspaces::{HostId, ProjectHome};
use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;

use super::hosts::SECOND;
use super::{App, Asked, WIDE, agents, from, row, workspace_archives::loss};

impl RemovesProjects for Asked {
    fn remove_project(&self, project: &str, force: bool) -> Answer<Removed> {
        let how = if force { " with all in it" } else { "" };
        self.note(format!("remove {project}{how}"));
        let done = self.removals.borrow_mut().pop_front();
        self.answer(done.unwrap_or(Removed::Done))
    }
}

fn project() -> ProjectHome {
    ProjectHome {
        host: HostId("host".into()),
        id: "repo".into(),
    }
}

impl App {
    /// As a page that offers it does. What came of it is in the list then.
    pub(super) fn remove(&mut self) -> Rc<RefCell<Vec<Removal>>> {
        self.remove_from(&[project()])
    }

    fn remove_from(&mut self, homes: &[ProjectHome]) -> Rc<RefCell<Vec<Removal>>> {
        let ended = Rc::new(RefCell::new(vec![]));
        let (screens, out) = (self.screens.clone(), ended.clone());
        self.driver.update(|window, cx| {
            screens.update(cx, |screens, cx| {
                let then = move |removal, _: &mut _, _: &mut _| out.borrow_mut().push(removal);
                screens.remove_project(homes, "repo", then, window, cx);
            });
        });
        self.settle();
        ended
    }

    pub(super) fn removed(&self) -> Vec<String> {
        let mut asked = self.asked.take();
        asked.retain(|one| one.starts_with("inspect") || one.starts_with("remove"));
        asked
    }
}

#[test]
fn a_project_is_removed_once_the_user_agrees() {
    let mut app = App::open_to_archive(&[]);
    let ended = app.remove();
    assert!(app.is_there(&question::QUESTION));
    let again = app.remove();
    assert_eq!(*again.borrow(), [Removal::Busy]);
    app.driver.click(&question::NO);
    app.settle();
    assert_eq!(*ended.borrow(), [Removal::Canceled]);
    assert_eq!(app.removed(), ["inspect one two"]);

    let ended = app.remove();
    app.driver.click(&question::YES);
    app.settle();
    assert_eq!(*ended.borrow(), [Removal::Removed]);
    assert_eq!(app.removed(), ["inspect one two", "remove repo"]);
}

#[test]
fn a_project_that_is_blocked_is_asked_about_again() {
    let mut app = App::open_to_archive(&[loss("Work is lost")]);
    let blocked = || Removed::Blocked(vec![("two".into(), vec![loss("More is lost")])]);
    app.asked
        .removals
        .borrow_mut()
        .extend([blocked(), blocked()]);
    let ended = app.remove();
    app.driver.click(&question::YES);
    app.settle();
    assert_eq!(
        app.removed(),
        ["inspect one two", "remove repo with all in it"]
    );
    assert!(app.is_there(&question::QUESTION));
    app.driver.click(&question::YES);
    app.settle();
    assert_eq!(app.removed(), ["remove repo with all in it"]);
    assert_eq!(*ended.borrow(), [Removal::Failed]);
    let text = "Failed to remove some workspaces";
    assert_eq!(app.message().as_deref(), Some(text));
}

#[test]
fn the_user_reads_why_a_project_stays() {
    let mut app = App::open_to_archive(&[]);
    app.asked.is_broken.set(true);
    assert_eq!(*app.remove().borrow(), [Removal::Failed]);
    assert_eq!(app.message().as_deref(), Some("It took too long"));

    // An older daemon can't do it. As in Paseo, the user is asked before.
    app.asked.is_broken.set(false);
    app.tell(agents());
    app.asked.take();
    let ended = app.remove();
    app.driver.click(&question::YES);
    app.settle();
    assert_eq!(*ended.borrow(), [Removal::Failed]);
    let text = "Update the host to remove projects.";
    assert_eq!(app.message().as_deref(), Some(text));
    assert!(app.removed().is_empty());
}

#[test]
fn a_project_is_removed_from_all_its_hosts_together() {
    let mut app = App::open_to_archive(&[]);
    app.add_second();
    let tell = |app: &mut App, is_able: bool| {
        let mut there = App::told(agents(), true);
        there.host = Some(SECOND.into());
        there.workspaces.tells_losses = true;
        there.workspaces.removes_projects = is_able;
        app.tell_as(SECOND, there);
        app.asked.take();
    };
    let there = ProjectHome {
        host: HostId(SECOND.into()),
        ..project()
    };
    let homes = [project(), there];

    // One that can't do it keeps the others from it.
    tell(&mut app, false);
    let ended = app.remove_from(&homes);
    app.driver.click(&question::YES);
    app.settle();
    assert_eq!(*ended.borrow(), [Removal::Failed]);
    assert_eq!(app.removed(), ["inspect one two", "inspect one two"]);

    // The user is asked again only for the one that found more.
    tell(&mut app, true);
    let more = Removed::Blocked(vec![("two".into(), vec![loss("More is lost")])]);
    app.asked
        .removals
        .borrow_mut()
        .extend([Removed::Done, more]);
    let ended = app.remove_from(&homes);
    app.driver.click(&question::YES);
    app.settle();
    let asked = app.removed();
    assert_eq!(asked[2..], ["remove repo", "remove repo"]);
    app.driver.click(&question::YES);
    app.settle();
    assert_eq!(app.removed(), ["remove repo with all in it"]);
    assert_eq!(*ended.borrow(), [Removal::Removed]);
}

/// `destructive-confirmations.spec.ts`: confirms before archiving a workspace, and before removing a
/// project, with an agent at work. `corso-workspaces` tests the words below the question.
#[test]
fn nothing_goes_with_an_agent_at_work_before_a_person_agrees() {
    let mut app = App::open(WIDE);
    let loss = json!({ "message": "", "code": "agents.running", "params": { "count": 1 } });
    app.asked.losses.replace(Some(vec![from(loss)]));
    let running = super::agent("a", "one", &json!({ "status": "running" }));
    let idle = super::agent("b", "two", &json!({}));
    app.tell_able(vec![running, idle]);
    app.driver.click(&row("one"));
    app.asked.take();
    let asks = |app: &mut App| {
        let question = app.driver.heard(&question::QUESTION);
        question.and_then(|question| question.label)
    };

    app.choose("one", "archive");
    let asked = asks(&mut app).expect("a question");
    assert!(asked.contains("Archive \"one\""), "{asked}");
    app.driver.click(&question::NO);
    app.settle();
    assert_eq!(app.archived(), ["inspect one"]);
    assert!(app.is_there(&row("one")));

    let ended = app.remove();
    let asked = asks(&mut app).expect("a question");
    assert!(asked.contains("Remove project?"), "{asked}");
    app.driver.click(&question::NO);
    app.settle();
    assert_eq!(*ended.borrow(), [Removal::Canceled]);

    app.choose("one", "archive");
    app.driver.click(&question::YES);
    app.settle();
    let told = app.archived();
    assert!(
        told.last()
            .is_some_and(|told| told.starts_with("archive one")),
        "{told:?}"
    );
}
