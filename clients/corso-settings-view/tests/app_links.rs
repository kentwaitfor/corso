//! The row about links to other apps, used without a window.

#[allow(dead_code, reason = "the other tests use the rest")]
mod sample;

use std::rc::Rc;

use corso_settings_view::{AppPage, Page, names};
use corso_ui::card::text_name;
use corso_ui::device::Device;
use corso_ui::driver::Driver;
use corso_ui::storage::{Memory, Storage};
use corso_ui::theme::Preference;
use gpui::{px, size};
use sample::shell;

const KEPT: &str = "@paseo:external-protocols";

#[test]
fn a_reset_forgets_all_apps() {
    let storage = Rc::new(Memory::default());
    let kept = r#"{"version":1,"allowedProtocols":["vscode:","cursor:"]}"#;
    storage.write(KEPT, kept);
    let device = Device {
        storage: storage.clone(),
        ..Device::forgetful()
    };
    let area = size(px(1200.), px(900.));
    let mut driver = Driver::open_on(device, area, Preference::Auto, |window, cx| {
        let (shell, app) = shell(window, cx);
        app.screen.update(cx, |screen, cx| {
            screen.open(Page::App(AppPage::General), cx);
        });
        shell
    });
    assert!(driver.find(&names::APP_LINKS_ROW).is_some());
    let hint = text_name("Always allowed: cursor:, vscode:");
    assert!(driver.find(&hint).is_some());
    driver.click(&names::APP_LINKS_RESET);
    assert!(driver.find(&hint).is_none());
    let hint = text_name("Ask before opening custom app links");
    assert!(driver.find(&hint).is_some());
    let kept = storage.read(KEPT).unwrap();
    assert!(!kept.contains("cursor"));
    // There is nothing more to forget.
    storage.write(KEPT, "");
    driver.click(&names::APP_LINKS_RESET);
    assert_eq!(storage.read(KEPT).unwrap(), "");
}
