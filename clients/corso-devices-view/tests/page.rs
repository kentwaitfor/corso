//! The page of a daemon's devices and its sheets, used without a window. The daemon is made up.

mod sample;

use std::rc::Rc;
use std::time::Duration;

use corso_devices::{Access, Failed, Field, PasswordState, Step};
use corso_devices_view::{Devices, Reach, names};
use corso_ui::driver::Driver;
use corso_ui::layout::Sizing;
use corso_ui::names::{Name, SHEET_BACK, SHEET_CLOSE};
use corso_ui::question;
use corso_ui::theme::Preference;
use gpui::{Entity, Pixels, Size, px, size};

use sample::{ALLOWED, Daemon, LINK, Page, devices};

const DESKTOP: Size<Pixels> = size(px(1200.), px(900.));
const REMOTE: Access = Access {
    is_local: false,
    ..ALLOWED
};

struct Try {
    driver: Driver,
    daemon: Rc<Daemon>,
    page: Entity<Devices>,
}

impl Try {
    fn open(access: Access) -> Self {
        Self::with(access, false)
    }

    fn with(access: Access, is_setup: bool) -> Self {
        let daemon = Rc::<Daemon>::default();
        let mut page = None;
        let driver = Driver::open(DESKTOP, Preference::Auto, |window, cx| {
            let (shell, own) =
                Page::in_shell(&daemon, (access, is_setup), Sizing::Pointer, window, cx);
            page = Some(own);
            shell
        });
        let mut own = Self {
            driver,
            daemon,
            page: page.expect("it was made"),
        };
        own.settle();
        own
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            self.driver.wait(Duration::from_millis(16));
        }
    }

    fn click(&mut self, name: &Name) {
        self.driver.click(name);
        self.settle();
    }

    fn shows(&mut self, text: &str) -> bool {
        self.has(&names::text(text))
    }

    fn has(&mut self, name: &Name) -> bool {
        self.driver.find(name).is_some()
    }

    fn label(&mut self, name: &Name) -> String {
        let heard = self.driver.heard(name).expect("it is there");
        heard.label.expect("a label")
    }

    fn set_access(&mut self, access: Access, reach: Reach) {
        let page = self.page.clone();
        self.driver.update(|_, cx| {
            page.update(cx, |page, cx| page.set_access(access, reach, cx));
        });
        self.settle();
    }

    fn tell(&mut self, told: Result<Vec<corso_devices::Connected>, String>) {
        let daemon = self.daemon.clone();
        self.driver.update(|_, cx| daemon.tell(&told, cx));
        self.settle();
    }

    fn open_relay(&mut self) {
        self.click(&names::PAIR);
        assert!(self.shows("Ways to connect"));
        self.click(&names::RELAY);
        assert!(self.has(&names::RELAY_STEP));
    }

    fn write(&mut self, field: Field, text: &str) {
        self.click(&Name::of(
            names::password_field(field).as_str(),
            "container",
        ));
        self.driver.type_text(text);
        self.settle();
    }
}

#[test]
fn the_card_says_why_there_are_no_devices() {
    let mut own = Try::open(ALLOWED);
    assert!(own.shows("Loading devices..."));
    own.tell(Ok(vec![]));
    assert!(own.shows("No connected devices"));
    own.tell(Err("It broke".into()));
    assert!(own.shows("Could not load devices") && own.shows("It broke"));

    let may_not = Access {
        may_see_devices: false,
        ..ALLOWED
    };
    own.set_access(may_not, Reach::Online);
    assert!(own.shows("Access management required"));
    assert_eq!(own.daemon.listeners(), 0);
    let older = Access {
        lists_devices: false,
        ..ALLOWED
    };
    own.set_access(older, Reach::Online);
    assert!(own.shows("Update this host to view connected devices"));
    assert!(own.has(&names::UPDATE_DOCS));
    own.set_access(ALLOWED, Reach::Offline);
    assert!(own.shows("Unable to load devices") && own.shows("Host is not connected"));
    assert!(!own.has(&names::PASSWORD), "nobody can set it now");
    own.set_access(ALLOWED, Reach::Online);
    assert!(own.shows("Loading devices..."));
    assert_eq!(own.daemon.listeners(), 1);
}

#[test]
fn a_device_tells_more_once_it_is_pressed() {
    let mut own = Try::open(ALLOWED);
    own.tell(Ok(devices()));
    for id in ["this", "phone", "browser"] {
        assert!(own.has(&names::device(id)), "{id}");
    }
    let away = own.label(&names::device_toggle("browser"));
    assert!(away.contains("Reconnecting"));
    assert!(!own.shows("192.0.2.7"));
    own.click(&names::device_toggle("phone"));
    for text in [
        "192.0.2.7",
        "Password",
        "Relay",
        "Read-only",
        "daemon.read",
        "IP address",
    ] {
        assert!(own.shows(text), "{text}");
    }
    // It stays open while the list changes.
    own.tell(Ok(devices()[1..].to_vec()));
    assert!(own.shows("192.0.2.7") && !own.has(&names::device("this")));
    own.click(&names::device_toggle("phone"));
    assert!(!own.shows("192.0.2.7"));
}

