//! The notes about each release, used without a window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use corso_help_view::{News, ReleaseNotes, names};
use corso_ui::card::text_name;
use corso_ui::driver::Driver;
use corso_ui::names::Name;
use corso_ui::shell::Shell;
use corso_ui::theme::Preference;
use gpui::prelude::*;
use gpui::{Entity, Pixels, Size, px, size};

const CHANGELOG: &str = include_str!("changelog.md");
const DESKTOP: Size<Pixels> = size(px(1200.), px(800.));

/// What the web answers.
type Web = Rc<RefCell<Option<String>>>;

struct App {
    driver: Driver,
    shell: Entity<Shell>,
    notes: Entity<ReleaseNotes>,
    web: Web,
    asked: Rc<Cell<usize>>,
}

impl App {
    fn new(answer: Option<&str>) -> Self {
        let web = Web::new(RefCell::new(answer.map(str::to_owned)));
        let asked = Rc::new(Cell::new(0));
        let (answers, count) = (web.clone(), asked.clone());
        let mut parts = None;
        let slot = &mut parts;
        let driver = Driver::open(DESKTOP, Preference::Auto, |window, cx| {
            let mut shell = Shell::new(window, cx);
            shell.start(cx);
            let notes = cx.new(|_| {
                ReleaseNotes::new(Rc::new(move |cx| {
                    count.set(count.get() + 1);
                    let answer = answers.borrow().clone();
                    let wait = cx.background_executor().timer(Duration::from_secs(1));
                    cx.spawn(async move |_| {
                        wait.await;
                        answer
                    })
                }))
            });
            *slot = Some((cx.entity(), notes));
            shell
        });
        let (shell, notes) = parts.expect("it was opened");
        Self {
            driver,
            shell,
            notes,
            web,
            asked,
        }
    }

    /// Opens the sheet, without waiting for the web.
    fn open(&mut self) {
        let (shell, notes) = (self.shell.clone(), self.notes.clone());
        self.driver.update(|window, cx| {
            let news = cx.new(|cx| News::new(notes, "0.22.4", cx));
            shell.update(cx, |shell, cx| {
                shell.open_sheet(names::NEWS, news, window, cx);
            });
        });
        self.driver.wait(Duration::from_millis(500));
    }

    fn opened(answer: Option<&str>) -> Self {
        let mut app = Self::new(answer);
        app.open();
        app.settle();
        app
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.driver.wait(Duration::from_millis(500));
        }
    }

    fn close(&mut self) {
        self.driver.press("escape");
        self.settle();
        assert!(!self.has(&names::NEWS));
    }

    fn has(&mut self, name: &Name) -> bool {
        self.driver.find(name).is_some()
    }

    fn has_release(&mut self, version: &str) -> bool {
        self.has(&names::release(version))
    }

    fn card(&mut self) -> [f32; 2] {
        let card = Name::of(names::NEWS.as_str(), "card");
        let card = self.driver.find(&card).expect("a dialog").size;
        [card.width.into(), card.height.into()]
    }
}

#[test]
fn the_newest_releases_are_there_first() {
    let mut app = App::new(Some(CHANGELOG));
    app.open();
    assert!(app.has(&names::NEWS_LOADING));
    assert_eq!(app.card(), [620., 639.]);
    app.settle();
    assert!(!app.has(&names::NEWS_LOADING));
    assert_eq!(app.card(), [620., 639.]);
    assert!(app.has_release("0.23.0"));
    assert!(app.has(&text_name("December 30, 2026")));
    assert!(app.has(&text_name("Installed")));
    assert!(app.has_release("0.22.1") && !app.has_release("0.22.0"));
    app.driver.scroll(&names::release("0.22.2"), 2000.);
    app.settle();
    app.driver.click(&names::MORE_NEWS);
    app.settle();
    assert!(app.has_release("0.22.0") && !app.has(&names::MORE_NEWS));
}

#[test]
fn highlights_stand_for_all_changes_until_these_are_wanted() {
    let mut app = App::opened(Some(CHANGELOG));
    let height = |app: &mut App| {
        let release = app.driver.find(&names::release("0.23.0"));
        release.expect("the release").size.height
    };
    let button = names::all_changes("0.23.0");
    let before = height(&mut app);
    // Those without highlights show everything, or have nothing more.
    for version in ["0.22.4", "0.22.1"] {
        assert!(!app.has(&names::all_changes(version)), "{version}");
    }
    app.driver.click(&button);
    app.settle();
    let label = app.driver.heard(&button).expect("a button").label;
    assert_eq!(label.as_deref(), Some("Hide all changes"));
    assert!(height(&mut app) > before + px(60.));
    app.driver.click(&button);
    app.settle();
    assert_eq!(height(&mut app), before);
}

#[test]
fn it_can_be_tried_again() {
    // A page about an error is no changelog either.
    for answer in [None, Some("404: Not Found")] {
        let mut app = App::opened(answer);
        assert!(app.has(&names::NO_NEWS));
        *app.web.borrow_mut() = Some(CHANGELOG.into());
        app.driver.click(&names::RETRY_NEWS);
        assert!(app.has(&names::NEWS_LOADING));
        app.settle();
        assert!(app.has_release("0.23.0") && !app.has(&names::NO_NEWS));
        assert_eq!(app.asked.get(), 2);
    }
}

#[test]
fn what_is_known_stays_until_there_is_something_newer() {
    let mut app = App::opened(Some(CHANGELOG));
    app.close();
    // Without the web it is still there, and at once.
    *app.web.borrow_mut() = None;
    app.open();
    assert!(app.has_release("0.23.0"));
    app.settle();
    assert!(app.has_release("0.23.0") && !app.has(&names::NO_NEWS));
    app.close();
    let newer = CHANGELOG.replacen("## ", "## 0.24.0 - 2027-01-02\n\n- New\n\n## ", 1);
    *app.web.borrow_mut() = Some(newer);
    app.open();
    assert!(!app.has_release("0.24.0"));
    app.settle();
    assert!(app.has_release("0.24.0") && app.has_release("0.23.0"));
    assert_eq!(app.asked.get(), 3);
}
