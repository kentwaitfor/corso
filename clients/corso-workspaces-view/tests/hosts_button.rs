//! The list of hosts that the sidebar opens, used without a window. Places are the original's.

use std::cell::RefCell;
use std::rc::Rc;

use corso_ui::driver::Driver;
use corso_ui::icon::Icon;
use corso_ui::names::{MENU_BUTTON, Name, SIDEBAR_ADD_HOST, SIDEBAR_HOSTS, listed_host};
use corso_ui::picker::{PICKER, PICKER_SHEET};
use corso_ui::shell::{Menus, Shell};
use corso_ui::theme::Preference;
use corso_ui::window_buttons::WindowButtons;
use corso_workspaces_view::names::MANAGE_HOSTS;
use corso_workspaces_view::new_workspace::{Daemon, Link, Way};
use corso_workspaces_view::{HostsButton, HostsEvent};
use gpui::prelude::*;
use gpui::{Entity, Pixels, Size, px, size};

const DESKTOP: Size<Pixels> = size(px(1200.), px(800.));
const PHONE: Size<Pixels> = size(px(390.), px(844.));

struct App {
    driver: Driver,
    button: Entity<HostsButton>,
    heard: Rc<RefCell<Vec<HostsEvent>>>,
}

fn host(id: &str, link: Link) -> Daemon {
    Daemon {
        id: id.into(),
        label: format!("{id}-box").into(),
        icon: Icon::Server,
        link,
        way: Some(Way {
            icon: Icon::Network,
            label: "Direct".into(),
            address: Some("10.0.0.2:6767".into()),
        }),
        note: (link == Link::Online).then(|| "12ms".into()),
    }
}

fn open(window: Size<Pixels>, hosts: Vec<Daemon>) -> App {
    let heard = Rc::new(RefCell::new(vec![]));
    let mut button = None;
    let (events, slot) = (heard.clone(), &mut button);
    let driver = Driver::open(window, Preference::Auto, |window, cx| {
        let mut shell = Shell::new(window, cx);
        shell.set_window_buttons(WindowButtons::Outside, cx);
        shell.start(cx);
        let buttons = [
            cx.new(HostsButton::in_footer),
            cx.new(HostsButton::on_phone),
        ];
        for button in &buttons {
            let events = events.clone();
            cx.subscribe(button, move |_, _, event: &HostsEvent, _| {
                events.borrow_mut().push(event.clone());
            })
            .detach();
            button.update(cx, |button, cx| button.show(hosts.clone(), cx));
        }
        let [footer, phone] = buttons;
        *slot = Some(footer.clone());
        let menus = Menus {
            hosts: Some(footer.into()),
            phone_hosts: Some(phone.into()),
            ..Menus::default()
        };
        shell.show_menus(menus, cx);
        shell
    });
    App {
        driver,
        button: button.expect("it was made"),
        heard,
    }
}

impl App {
    fn is_there(&mut self, name: &Name) -> bool {
        self.driver.find(name).is_some()
    }

    #[track_caller]
    fn is_at(&mut self, name: &Name, place: [f32; 4]) {
        let found = self.driver.find(name).expect("it is there");
        let (origin, size) = (found.origin, found.size);
        let found = [origin.x, origin.y, size.width, size.height].map(f32::from);
        assert_eq!(found, place, "{}", name.as_str());
    }

    /// Opens the list, and returns what was heard by then.
    fn open_list(&mut self) {
        self.driver.click(&SIDEBAR_HOSTS);
        assert_eq!(self.heard.take(), [HostsEvent::Opened]);
    }
}

#[test]
fn it_lists_the_hosts_over_its_button() {
    let mut app = open(
        DESKTOP,
        vec![host("one", Link::Online), host("two", Link::Offline)],
    );
    app.is_at(&SIDEBAR_HOSTS, [36., 766., 28., 28.]);
    app.open_list();
    app.is_at(&PICKER, [36., 604., 328., 157.]);
    app.is_at(&listed_host("one"), [37., 609., 326., 52.]);
    app.is_at(&listed_host("two"), [37., 661., 326., 52.]);
    // Its icon ends where the times above end.
    app.is_at(&MANAGE_HOSTS, [330., 726., 26., 26.]);
    app.is_at(&SIDEBAR_ADD_HOST, [37., 722., 294., 34.]);

    app.driver.click(&listed_host("two"));
    assert_eq!(app.heard.take(), [HostsEvent::Open("two".into())]);
    assert!(!app.is_there(&PICKER));
}

#[test]
fn a_host_is_added_by_keyboard_and_by_click() {
    let mut app = open(DESKTOP, vec![host("one", Link::Online)]);
    app.open_list();
    app.driver.press("down");
    app.driver.press("enter");
    assert_eq!(app.heard.take(), [HostsEvent::Add]);
    assert!(!app.is_there(&PICKER));

    app.open_list();
    app.driver.click(&SIDEBAR_ADD_HOST);
    assert_eq!(app.heard.take(), [HostsEvent::Add]);
}

#[test]
fn tab_goes_to_the_button_for_the_settings_and_back() {
    let mut app = open(DESKTOP, vec![host("one", Link::Online)]);
    app.open_list();
    // Back on the list, Return is for the first host.
    app.driver.press("tab");
    app.driver.press("tab");
    app.driver.press("enter");
    assert_eq!(app.heard.take(), [HostsEvent::Open("one".into())]);

    app.open_list();
    app.driver.press("shift-tab");
    app.driver.press("enter");
    assert_eq!(app.heard.take(), [HostsEvent::Manage]);
    assert!(!app.is_there(&PICKER));

    app.open_list();
    app.driver.click(&MANAGE_HOSTS);
    assert_eq!(app.heard.take(), [HostsEvent::Manage]);
    assert!(!app.is_there(&PICKER));
}

#[test]
fn a_long_list_has_a_search() {
    let hosts = |count| (0..count).map(|number| host(&format!("h{number}"), Link::Online));
    let mut app = open(DESKTOP, hosts(10).collect());
    app.open_list();
    let search = Name::of("sidebar-hosts", "search");
    assert!(!app.is_there(&search));
    app.driver.press("escape");

    let button = app.button.clone();
    app.driver
        .update(|_, cx| button.update(cx, |button, cx| button.show(hosts(11).collect(), cx)));
    app.open_list();
    assert!(app.is_there(&search));
    app.driver.type_text("h10");
    assert!(!app.is_there(&listed_host("h1")));
    assert!(!app.is_there(&MANAGE_HOSTS), "it is beside \"Add host\"");
    app.driver.press("enter");
    assert_eq!(app.heard.take(), [HostsEvent::Open("h10".into())]);
}

#[test]
fn without_a_host_there_is_only_the_way_to_add_one() {
    let mut app = open(DESKTOP, vec![]);
    app.open_list();
    app.is_at(&PICKER, [36., 717., 328., 44.]);
}

#[test]
fn a_phone_has_the_list_in_a_sheet() {
    let mut app = open(PHONE, vec![host("one", Link::Online)]);
    app.driver.click(&MENU_BUTTON);
    app.driver.wait(std::time::Duration::from_secs(1));
    app.is_at(&SIDEBAR_HOSTS, [290., 12., 40., 40.]);
    app.open_list();
    app.driver.wait(std::time::Duration::from_secs(1));
    assert!(app.is_there(&PICKER_SHEET));
    app.driver.click(&MANAGE_HOSTS);
    assert_eq!(app.heard.take(), [HostsEvent::Manage]);
}
