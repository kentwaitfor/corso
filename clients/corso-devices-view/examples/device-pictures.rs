//! Saves pictures of the devices of a made-up daemon and of the sheets. No window opens.
//!
//!   cargo run -p corso-devices-view --example device-pictures -- <folder>

#[path = "../tests/sample/mod.rs"]
#[expect(dead_code, reason = "the tests need more of it")]
mod sample;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use corso_devices::{Access, PasswordState};
use corso_ui::driver::{Step, picture_after};
use corso_ui::layout::Sizing;
use corso_ui::theme::{Preference, ThemeName};
use gpui::{Pixels, Point, point, px, size};

use sample::{ALLOWED, Daemon, Page, devices};

fn main() {
    let folder: PathBuf = std::env::args().nth(1).expect("a folder").into();
    std::fs::create_dir_all(&folder).expect("a folder to write to");
    let at = |x: f32, y: f32| point(px(x), px(y));
    for theme in [ThemeName::Light, ThemeName::Dark] {
        let looks: [(&str, bool, PasswordState, &[Point<Pixels>]); 6] = [
            ("list", true, PasswordState::NotSet, &[at(600., 330.)]),
            ("ways", true, PasswordState::NotSet, &[at(330., 40.)]),
            (
                "consent",
                false,
                PasswordState::NotSet,
                &[at(330., 40.), at(600., 290.)],
            ),
            (
                "code",
                true,
                PasswordState::NotSet,
                &[at(330., 40.), at(600., 290.)],
            ),
            ("set", true, PasswordState::NotSet, &[at(600., 130.)]),
            ("change", true, PasswordState::Set, &[at(600., 130.)]),
        ];
        for (name, has_relay, password, clicks) in looks {
            let file = folder.join(format!("{theme:?}-{name}.png").to_lowercase());
            let mut steps = vec![Step::Wait(Duration::from_secs(1))];
            for place in clicks {
                steps.push(Step::Click(*place, 1));
                steps.push(Step::Wait(Duration::from_secs(1)));
            }
            let daemon = Rc::<Daemon>::default();
            daemon.is_relay_enabled.set(has_relay);
            let access = Access {
                password,
                is_local: false,
                ..ALLOWED
            };
            let view = Preference::Always(theme);
            picture_after(
                &steps,
                &file,
                size(px(1200.), px(800.)),
                view,
                |window, cx| {
                    let (shell, _) =
                        Page::in_shell(&daemon, (access, false), Sizing::Pointer, window, cx);
                    daemon.tell(&Ok(devices()), cx);
                    shell
                },
            );
        }
    }
}
