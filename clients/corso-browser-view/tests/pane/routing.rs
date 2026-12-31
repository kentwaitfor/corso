//! Pages that come through the computer of their workspace.

use std::num::NonZeroU16;

use corso_browser::{Gate, GateState, HostName, Way};
use corso_browser_view::{Gates, HostLook};
use corso_ui::icon::Icon;
use corso_ui::names::Name;
use gpui::{App, EntityId};

use super::*;

/// What was asked of it.
#[derive(Clone, Default)]
struct Doors(Rc<RefCell<Vec<String>>>);

impl Doors {
    fn note(&self, what: &str, host: &HostName) {
        self.0
            .borrow_mut()
            .push(format!("{what} {}", host.as_str()));
    }
}

impl Gates for Doors {
    fn open(&self, host: &HostName, _: &mut App) {
        self.note("open", host);
    }

    fn open_anew(&self, host: &HostName, _: &mut App) {
        self.note("again", host);
    }

    fn close(&self, host: &HostName, _: &mut App) {
        self.note("close", host);
    }
}

fn host() -> HostName {
    HostName::new("srv_box").unwrap()
}

struct There {
    person: Person,
    doors: Doors,
}

impl There {
    fn new(way: Way) -> Self {
        let person = Person::at(Some("localhost:3000"));
        let doors = Doors::default();
        let mut own = Self { person, doors };
        let (id, doors) = (own.person.id.clone(), own.doors.clone());
        own.change(move |tabs, cx| {
            tabs.set_gates(Box::new(doors));
            tabs.settle(&id, host(), cx);
        });
        own.way(1, way);
        own.person.asked();
        own
    }

    fn change(&mut self, change: impl FnOnce(&mut BrowserTabs, &mut Context<BrowserTabs>)) {
        let tabs = self.person.tabs.clone();
        self.person
            .driver
            .update(move |_, cx| tabs.update(cx, change));
        self.person.settle();
    }

    fn way(&mut self, window: u64, way: Way) {
        let look = HostLook {
            label: "Box".into(),
            machine: Icon::Server,
            ink: None,
        };
        let window = EntityId::from(window);
        self.change(move |tabs, cx| tabs.follow_host(&host(), window, (way, look), cx));
    }

    fn gate(&mut self, state: GateState) {
        let port = NonZeroU16::new(5000);
        self.change(move |tabs, cx| tabs.follow_gate(&host(), Gate { port, state }, cx));
    }

    fn says(&mut self, name: &Name) -> Option<String> {
        self.person.driver.heard(name)?.label
    }

    /// The ports through which pages opened since the last time.
    fn opened(&self) -> Vec<Option<u16>> {
        let of = |ask| match ask {
            Ask::Open { partition, .. } => {
                Some(partition.and_then(|own| own.proxy()).map(NonZeroU16::get))
            }
            _ => None,
        };
        self.person.asked().into_iter().filter_map(of).collect()
    }

    fn asked_doors(&self) -> Vec<String> {
        self.doors.0.take()
    }
}

#[test]
fn a_tab_of_this_computer_has_no_button_for_it() {
    let mut there = There::new(Way::Near);
    assert_eq!(there.says(&names::ROUTING), None);
    assert_eq!(there.says(&names::NO_ROUTE), None);
    assert!(there.asked_doors().is_empty());
}

#[test]
fn a_page_comes_through_its_host() {
    let mut there = There::new(Way::Connecting);
    let says = there.says(&names::NO_ROUTE);
    assert_eq!(says.as_deref(), Some("Connecting to Box..."));
    assert!(there.asked_doors().is_empty());
    there.way(1, Way::Open);
    assert_eq!(there.asked_doors(), ["open srv_box"]);
    there.gate(GateState::Up);
    assert_eq!(there.opened(), [Some(5000)]);
    assert_eq!(there.says(&names::NO_ROUTE), None);
    let says = there.says(&names::ROUTING);
    let to_local = "Switch browser routing from Box to Local";
    assert_eq!(says.as_deref(), Some(to_local));

    there.person.driver.click(&names::ROUTING);
    there.person.settle();
    assert_eq!(there.opened(), [None]);
    let says = there.says(&names::ROUTING);
    let to_host = "Switch browser routing from Local to Box";
    assert_eq!(says.as_deref(), Some(to_host));
    there.person.driver.click(&names::ROUTING);
    there.person.settle();
    assert_eq!(there.opened(), [Some(5000)]);
}

#[test]
fn the_pane_says_why_there_is_no_way() {
    let mut there = There::new(Way::Away);
    let says = there.says(&names::NO_ROUTE);
    assert_eq!(says.as_deref(), Some("Box is offline"));
    there.way(1, Way::NeedsUpdate);
    let says = there.says(&names::NO_ROUTE);
    let update = "Update Box to browse through this host";
    assert_eq!(says.as_deref(), Some(update));
    assert!(there.asked_doors().is_empty());
    there.way(1, Way::Open);
    there.gate(GateState::Failed("made up".into()));
    let says = there.says(&names::NO_ROUTE);
    assert_eq!(says.as_deref(), Some("Could not connect browser proxy"));
    there.asked_doors();
    there.person.driver.click(&names::TRY_ROUTE_AGAIN);
    assert_eq!(there.asked_doors(), ["again srv_box"]);
    assert!(there.opened().is_empty());
    there.person.driver.click(&names::BROWSE_LOCALLY);
    there.person.settle();
    assert_eq!(there.says(&names::NO_ROUTE), None);
    assert_eq!(there.opened(), [None]);
}

#[test]
fn one_window_with_a_connection_is_enough() {
    let mut there = There::new(Way::Open);
    there.gate(GateState::Up);
    there.asked_doors();
    there.way(2, Way::Connecting);
    assert_eq!(there.says(&names::NO_ROUTE), None);
    let left = EntityId::from(1);
    there.change(move |tabs, cx| tabs.leave_window(left, cx));
    there.way(2, Way::NeedsUpdate);
    assert!(there.says(&names::NO_ROUTE).is_some());
    there.change(|tabs, cx| tabs.forget_host(&host(), cx));
    assert_eq!(there.asked_doors(), ["close srv_box"]);
    let says = there.says(&names::NO_ROUTE);
    assert_eq!(says.as_deref(), Some("srv_box is offline"));
}

#[test]
fn a_tab_that_a_page_opens_comes_the_same_way() {
    let mut there = There::new(Way::Open);
    there.gate(GateState::Up);
    there.person.driver.click(&names::ROUTING);
    let (from, new) = (there.person.id.clone(), BrowserId("new".into()));
    let id = new.clone();
    there.change(move |tabs, cx| tabs.open_from(&from, id, None, 6, cx));
    let tabs = there.person.tabs.clone();
    let mode = move |cx: &App| {
        let tabs = tabs.read(cx);
        tabs.get(&new).unwrap().routing_mode
    };
    let mode = there.person.driver.update(|_, cx| mode(cx));
    assert_eq!(mode, Some(corso_browser::Routing::Local));
}
