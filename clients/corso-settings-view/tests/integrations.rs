//! The switch for the command `corso`, used without a window and with a made-up computer.

#[allow(dead_code, reason = "the other tests use the rest")]
mod sample;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use corso_settings_view::{AppPage, CommandLine, Page, names};
use corso_ui::driver::Driver;
use corso_ui::theme::Preference;
use corso_ui::toast::TOAST;
use gpui::{App, Task, px, size};
use sample::shell;

#[derive(Default)]
struct Computer {
    is_there: Cell<bool>,
    /// Somebody else put the command there.
    is_theirs: bool,
    fails: Cell<bool>,
    changes: Cell<usize>,
}

impl Computer {
    fn end(&self) -> Task<Result<bool, String>> {
        Task::ready(if self.fails.get() {
            Err("made up".into())
        } else {
            Ok(self.is_there.get())
        })
    }

    fn change(&self, is_there: bool) -> Task<Result<bool, String>> {
        self.changes.set(self.changes.get() + 1);
        if !self.fails.get() {
            self.is_there.set(is_there);
        }
        self.end()
    }
}

impl CommandLine for Computer {
    fn look(&self, _: &App) -> Task<Result<bool, String>> {
        self.end()
    }

    fn install(&self, _: &App) -> Task<Result<bool, String>> {
        self.change(true)
    }

    fn uninstall(&self, _: &App) -> Task<Result<bool, String>> {
        self.change(self.is_theirs)
    }
}

fn open(computer: Option<Rc<Computer>>) -> Driver {
    let area = size(px(1200.), px(900.));
    let mut driver = Driver::open(area, Preference::Auto, |window, cx| {
        let (shell, app) = shell(window, cx);
        app.screen.update(cx, |screen, cx| {
            if let Some(computer) = computer {
                screen.set_command(computer, cx);
            }
            screen.open(Page::App(AppPage::General), cx);
        });
        shell
    });
    settle(&mut driver);
    driver
}

fn settle(driver: &mut Driver) {
    driver.wait(Duration::from_millis(400));
}

fn turn(driver: &mut Driver) {
    driver.click(&names::COMMAND_LINE);
    settle(driver);
}

#[test]
fn the_switch_installs_the_command_and_removes_it() {
    let computer = Rc::new(Computer::default());
    let mut driver = open(Some(computer.clone()));
    turn(&mut driver);
    assert!(computer.is_there.get());
    turn(&mut driver);
    assert!(!computer.is_there.get());
    assert!(driver.find(&TOAST).is_none());
}

#[test]
fn a_command_of_somebody_else_stays_and_the_person_hears_of_it() {
    let computer = Rc::new(Computer {
        is_there: Cell::new(true),
        is_theirs: true,
        ..Computer::default()
    });
    let mut driver = open(Some(computer.clone()));
    turn(&mut driver);
    assert!(computer.is_there.get());
    assert!(driver.find(&TOAST).is_some());
}

#[test]
fn a_failure_is_told_and_the_switch_can_be_used_again() {
    let computer = Rc::new(Computer::default());
    let mut driver = open(Some(computer.clone()));
    computer.fails.set(true);
    turn(&mut driver);
    assert!(driver.find(&TOAST).is_some());
    computer.fails.set(false);
    turn(&mut driver);
    assert!(computer.is_there.get());
    assert_eq!(computer.changes.get(), 2);
}

#[test]
fn without_a_command_the_page_says_nothing_of_one() {
    let mut driver = open(None);
    assert!(driver.find(&names::SETUP_AGAIN).is_some());
    assert!(driver.find(&names::INTEGRATIONS).is_none());
}
