//! The first setup, used without a window. Places are the original's, measured in its web app. The
//! list of steps is shorter here, so those after the first are higher.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use corso_devices_view::Devices;
use corso_settings::{Device, ThemeChoice};
use corso_settings_view::{Choices, SkillsForSetup};
use corso_setup::{Host, Step, Suggestion};
use corso_setup_view::{FirstSetup, SetupEvent, Wanted, names};
use corso_ui::driver::Driver;
use corso_ui::layout::Sizing;
use corso_ui::names::{Name, Named, SHEET_CLOSE};
use corso_ui::sheet::{Done, Filling};
use corso_ui::shell::Shell;
use corso_ui::storage::Memory;
use corso_ui::theme::Preference;
use corso_ui::window_buttons::WindowButtons;
use gpui::prelude::*;
use gpui::{
    Bounds, Entity, EventEmitter, Pixels, SharedString, Size, Window, div, point, px, size,
};

const PHONE: Size<Pixels> = size(px(390.), px(844.));
const DESKTOP: Size<Pixels> = size(px(1200.), px(800.));

const OTHER: Name = Name::new("other");

/// In place of the sheet that adds a project.
struct Other;

impl EventEmitter<Done> for Other {}

impl Filling for Other {
    fn title(&self) -> SharedString {
        "Other".into()
    }

    fn body(&mut self, _: Sizing, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

const PROVIDERS: Name = Name::new("providers");

/// In place of the list of providers.
struct Providers;

impl Render for Providers {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().named(PROVIDERS).h_4()
    }
}

struct Try {
    driver: Driver,
    shell: Entity<Shell>,
    setup: Entity<FirstSetup>,
    choices: Entity<Choices>,
    heard: Rc<RefCell<Vec<SetupEvent>>>,
}

impl Try {
    /// With a daemon that has no projects.
    fn open(window: Size<Pixels>) -> Self {
        let mut made = None;
        let mut driver = Driver::open(window, Preference::Auto, |window, cx| {
            let choices = cx.new(|_| Choices::load(Device::Desk, Rc::new(Memory::default())));
            let list = cx.new(|_| Providers).into();
            let shell = cx.entity();
            let skills = SkillsForSetup::new(&shell, cx);
            let devices = cx.new(|cx| Devices::new(&shell, cx));
            let parts = (skills, devices);
            let setup =
                cx.new(|cx| FirstSetup::new(false, choices.clone(), list, parts, window, cx));
            made = Some((cx.entity(), setup, choices));
            let mut shell = Shell::new(window, cx);
            shell.set_window_buttons(WindowButtons::Outside, cx);
            shell.start(cx);
            shell
        });
        let (shell, setup, choices) = made.expect("it was made");
        let heard = Rc::new(RefCell::new(vec![]));
        let (events, own) = (heard.clone(), shell.clone());
        driver.update(|window, cx| {
            window
                .subscribe(&setup, cx, move |setup, event: &SetupEvent, window, cx| {
                    events.borrow_mut().push(event.clone());
                    if *event == SetupEvent::Opened {
                        own.update(cx, |shell, cx| {
                            shell.open_sheet(names::SETUP, setup, window, cx);
                        });
                    }
                })
                .detach();
        });
        let mut this = Self {
            driver,
            shell,
            setup,
            choices,
            heard,
        };
        this.update(|setup, cx| {
            let host = Host {
                is_connected: true,
                has_projects: Some(false),
            };
            setup.look_at(host, cx);
        });
        this.settle();
        assert_eq!(this.take_heard(), [SetupEvent::Opened]);
        this
    }

    fn says(&mut self) -> String {
        let button = self.driver.heard(&names::CONTINUE).expect("a button");
        button.label.unwrap_or_default()
    }

    /// Only the step about a phone is left.
    #[track_caller]
    fn assert_went_on(&mut self) {
        assert!(self.has(&corso_devices_view::names::RELAY));
        assert!(self.take_heard().is_empty());
    }

    fn settle(&mut self) {
        for _ in 0..60 {
            self.driver.wait(Duration::from_millis(16));
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut FirstSetup, &mut gpui::Context<FirstSetup>)) {
        let setup = self.setup.clone();
        self.driver
            .update(|_, cx| setup.update(cx, |setup, cx| change(setup, cx)));
        self.driver.wait(Duration::ZERO);
    }

    fn click(&mut self, name: &Name) {
        self.driver.click(name);
        self.driver.wait(Duration::ZERO);
    }

    fn take_heard(&self) -> Vec<SetupEvent> {
        self.heard.take()
    }