#[test]
fn nobody_hears_of_the_devices_when_the_page_is_not_to_see() {
    let own = &mut Try::open(ALLOWED);
    assert_eq!(own.daemon.listeners(), 1);
    let page = own.page.clone();
    own.driver
        .update(|_, cx| page.update(cx, |page, cx| page.set_shown(false, cx)));
    own.settle();
    assert_eq!(own.daemon.listeners(), 0);
}

#[test]
fn the_relay_is_used_only_after_somebody_agreed() {
    let mut own = Try::open(ALLOWED);
    own.open_relay();
    assert!(own.shows("Enable relay?"));
    assert!(!own.daemon.is_relay_enabled.get());
    own.daemon.refusals.borrow_mut().push("No relay today");
    own.click(&names::ENABLE_RELAY);
    assert!(own.has(&names::PROBLEM));
    assert_eq!(own.label(&names::PROBLEM), "No relay today");
    assert_eq!(own.label(&names::ENABLE_RELAY), "Retry");

    own.click(&names::ENABLE_RELAY);
    assert!(own.daemon.is_relay_enabled.get());
    assert!(own.has(&names::CODE) && own.has(&names::UNPROTECTED));
    let heard = own.driver.heard(&names::LINK).expect("the link");
    assert_eq!(heard.value.as_deref(), Some(LINK));
    own.click(&names::COPY);
    assert_eq!(own.label(&names::COPY), "Copied");
    let copied = own
        .driver
        .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(LINK));
    own.driver.wait(Duration::from_secs(2));
    own.settle();
    assert_eq!(own.label(&names::COPY), "Copy");

    own.click(&SHEET_BACK);
    assert!(!own.has(&names::RELAY_STEP) && own.has(&names::PAIR_SHEET));
    own.click(&SHEET_CLOSE);
    assert!(!own.has(&names::PAIR_SHEET));
}

#[test]
fn saying_no_closes_the_sheet_and_changes_nothing() {
    let mut own = Try::open(ALLOWED);
    own.open_relay();
    own.click(&names::NOT_NOW);
    assert!(!own.has(&names::PAIR_SHEET));
    assert!(!own.daemon.is_relay_enabled.get());
}

#[test]
fn an_older_daemon_can_t_enable_the_relay_from_here() {
    let mut own = Try::open(Access {
        can_enable_relay: false,
        ..ALLOWED
    });
    own.open_relay();
    assert!(own.has(&names::NEEDS_UPDATE) && !own.has(&names::ENABLE_RELAY));
}

#[test]
fn an_offer_is_asked_for_twice_and_then_on_a_press() {
    let mut own = Try::open(ALLOWED);
    own.daemon.is_relay_enabled.set(true);
    own.daemon
        .refusals
        .borrow_mut()
        .extend(["third", "second", "first"]);
    own.open_relay();
    assert!(own.shows("Loading pairing offer..."));
    own.driver.wait(Duration::from_secs(1));
    own.settle();
    assert_eq!(own.label(&names::PROBLEM), "second");
    assert_eq!(own.daemon.offers.get(), 2);
    own.click(&names::RETRY);
    own.driver.wait(Duration::from_secs(1));
    own.settle();
    assert!(own.has(&names::CODE));
    // It is good for a while.
    let before = own.daemon.offers.get();
    own.click(&SHEET_CLOSE);
    own.open_relay();
    assert_eq!(own.daemon.offers.get(), before);
    // Until the settings of the daemon change.
    let page = own.page.clone();
    own.driver
        .update(|_, cx| page.update(cx, |page, cx| page.expect_other_offer(cx)));
    own.settle();
    assert_eq!(own.daemon.offers.get(), before + 1);
}

#[test]
fn a_password_can_be_set_beside_the_code() {
    let mut own = Try::open(ALLOWED);
    own.daemon.is_relay_enabled.set(true);
    own.open_relay();
    own.click(&names::SET_PASSWORD);
    assert!(own.has(&names::PASSWORD_STEP));
    assert!(own.driver.has_focus(&names::password_field(Field::New)));
    own.click(&names::PASSWORD_CANCEL);
    assert!(own.has(&names::RELAY_STEP));
    own.click(&names::SET_PASSWORD);
    own.write(Field::New, "correct horse");
    own.write(Field::Again, "correct horse");
    own.click(&names::PASSWORD_SUBMIT);
    assert!(own.has(&names::RELAY_STEP), "back to the code");
    let asked = own.daemon.asked.borrow().clone();
    let [asked] = asked.as_slice() else {
        panic!("it was asked once");
    };
    let password = asked.password.as_ref().expect("a password");
    assert_eq!(password.reveal(), "correct horse");
    assert!(asked.current.is_none());

    own.set_access(
        Access {
            password: PasswordState::Set,
            ..ALLOWED
        },
        Reach::Online,
    );
    assert!(own.has(&names::PROTECTED) && !own.has(&names::UNPROTECTED));
}

