//! The page with the devices of a host, as part of the settings. The daemon is made up.

#[allow(dead_code, reason = "the other tests use the rest")]
#[path = "../../corso-devices-view/tests/sample/mod.rs"]
mod daemon;
#[allow(dead_code, reason = "the other tests use the rest")]
mod sample;

use std::rc::Rc;
use std::time::Duration;

use corso_devices::Access;
use corso_devices_view::{DeviceStore, names as own};
use corso_settings_view::{Host, HostPage, Known, Page, Problem, Reach, names};
use corso_ui::driver::Driver;
use corso_ui::theme::Preference;
use daemon::{ALLOWED, Daemon, devices};
use gpui::{Pixels, Size, px, size};
use sample::{App, host, known, shell};

const WIDE: Size<Pixels> = size(px(1200.), px(900.));
const PHONE: Size<Pixels> = size(px(390.), px(844.));

struct Person {
    driver: Driver,
    app: App,
    daemon: Rc<Daemon>,
}

impl Person {
    fn new(window: Size<Pixels>, access: Access) -> Self {
        let mut own = None;
        let driver = Driver::open(window, Preference::Auto, |window, cx| {
            let (shell, app) = shell(window, cx);
            own = Some(app);
            shell
        });
        let app = own.expect("it was opened");
        let daemon = Rc::<Daemon>::default();
        let mut person = Self {
            driver,
            app,
            daemon,
        };
        person.connect(access, Reach::Online);
        person.open(HostPage::Devices);
        person
    }

    fn connect(&mut self, access: Access, reach: Reach) {
        let store: Rc<dyn DeviceStore> = self.daemon.clone();
        let host = Host {
            access,
            reach,
            ..host(true)
        };
        let screen = self.app.screen.clone();
        self.driver.update(|_, cx| {
            screen.update(cx, |screen, cx| {
                screen.set_host(Some(host), cx);
                let is_online = reach == Reach::Online;
                screen.set_device_store(is_online.then_some(store), cx);
            });
        });
        self.driver.wait(Duration::from_millis(400));
    }

    fn open(&mut self, page: HostPage) {
        let screen = self.app.screen.clone();
        self.driver.update(|_, cx| {
            screen.update(cx, |screen, cx| screen.open(Page::Host(page), cx));
        });
        self.driver.wait(Duration::from_millis(400));
    }

    fn has(&mut self, name: &corso_ui::names::Name) -> bool {
        self.driver.find(name).is_some()
    }
}

#[test]
fn the_devices_are_followed_only_on_their_page() {
    let mut person = Person::new(WIDE, ALLOWED);
    assert_eq!(person.daemon.listeners(), 1);
    let daemon = person.daemon.clone();
    person
        .driver
        .update(|_, cx| daemon.tell(&Ok(devices()), cx));
    person.driver.wait(Duration::from_millis(400));
    assert!(person.has(&own::device("phone")));

    person.open(HostPage::Tools);
    assert_eq!(person.daemon.listeners(), 0);
    assert!(!person.has(&own::PAIR));
    person.open(HostPage::Devices);
    assert_eq!(person.daemon.listeners(), 1);
}

#[test]
fn another_device_is_paired_from_the_title() {
    for window in [WIDE, PHONE] {
        let mut person = Person::new(window, ALLOWED);
        person.driver.click(&own::PAIR);
        person.driver.wait(Duration::from_millis(600));
        assert!(person.has(&own::PAIR_SHEET), "{window:?}");
        assert!(person.has(&own::RELAY), "{window:?}");
    }
}

/// The page tells what this app may do, also once that changed.
#[test]
fn a_password_can_be_set_only_if_the_daemon_allows_it() {
    let mut person = Person::new(WIDE, Access::default());
    assert!(!person.has(&own::PASSWORD));
    person.connect(ALLOWED, Reach::Online);
    assert!(person.has(&own::PASSWORD));
}

#[test]
fn nobody_is_asked_while_the_host_is_away() {
    let mut person = Person::new(WIDE, ALLOWED);
    person.connect(ALLOWED, Reach::Offline);
    assert_eq!(person.daemon.listeners(), 0);
}

/// As on the page about the workspaces.
#[test]
fn why_the_host_can_not_be_reached_is_above_the_page() {
    let mut person = Person::new(WIDE, ALLOWED);
    assert!(!person.has(&names::HOST_PROBLEM));
    let all = known().into_iter().map(|known| Known {
        problem: Some(Problem::Failed("It is gone".into())),
        ..known
    });
    let (screen, all) = (person.app.screen.clone(), all.collect());
    person
        .driver
        .update(|_, cx| screen.update(cx, |screen, cx| screen.set_known(all, cx)));
    for page in [HostPage::Devices, HostPage::Workspaces] {
        person.open(page);
        assert!(person.has(&names::HOST_PROBLEM), "{page:?}");
    }
    person.open(HostPage::Tools);
    assert!(!person.has(&names::HOST_PROBLEM));
}
