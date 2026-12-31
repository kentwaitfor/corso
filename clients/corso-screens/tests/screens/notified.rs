//! What a clicked notice is about.

use corso_workspaces::AgentKey;
use gpui::{Context, Window};

use super::*;

fn in_front(app: &mut App) -> Option<String> {
    let screens = app.screens.clone();
    let agent = app.driver.update(|_, cx| screens.read(cx).agent_in_front());
    agent.map(|agent| format!("{} on {}", agent.id(), agent.host().0))
}

fn click(app: &mut App, go: impl FnOnce(&mut Screens, &mut Window, &mut Context<Screens>)) {
    let screens = app.screens.clone();
    app.driver
        .update(|window, cx| screens.update(cx, |screens, cx| go(screens, window, cx)));
}

fn host() -> HostId {
    HostId("host".into())
}

#[test]
fn a_notice_leads_to_the_agent_wherever_it_works() {
    let mut app = App::open(WIDE);
    let none = json!({});
    app.tell(vec![
        agent("a", "one", &none),
        agent("b", "one", &none),
        agent("c", "two", &none),
    ]);
    assert_eq!(in_front(&mut app), None);
    for id in ["c", "b", "a"] {
        click(&mut app, |screens, window, cx| {
            screens.open_notified_agent(AgentKey::new(host(), AgentId::new(id)), window, cx);
        });
        assert_eq!(in_front(&mut app), Some(format!("{id} on host")));
        assert!(app.is_there(&agent_tab(id)));
    }
}

#[test]
fn a_notice_leads_to_a_terminal() {
    let mut app = App::open(WIDE);
    app.tell(agents());
    click(&mut app, |screens, window, cx| {
        let one = WorkspaceKey {
            host: host(),
            id: "one".into(),
        };
        screens.open_notified_workspace(one, Some("t"), window, cx);
    });
    app.list("one", &["s", "t"]);
    app.driver.wait(Duration::from_millis(150));
    assert_eq!(app.attached(), ["t"]);
    assert_eq!(in_front(&mut app), None);
}

#[test]
fn a_notice_of_a_host_that_is_gone_leads_to_a_new_workspace() {
    for is_host in [true, false] {
        let mut app = App::open(WIDE);
        app.tell(agents());
        let gone = HostId("gone".into());
        click(&mut app, |screens, window, cx| {
            if is_host {
                screens.open_notified_host(&gone, window, cx);
            } else {
                let id = "one".into();
                screens.open_notified_workspace(WorkspaceKey { host: gone, id }, None, window, cx);
            }
        });
        assert!(app.is_there(&names::NEW_WORKSPACE));
    }
}