#[test]
fn a_password_from_the_environment_can_t_be_changed() {
    let mut own = Try::open(Access {
        password: PasswordState::ByEnvironment,
        ..ALLOWED
    });
    own.click(&names::PASSWORD);
    assert!(!own.has(&names::PASSWORD_SHEET));
    assert_eq!(own.label(&names::PASSWORD), "Password, Set by environment");
}

#[test]
fn from_afar_the_daemon_wants_the_password_that_it_has() {
    let is_set = Access {
        password: PasswordState::Set,
        ..REMOTE
    };
    let mut own = Try::open(is_set);
    own.click(&names::PASSWORD);
    assert!(own.has(&names::password_form(Step::Change)));
    assert!(own.driver.has_focus(&names::password_field(Field::Current)));
    own.click(&names::PASSWORD_SUBMIT);
    for field in [Field::Current, Field::New] {
        assert!(own.has(&names::password_field_problem(field)), "{field:?}");
    }
    assert!(own.daemon.asked.borrow().is_empty());

    own.click(&names::PASSWORD_REMOVE);
    assert!(own.has(&names::password_form(Step::Remove)) && own.has(&names::REMOVE_WARNING));
    *own.daemon.no_password.borrow_mut() = Some(Failed {
        code: Some("incorrect_password".into()),
        message: "no".into(),
    });
    own.write(Field::Current, "wrong");
    own.driver.press("enter");
    own.settle();
    assert!(own.shows("Remove password") || own.has(&names::PASSWORD_SHEET));
    assert!(own.has(&names::password_field_problem(Field::Current)));
    own.click(&names::PASSWORD_CANCEL);
    assert!(own.has(&names::password_form(Step::Change)));
    own.click(&names::PASSWORD_REMOVE);
    own.driver.press("enter");
    own.settle();
    assert!(!own.has(&names::PASSWORD_SHEET), "it was removed");
    let asked = own.daemon.asked.borrow();
    assert_eq!(asked.len(), 2);
    assert!(asked[1].password.is_none() && asked[1].current.is_some());
}

#[test]
fn on_the_same_machine_one_question_is_enough_to_remove_it() {
    let mut own = Try::open(Access {
        password: PasswordState::Set,
        ..ALLOWED
    });
    own.click(&names::PASSWORD);
    assert!(!own.has(&names::password_field(Field::Current)));
    own.click(&names::PASSWORD_REMOVE);
    own.click(&question::NO);
    assert!(own.has(&names::password_form(Step::Change)));
    own.click(&names::PASSWORD_REMOVE);
    own.click(&question::YES);
    assert!(!own.has(&names::PASSWORD_SHEET));
    let asked = own.daemon.asked.borrow();
    assert!(asked.len() == 1 && asked[0].password.is_none() && asked[0].current.is_none());
}

#[test]
fn the_sheet_stays_until_the_daemon_answers() {
    let mut own = Try::open(ALLOWED);
    own.click(&names::PASSWORD);
    own.write(Field::New, "correct horse");
    own.write(Field::Again, "correct horse");
    own.daemon.is_slow.set(true);
    own.driver.press("enter");
    own.settle();
    assert_eq!(own.label(&names::PASSWORD_SUBMIT), "Setting...");
    own.click(&SHEET_CLOSE);
    assert!(own.has(&names::PASSWORD_SHEET));
}

#[test]
fn a_password_that_is_not_taken_can_be_changed_and_sent_again() {
    let mut own = Try::open(ALLOWED);
    own.click(&names::PASSWORD);
    own.write(Field::New, "correct horse");
    own.write(Field::Again, "correct house");
    own.click(&names::PASSWORD_SUBMIT);
    assert!(own.has(&names::password_field_problem(Field::Again)));
    own.write(Field::Again, "");
    own.driver.press(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    own.driver.type_text("correct horse");
    *own.daemon.no_password.borrow_mut() = Some(Failed {
        code: None,
        message: "The disk is full".into(),
    });
    own.click(&names::PASSWORD_SUBMIT);
    assert_eq!(own.label(&names::PASSWORD_PROBLEM), "The disk is full");
    own.click(&names::password_eye(Field::New));
    let heard = own.driver.heard(&names::password_field(Field::New));
    assert_eq!(
        heard.expect("a field").value.as_deref(),
        Some("correct horse")
    );
    own.click(&names::PASSWORD_SUBMIT);
    assert!(!own.has(&names::PASSWORD_SHEET));
    assert_eq!(own.daemon.asked.borrow().len(), 2);
}

#[test]
fn the_first_setup_opens_the_relay_in_a_sheet_of_its_own() {
    let mut own = Try::with(ALLOWED, true);
    assert!(own.shows("Ways to connect"));
    own.click(&names::RELAY);
    assert!(own.has(&names::RELAY_STEP) && !own.has(&SHEET_BACK));
    own.click(&names::ENABLE_RELAY);
    assert!(own.has(&names::CODE));
    own.click(&names::SET_PASSWORD);
    own.click(&SHEET_BACK);
    assert!(own.has(&names::CODE));
    own.click(&SHEET_CLOSE);
    assert!(!own.has(&names::RELAY_STEP));
}
