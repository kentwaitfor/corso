//! Saves pictures of the first setup. No window opens.
//!
//!   cargo run -p corso-setup-view --example setup-pictures -- <folder>

use std::path::PathBuf;
use std::rc::Rc;

use corso_devices_view::Devices;
use corso_settings::Device;
use corso_settings_view::{Choices, SkillsForSetup};
use corso_setup::{Step, Suggestion};
use corso_setup_view::{FirstSetup, names};
use corso_ui::driver::picture;
use corso_ui::shell::Shell;
use corso_ui::storage::Memory;
use corso_ui::theme::{Preference, ThemeName};
use gpui::prelude::*;
use gpui::{Context, Empty, Window, px, size};

/// Two folders from one provider, while another one still reads.
fn suggest(setup: &mut FirstSetup, cx: &mut Context<FirstSetup>) {
    let folder = |name: &str, sessions, last_used: &str| Suggestion {
        root: format!("/work/{name}"),
        name: name.into(),
        sessions,
        last_used: last_used.into(),
    };
    setup.suggest("2026-02-01T00:00:00Z".parse().expect("a time"), cx);
    setup.set_suggesting(vec!["claude".into(), "codex".into()], cx);
    let found = vec![
        folder("shop", 5, "2026-01-30T12:00:00.000Z"),
        folder("notes", 1, "2026-01-15T12:00:00.000Z"),
    ];
    setup.suggested("claude", found, cx);
}

fn main() {
    let folder: PathBuf = std::env::args().nth(1).expect("a folder").into();
    std::fs::create_dir_all(&folder).expect("a folder to write to");
    let looks = [
        ("appearance", Step::Appearance, false),
        ("projects", Step::Projects, false),
        ("projects-suggested", Step::Projects, false),
        ("projects-added", Step::Projects, true),
        ("orchestration", Step::Orchestration, false),
        ("mobile", Step::Phone, false),
    ];
    for (wide, area) in [("wide", (1200., 800.)), ("phone", (390., 844.))] {
        for theme in [ThemeName::Light, ThemeName::Dark] {
            for (state, step, has_projects) in looks {
                // A phone is not asked to connect a phone.
                if wide == "phone" && step == Step::Phone {
                    continue;
                }
                let file = folder.join(format!("{wide}-{theme:?}-{state}.png").to_lowercase());
                let area = size(px(area.0), px(area.1));
                let shell = move |window: &mut Window, cx: &mut Context<Shell>| {
                    let mut shell = Shell::new(window, cx);
                    shell.start(cx);
                    let choices =
                        cx.new(|_| Choices::load(Device::Desk, Rc::new(Memory::default())));
                    let screen = cx.entity();
                    let skills = SkillsForSetup::new(&screen, cx);
                    let setup = cx.new(|cx| {
                        let list = cx.new(|_| Empty).into();
                        let devices = cx.new(|cx| Devices::new(&screen, cx));
                        let parts = (skills, devices);
                        let mut own = FirstSetup::new(false, choices, list, parts, window, cx);
                        own.reopen(cx);
                        own.go_to(step, cx);
                        if state == "projects-suggested" {
                            suggest(&mut own, cx);
                        }
                        if has_projects {
                            own.set_projects(vec!["/work/shop".into(), "/work/notes".into()], cx);
                        }
                        own
                    });
                    shell.open_sheet(names::SETUP, setup, window, cx);
                    shell
                };
                picture(&file, area, Preference::Always(theme), shell);
            }
        }
    }
}
