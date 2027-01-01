//! Draws short messages into a folder, light and dark, without opening a window.
//!
//!   cargo run -p corso-ui --features driver --example toasts -- <folder>

use std::path::PathBuf;

use corso_ui::driver::picture;
use corso_ui::names::Name;
use corso_ui::shell::Shell;
use corso_ui::shortcut::Shortcut;
use corso_ui::theme::{Preference, ThemeName};
use corso_ui::toast::{self, Button, Toast};
use gpui::{px, size};

fn undo() -> Toast {
    let shortcut = Shortcut::same("Shift+T");
    let button = Button::new(Name::new("undo"), "Undo", |id, _, cx| {
        toast::dismiss(id, cx);
    });
    Toast::new("Agent archived").button(button.shortcut(shortcut))
}

fn main() {
    let folder: PathBuf = std::env::args().nth(1).expect("a folder").into();
    std::fs::create_dir_all(&folder).expect("a folder to write to");
    type Make = fn() -> Toast;
    let toasts: [(&str, Make); 6] = [
        ("copied", || Toast::copied(Some("terminal ID"))),
        ("error", || {
            Toast::error("Failed to create terminal: it is missing")
        }),
        ("success", || Toast::success("Done")),
        ("info", || Toast::info("Something to know")),
        ("warning", || Toast::warning("Something to look at")),
        ("undo", undo),
    ];
    for (wide, width, height) in [("", 1200., 800.), ("-phone", 390., 844.)] {
        for theme in [ThemeName::Light, ThemeName::Dark] {
            for (name, toast) in toasts {
                let file = format!("{name}{wide}-{theme:?}-ours.png").to_lowercase();
                let area = size(px(width), px(height));
                let preference = Preference::Always(theme);
                picture(&folder.join(file), area, preference, |window, cx| {
                    let mut shell = Shell::new(window, cx);
                    shell.start(cx);
                    shell.show_tabs(true, cx);
                    toast::show(toast(), cx);
                    shell
                });
            }
        }
    }
}
