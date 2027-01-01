//! What the list of hosts in the sidebar leads to, with a made-up daemon on this machine and a host
//! that is not there.

use corso_hosts::{Reached, Registry, ServerId};
use corso_hosts_view::names::WAYS;
use corso_settings_view::names::HOSTS_CARD;
use corso_ui::names::{Name, SIDEBAR_ADD_HOST, SIDEBAR_HOSTS, listed_host};
use corso_ui::picker::PICKER;
use corso_workspaces::HostId;
use corso_workspaces_view::names::MANAGE_HOSTS;
use corso_workspaces_view::new_workspace::Link;
use gpui::{AnyWindowHandle, Modifiers, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use super::finding_tests::{at, way};
use super::refused_tests::{is_there, until};

fn click(app: &mut TestAppContext, window: AnyWindowHandle, name: &Name) {
    until(app, name.as_str(), |app| is_there(app, window, name));
    let mut window = VisualTestContext::from_window(window, app);
    let name: &'static str = name.as_str().to_owned().leak();
    let place = window.debug_bounds(name).expect("it was there").center();
    window.simulate_click(place, Modifiers::default());
}

#[test]
fn the_list_shows_all_hosts_and_leads_to_their_settings() {
    let network = Runtime::new().unwrap();
    let _guard = network.enter();
    let one = way(&network, "one");
    let mut app = TestAppContext::single();
    let kept = crate::windows::tests::start(&mut app);
    kept.hosts.update(&mut app, |hosts, cx| {
        let keep = |hosts: &mut Registry, now: &str| {
            // Nothing listens at the first port of all.
            for (id, port) in [("one", one.port), ("two", 1)] {
                let reached = Reached {
                    server_id: ServerId::new(id).unwrap(),
                    label: None,
                    connection: at(port),
                    password: None,
                };
                hosts.keep(reached, now);
            }
        };
        hosts.change(keep, cx);
    });
    let (window, daemons) = crate::windows::tests::open(&kept, &mut app);
    let listed = |app: &TestAppContext| {
        let listed = daemons.read_with(app, |daemons, cx| daemons.listed(cx));
        listed.unwrap()
    };
    until(&mut app, "the connection", |app| {
        listed(app).iter().any(|host| host.link == Link::Online)
    });

    click(&mut app, window, &SIDEBAR_HOSTS);
    // Long before the first regular check.
    until(&mut app, "how long it takes to answer", |app| {
        listed(app).iter().any(|host| host.note.is_some())
    });
    let ids: Vec<_> = listed(&app).into_iter().map(|host| host.id).collect();
    assert_eq!(ids, ["one", "two"]);

    click(&mut app, window, &SIDEBAR_ADD_HOST);
    until(&mut app, "the ways to add one", |app| {
        is_there(app, window, &WAYS)
    });
    VisualTestContext::from_window(window, &app).simulate_keystrokes("escape");
    until(&mut app, "no ways", |app| !is_there(app, window, &WAYS));

    // Also of a host that can't be reached.
    click(&mut app, window, &SIDEBAR_HOSTS);
    click(&mut app, window, &listed_host("two"));
    let of = daemons.read_with(&app, |daemons, cx| {
        let shell = daemons.shell.upgrade().unwrap();
        assert!(shell.read(cx).has_front());
        daemons.settings_of.clone()
    });
    assert_eq!(of.unwrap(), Some(HostId("two".into())));
    VisualTestContext::from_window(window, &app).simulate_keystrokes("escape");

    click(&mut app, window, &SIDEBAR_HOSTS);
    click(&mut app, window, &MANAGE_HOSTS);
    until(&mut app, "the page with the hosts", |app| {
        is_there(app, window, &HOSTS_CARD)
    });
    assert!(!is_there(&app, window, &PICKER));
}
