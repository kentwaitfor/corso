//! The page about the app, used without a window.

#[allow(dead_code, reason = "the other tests use the rest")]
mod sample;

use std::cell::RefCell;
use std::rc::Rc;

use corso_settings_view::{AppPage, Page, names};
use corso_ui::driver::Driver;
use corso_ui::shell::Asked;
use corso_ui::theme::Preference;
use gpui::{px, size};
use sample::shell;

#[test]
fn the_report_and_the_news_are_asked_for() {
    let asked = Rc::<RefCell<Vec<Asked>>>::default();
    let heard = asked.clone();
    let area = size(px(1200.), px(900.));
    let mut driver = Driver::open(area, Preference::Auto, |window, cx| {
        let (shell, app) = shell(window, cx);
        let own = cx.entity();
        cx.subscribe(&own, move |_, _, asked: &Asked, _| {
            heard.borrow_mut().push(*asked);
        })
        .detach();
        app.screen
            .update(cx, |screen, cx| screen.open(Page::App(AppPage::About), cx));
        shell
    });
    driver.click(&names::TEST_AUDIO);
    assert!(asked.borrow().is_empty());
    driver.click(&names::RUN_DIAGNOSTIC);
    driver.click(&names::WHATS_NEW);
    assert_eq!(asked.take(), [Asked::Diagnostics, Asked::News]);
}
