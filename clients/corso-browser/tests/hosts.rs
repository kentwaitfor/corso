//! Which way the pages of a workspace on another computer come.

use std::cell::RefCell;
use std::num::NonZeroU16;
use std::rc::Rc;

use corso_browser::{
    Blocked, Browser, BrowserId, Browsers, Engine, Gate, GateState, HostName, Icons, Link, Pages,
    ProfileSlug, Route, Routing, Running, Way,
};
use corso_browser_link::{Ask, PageAsk, Partition, View};

const VIEW: View = View {
    width: 400,
    height: 300,
    scale: 1.,
};

#[derive(Clone, Default)]
struct Asked(Rc<RefCell<Vec<Ask>>>);

impl Engine for Asked {
    fn ask(&mut self, ask: &Ask) {
        self.0.borrow_mut().push(ask.clone());
    }
}

/// What happened to the page.
#[derive(Debug, PartialEq)]
enum Did {
    Opened(Option<Partition>),
    Closed,
}

struct Tab {
    pages: Pages,
    asked: Asked,
    id: BrowserId,
}

fn host() -> HostName {
    HostName::new("srv_box").unwrap()
}

fn port(port: u16) -> Option<NonZeroU16> {
    NonZeroU16::new(port)
}

fn of_host(name: &str) -> Did {
    // The folder must be the same after every start.
    let name = format!("e790e57dc1b85489bfa8e0947a8d757a{name}");
    Did::Opened(Partition::of_host(&name, port(5000).unwrap()))
}

impl Tab {
    /// In a workspace of the host, and on the screen.
    fn new(way: Way) -> Self {
        let id = BrowserId("tab".into());
        let asked = Asked::default();
        let mut pages = Pages::new(Browsers::default(), Icons::default());
        pages.add(Browser::new(id.clone(), Some("localhost:3000"), 0));
        pages.runs(Running::Yes(Box::new(asked.clone())));
        pages.follow_host(host(), way);
        pages.settle(&id, host());
        pages.show(&id, VIEW);
        Self { pages, asked, id }
    }

    fn up() -> Self {
        let mut tab = Self::new(Way::Open);
        tab.gate(GateState::Up);
        assert_eq!(tab.did(), [of_host("")]);
        tab
    }

    fn gate(&mut self, state: GateState) {
        let gate = Gate {
            port: port(5000),
            state,
        };
        self.pages.follow_gate(&host(), gate);
    }

    fn way(&mut self, way: Way) {
        self.pages.follow_host(host(), way);
    }

    fn did(&self) -> Vec<Did> {
        let did = |ask| match ask {
            Ask::Open { partition, .. } => Some(Did::Opened(partition)),
            Ask::Page {
                ask: PageAsk::Close,
                ..
            } => Some(Did::Closed),
            _ => None,
        };
        self.asked.0.take().into_iter().filter_map(did).collect()
    }

    fn route(&self) -> Route {
        self.pages.route(&self.id)
    }

    fn blocked(&self) -> Option<Blocked> {
        match self.route() {
            Route::Blocked { why, .. } => Some(why),
            _ => None,
        }
    }

    fn link(&self) -> Option<Link> {
        match self.route() {
            Route::Through { link, .. } => Some(link),
            _ => None,
        }
    }
}

#[test]
fn a_page_waits_until_it_can_come_through_its_host() {
    let mut tab = Tab::new(Way::Connecting);
    assert_eq!(tab.blocked(), Some(Blocked::Connecting));
    assert!(!tab.pages.need(&host()));
    tab.way(Way::Away);
    assert_eq!(tab.blocked(), Some(Blocked::Away));
    tab.way(Way::NeedsUpdate);
    assert_eq!(tab.blocked(), Some(Blocked::NeedsUpdate));
    tab.way(Way::Open);
    assert_eq!(tab.blocked(), Some(Blocked::Connecting));
    assert!(tab.pages.need(&host()));
    tab.gate(GateState::Connecting);
    tab.gate(GateState::Failed("no".into()));
    assert_eq!(tab.blocked(), Some(Blocked::Failed("no".into())));
    assert_eq!(tab.did(), []);
    tab.gate(GateState::Up);
    assert_eq!(tab.did(), [of_host("")]);
    assert_eq!(tab.link(), Some(Link::Up));
}

#[test]
fn a_page_stays_while_its_host_is_away() {
    let mut tab = Tab::up();
    for way in [Way::Connecting, Way::Away] {
        tab.way(way);
        assert_eq!(tab.link(), Some(Link::Reconnecting));
    }
    tab.way(Way::Open);
    for (state, link) in [
        (GateState::Lost, Link::Reconnecting),
        (GateState::Connecting, Link::Reconnecting),
        (GateState::Failed("no".into()), Link::Failed),
        (GateState::Up, Link::Up),
    ] {
        tab.gate(state);
        assert_eq!(tab.link(), Some(link));
    }
    assert_eq!(tab.did(), []);
    // An old daemon in its place is no way for it any more.
    tab.way(Way::NeedsUpdate);
    assert_eq!(tab.did(), [Did::Closed]);
    assert!(!tab.pages.is_shown(&tab.id));
    tab.way(Way::Open);
    assert_eq!(tab.did(), [of_host("")]);
}

#[test]
fn each_profile_waits_for_the_host_by_itself() {
    let mut tab = Tab::up();
    tab.gate(GateState::Lost);
    let work = ProfileSlug::read("work").unwrap();
    tab.pages.choose_profile(&tab.id, work);
    assert_eq!(tab.did(), [Did::Closed]);
    assert_eq!(tab.blocked(), Some(Blocked::Connecting));
    tab.gate(GateState::Up);
    assert_eq!(tab.did(), [of_host("-profile-work")]);
}

#[test]
fn somebody_browses_from_this_computer_instead() {
    let mut tab = Tab::up();
    let other = Some(host());
    tab.pages.choose_routing(&tab.id, Routing::Local);
    assert_eq!(tab.did(), [Did::Closed, Did::Opened(None)]);
    assert_eq!(tab.route(), Route::Here { other });
    assert!(!tab.pages.need(&host()));
    // It does not matter to the page any more how it goes with the host.
    tab.way(Way::NeedsUpdate);
    tab.gate(GateState::Lost);
    assert_eq!(tab.did(), []);
    tab.pages.choose_routing(&tab.id, Routing::Host);
    assert_eq!(tab.did(), [Did::Closed]);
    assert_eq!(tab.blocked(), Some(Blocked::NeedsUpdate));
}

#[test]
fn the_host_of_this_computer_needs_no_other_way() {
    let mut tab = Tab::new(Way::Near);
    assert_eq!(tab.did(), [Did::Opened(None)]);
    assert_eq!(tab.route(), Route::Here { other: None });
    // The app reaches it over the network from now on.
    tab.way(Way::Open);
    assert_eq!(tab.did(), [Did::Closed]);
    assert_eq!(tab.blocked(), Some(Blocked::Connecting));
}

#[test]
fn nothing_goes_out_from_this_computer_for_a_host_that_is_gone() {
    let mut tab = Tab::up();
    tab.pages.forget_host(&host());
    assert_eq!(tab.did(), [Did::Closed]);
    assert_eq!(tab.blocked(), Some(Blocked::Away));
}
