//! What is being edited when the host goes away, used without a window.

#[allow(dead_code, reason = "the other tests use the rest")]
mod sample;

use std::time::Duration;

use corso_settings::host::{HostSettings, Metadata};
use corso_settings_view::{Host, HostPage, Page, Reach, names};
use corso_ui::driver::Driver;
use corso_ui::theme::Preference;
use gpui::{Pixels, Size, px, size};
use sample::{host, shell};

const WIDE: Size<Pixels> = size(px(1200.), px(1500.));
const A_WHILE: Duration = Duration::from_millis(400);

#[test]
fn a_sheet_for_a_setting_of_the_host_closes_with_it() {
    for (page, button, sheet) in [
        (HostPage::Tools, names::EDIT_PROMPT, names::PROMPT_SHEET),
        (
            HostPage::Workspaces,
            names::INSTRUCTIONS_ROW,
            names::INSTRUCTIONS_SHEET,
        ),
        (
            HostPage::Terminals,
            names::ADD_PROFILE,
            names::PROFILE_SHEET,
        ),
        (HostPage::Daemon, names::EDIT_RESUME, names::RESUME_SHEET),
    ] {
        let mut own = None;
        let mut driver = Driver::open(WIDE, Preference::Auto, |window, cx| {
            let (shell, app) = shell(window, cx);
            own = Some(app);
            shell
        });
        let screen = own.expect("it was opened").screen;
        driver.update(|_, cx| {
            screen.update(cx, |screen, cx| {
                screen.open(Page::Host(page), cx);
                if page == HostPage::Workspaces {
                    let metadata = Some(Metadata {
                        model: None,
                        instructions: Some("Be brief.".into()),
                    });
                    let settings = HostSettings {
                        metadata,
                        ..HostSettings::default()
                    };
                    screen.set_host_settings(settings, cx);
                }
            });
        });
        driver.click(&button);
        driver.wait(A_WHILE);
        let mut is_open_while = |reach| {
            let host = Host {
                reach,
                ..host(true)
            };
            driver.update(|_, cx| {
                screen.update(cx, |screen, cx| screen.set_host(Some(host), cx));
            });
            driver.wait(A_WHILE);
            driver.find(&sheet).is_some()
        };
        assert!(is_open_while(Reach::Online), "{sheet:?}");
        assert!(!is_open_while(Reach::Offline), "{sheet:?}");
        // It does not come back by itself.
        assert!(!is_open_while(Reach::Online), "{sheet:?}");
    }
}