    fn has(&mut self, name: &Name) -> bool {
        self.driver.find(name).is_some()
    }

    #[track_caller]
    fn assert_places(&mut self, places: &[(Name, [f32; 4])]) {
        for (name, [x, y, width, height]) in places {
            let found = self.driver.find(name).expect("an element");
            let place = Bounds::new(point(px(*x), px(*y)), size(px(*width), px(*height)));
            let near = |one: Pixels, two: Pixels| (one - two).abs() <= px(0.6);
            let fits = near(found.left(), place.left())
                && near(found.top(), place.top())
                && near(found.size.width, place.size.width)
                && near(found.size.height, place.size.height);
            assert!(fits, "{}: {found:?} instead of {place:?}", name.as_str());
        }
    }

    /// The height of the title depends on the font.
    #[track_caller]
    fn assert_words(&mut self, from: gpui::Point<Pixels>, width: Pixels) {
        let title = self.driver.find(&names::TITLE).unwrap();
        let words = self.driver.find(&names::DESCRIPTION).unwrap();
        assert!((title.top() - from.y).abs() < px(0.6), "{title:?}");
        assert_eq!(words.top() - title.bottom(), px(8.));
        assert_eq!((words.left(), words.size), (from.x, size(width, px(21.))));
    }
}

#[test]
fn everything_is_where_the_original_has_it_in_a_wide_window() {
    let mut setup = Try::open(DESKTOP);
    setup.assert_places(&[
        (
            Name::new("onboarding-modal-card"),
            [160., 80.4, 880., 639.2],
        ),
        (names::step(Step::Appearance), [173., 145.4, 175., 36.]),
        (names::step(Step::Providers), [173., 185.4, 175., 36.]),
        (names::step(Step::Projects), [173., 225.4, 175., 36.]),
        (SHEET_CLOSE, [997., 97.4, 26., 26.]),
    ]);
    setup.assert_words(point(px(385.), px(105.4)), px(630.));
    for name in [names::SKIP, names::CONTINUE] {
        let button = setup.driver.find(&name).unwrap();
        assert_eq!(button.size.height, px(32.));
        assert!((button.top() - px(674.6)).abs() < px(0.6), "{button:?}");
    }
    let go_on = setup.driver.find(&names::CONTINUE).unwrap();
    assert!((go_on.right() - px(1015.)).abs() < px(0.6));
    setup.click(&names::step(Step::Projects));
    let add = setup.driver.find(&names::ADD_PROJECT).unwrap();
    assert_eq!((add.left(), add.size.height), (px(385.), px(32.)));
    let words = setup.driver.find(&names::DESCRIPTION).unwrap();
    assert_eq!(add.top() - words.bottom(), px(24.));
}

#[test]
fn everything_is_where_the_original_has_it_on_a_phone() {
    let mut setup = Try::open(PHONE);
    assert!(!setup.has(&names::step(Step::Appearance)));
    setup.assert_places(&[(SHEET_CLOSE, [334., 102.8, 44., 44.])]);
    setup.assert_words(point(px(24.), px(183.)), px(342.));
    for name in [names::SKIP, names::CONTINUE] {
        let button = setup.driver.find(&name).unwrap();
        assert_eq!(button.size.height, px(44.));
        assert!((button.top() - px(788.)).abs() < px(0.6), "{button:?}");
    }
}

#[test]
fn the_user_goes_through_the_steps_and_back() {
    let mut setup = Try::open(DESKTOP);
    assert!(setup.driver.has_ring(&names::step(Step::Appearance)));
    assert!(!setup.has(&names::BACK));
    setup.click(&names::CONTINUE);
    let words = setup.driver.find(&names::DESCRIPTION).unwrap();
    let list = setup.driver.find(&PROVIDERS).unwrap();
    assert_eq!(list.top() - words.bottom(), px(24.));
    setup.click(&names::CONTINUE);
    setup.click(&names::ADD_PROJECT);
    assert_eq!(setup.take_heard(), [SetupEvent::AddProject]);
    setup.click(&names::BACK);
    assert!(!setup.has(&names::ADD_PROJECT));
    assert!(setup.has(&PROVIDERS));
    setup.click(&names::step(Step::Orchestration));
    assert!(setup.has(&names::TOOLS));
    setup.click(&names::step(Step::Phone));
    assert!(!setup.has(&names::SKIP));
    assert!(setup.take_heard().is_empty());
}

#[test]
fn it_waits_behind_the_sheet_that_adds_a_project() {
    for window in [DESKTOP, PHONE] {
        let mut setup = Try::open(window);
        setup.click(&names::CONTINUE);
        setup.click(&names::CONTINUE);
        setup.click(&names::ADD_PROJECT);
        let shell = setup.shell.clone();
        setup.driver.update(|window, cx| {
            let other = cx.new(|_| Other);
            shell.update(cx, |shell, cx| shell.open_sheet(OTHER, other, window, cx));
        });
        setup.settle();
        assert!(setup.has(&OTHER));
        assert!(setup.has(&names::ADD_PROJECT), "it can be seen behind it");
        setup.update(|setup, cx| setup.set_projects(vec!["/work/app".into()], cx));
        setup.driver.press("escape");
        for _ in 0..5 {
            setup.settle();
        }
        assert!(!setup.has(&OTHER));
        // It is on the same step, and can be used again.
        assert_eq!(setup.take_heard(), [SetupEvent::AddProject]);
        setup.click(&names::BACK);
        assert!(!setup.has(&names::ADD_PROJECT));
        setup.driver.press("escape");
        assert_eq!(setup.take_heard(), [SetupEvent::Completed]);
    }
}

#[test]
fn a_theme_is_chosen_at_once() {
    let mut setup = Try::open(DESKTOP);
    setup.click(&corso_settings_view::names::theme("dark"));
    let choices = setup.choices.clone();
    let theme = setup
        .driver
        .update(|_, cx| choices.read(cx).settings().theme);
    assert_eq!(theme, ThemeChoice::Dark);
}

const NO_TOOLS: Wanted = Wanted {
    tools: false,
    command: None,
};

#[test]
fn the_command_is_offered_where_the_app_has_one() {
    let mut setup = Try::open(DESKTOP);
    setup.click(&names::step(Step::Orchestration));
    assert!(!setup.has(&names::COMMAND_LINE));
    setup.update(|setup, cx| {
        setup.offer_command();
        cx.notify();
    });
    setup.settle();
    setup.click(&names::COMMAND_LINE);
    setup.click(&names::CONTINUE);
    let wanted = Wanted {
        tools: true,
        command: Some(false),
    };
    assert!(matches!(
        setup.take_heard()[..],
        [SetupEvent::Apply { wanted: heard, .. }] if heard == wanted
    ));
}

#[test]
fn the_end_waits_until_the_tools_are_as_the_user_wants() {
    let mut setup = Try::open(DESKTOP);
    setup.click(&names::step(Step::Orchestration));
    setup.click(&names::TOOLS);
    setup.click(&names::CONTINUE);
    let [
        SetupEvent::Apply {
            wanted: NO_TOOLS,
            visit,
        },
    ] = setup.take_heard()[..]
    else {
        panic!("it did not ask for the tools");
    };
    // Nothing can be changed or asked for twice meanwhile.
    setup.click(&names::TOOLS);
    setup.click(&names::CONTINUE);
    assert!(setup.take_heard().is_empty());
    setup.update(|setup, cx| setup.applied(visit, false, cx));
    assert!(setup.has(&names::CONTINUE));
    setup.click(&names::CONTINUE);
    assert_eq!(
        setup.take_heard(),
        [SetupEvent::Apply {
            wanted: NO_TOOLS,
            visit
        }]
    );
    setup.update(|setup, cx| setup.applied(visit, true, cx));
    setup.assert_went_on();
    assert_eq!(setup.says(), "Finish");
    setup.click(&names::CONTINUE);
    assert_eq!(setup.take_heard(), [SetupEvent::Completed]);
    setup.settle();
    assert!(!setup.has(&names::SETUP));
}

#[test]
fn skipping_and_closing_complete_it() {
    for name in [names::SKIP, SHEET_CLOSE] {
        let mut setup = Try::open(DESKTOP);
        setup.click(&name);
        setup.settle();
        assert_eq!(setup.take_heard(), [SetupEvent::Completed]);
        assert!(!setup.has(&names::SETUP), "{}", name.as_str());
    }
}

#[test]
fn it_vanishes_at_once() {
    for window in [DESKTOP, PHONE] {
        let mut setup = Try::open(window);
        setup.click(&names::SKIP);
        assert!(!setup.has(&names::SETUP));
    }
}

#[test]
fn it_can_be_seen_again_from_its_beginning() {
    let mut setup = Try::open(DESKTOP);
    setup.click(&names::step(Step::Projects));
    setup.click(&names::SKIP);
    setup.settle();
    setup.take_heard();
    setup.update(|setup, cx| setup.reopen(cx));
    setup.settle();
    assert_eq!(setup.take_heard(), [SetupEvent::Opened]);
    assert!(!setup.has(&names::ADD_PROJECT));
    assert!(setup.driver.has_focus(&names::step(Step::Appearance)));
    // Somebody asked for it with the mouse.
    assert!(!setup.driver.has_ring(&names::step(Step::Appearance)));
}

fn worked_in(root: &str, sessions: i64) -> Suggestion {
    Suggestion {
        root: root.into(),
        name: root.trim_start_matches('/').into(),
        sessions,
        last_used: "2026-06-30T00:00:00.000Z".into(),
    }
}

#[test]
fn folders_that_the_user_worked_in_are_added_before_it_goes_on() {
    let mut setup = Try::open(DESKTOP);
    setup.click(&names::step(Step::Projects));
    assert!(!setup.has(&names::SUGGESTIONS));
    setup.update(|setup, cx| setup.suggest("2026-07-01T00:00:00Z".parse().unwrap(), cx));
    let waiting = |at| Name::of(names::READING.as_str(), at);
    assert!(setup.has(&waiting(2)));
    setup.update(|setup, cx| {
        let new = setup.set_suggesting(vec!["claude".into(), "codex".into()], cx);
        assert_eq!(new, ["claude", "codex"]);
        let found = vec![worked_in("/shop", 5), worked_in("/notes", 1)];
        setup.suggested("claude", found, cx);
    });
    let (shop, notes) = (names::suggestion("/shop"), names::suggestion("/notes"));
    assert!(setup.has(&shop) && setup.has(&waiting(0)) && !setup.has(&waiting(1)));
    setup.update(|setup, cx| setup.suggested("codex", vec![], cx));
    assert!(!setup.has(&waiting(0)));

    // The one that was used often is on already.
    setup.click(&notes);
    setup.click(&names::CONTINUE);
    let heard = setup.take_heard();
    let [SetupEvent::AddFolders { roots, visit }] = &heard[..] else {
        panic!("it did not ask for the folders: {heard:?}");
    };
    assert_eq!(roots, &["/shop", "/notes"]);
    // Nothing changes meanwhile.
    setup.click(&notes);
    setup.click(&names::CONTINUE);
    assert!(setup.take_heard().is_empty());
    let failed = [("/notes".to_owned(), None)];
    setup.update(|setup, cx| {
        setup.set_projects(vec!["/shop".into()], cx);
        setup.folders_added(*visit, failed.into(), cx);
    });
    assert!(!setup.has(&shop), "it is a project now");
    assert!(setup.has(&notes), "the step stays with the one that failed");

    // Without it nothing is to be added.
    setup.click(&notes);
    setup.click(&names::CONTINUE);
    assert!(setup.has(&names::TOOLS));
    assert!(setup.take_heard().is_empty());
}

#[test]
fn it_goes_on_once_all_folders_are_projects() {
    let mut setup = Try::open(PHONE);
    setup.click(&names::CONTINUE);
    setup.click(&names::CONTINUE);
    setup.update(|setup, cx| {
        setup.suggest("2026-07-01T00:00:00Z".parse().unwrap(), cx);
        setup.set_suggesting(vec![], cx);
    });
    assert!(setup.has(&names::NO_SUGGESTIONS));
    setup.update(|setup, cx| {
        setup.set_suggesting(vec!["claude".into()], cx);
        setup.suggested("claude", vec![worked_in("/shop", 3)], cx);
    });
    setup.click(&names::CONTINUE);
    let heard = setup.take_heard();
    let [SetupEvent::AddFolders { visit, .. }] = &heard[..] else {
        panic!("it did not ask for the folder: {heard:?}");
    };
    setup.update(|setup, cx| {
        setup.set_projects(vec!["/shop".into()], cx);
        setup.folders_added(*visit, [].into(), cx);
    });
    assert!(setup.has(&names::TOOLS));
}

#[test]
fn a_phone_connects_from_a_sheet_over_the_setup() {
    let relay = corso_devices_view::names::RELAY_STEP;
    let mut setup = Try::open(DESKTOP);
    setup.click(&names::step(Step::Phone));
    setup.click(&corso_devices_view::names::RELAY);
    assert!(setup.has(&relay) && setup.has(&names::SETUP));
    setup.driver.press("escape");
    for _ in 0..5 {
        setup.settle();
    }
    assert!(!setup.has(&relay) && setup.has(&names::SETUP));
    assert!(setup.take_heard().is_empty());
}

#[test]
fn on_a_phone_there_is_no_step_for_one() {
    let mut setup = Try::open(PHONE);
    for _ in 0..3 {
        setup.click(&names::CONTINUE);
    }
    assert!(setup.has(&names::TOOLS));
    assert_eq!(setup.says(), "Finish");
}
