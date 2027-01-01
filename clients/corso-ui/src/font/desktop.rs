//! The font that a browser takes for `system-ui` on Linux.
//!
//! It is the one that GTK has from the settings of the desktop. What the rules of fontconfig say
//! about `system-ui` itself does not count.

use std::path::PathBuf;
use std::process::Command;
use std::{env, fs};

use gpui::SharedString;

/// What GTK and fontconfig take when nothing else was chosen.
const PLAIN: &str = "sans";

/// What GTK has at the end of a font's name, and what is no part of its family.
const STYLES: [&str; 30] = [
    "regular",
    "normal",
    "roman",
    "thin",
    "ultralight",
    "extralight",
    "light",
    "semilight",
    "demilight",
    "book",
    "medium",
    "semibold",
    "demibold",
    "bold",
    "ultrabold",
    "extrabold",
    "heavy",
    "black",
    "ultraheavy",
    "extrablack",
    "italic",
    "oblique",
    "smallcaps",
    "ultracondensed",
    "extracondensed",
    "condensed",
    "semicondensed",
    "semiexpanded",
    "expanded",
    "extraexpanded",
];

pub(super) fn family() -> Option<SharedString> {
    let chosen = chosen(
        |name| env::var(name).ok().filter(|value| !value.is_empty()),
        || {
            answer(
                "gsettings",
                &["get", "org.gnome.desktop.interface", "font-name"],
            )
        },
        |path| fs::read_to_string(path).ok(),
    );
    installed(chosen.as_deref().unwrap_or(PLAIN))
}

/// The families that the desktop names, with commas between them. GTK asks the settings of GNOME
/// under Wayland. Under X11 it hears of them from a part of GNOME, and only has its own file in
/// other desktops.
fn chosen(
    variable: impl Fn(&str) -> Option<String>,
    settings: impl Fn() -> Option<String>,
    file: impl Fn(PathBuf) -> Option<String>,
) -> Option<String> {
    let is_gnome = || {
        let desktop = variable("XDG_CURRENT_DESKTOP").unwrap_or_default();
        desktop
            .split(':')
            .any(|name| matches!(name, "GNOME" | "Unity"))
    };
    let of_desktop = (variable("WAYLAND_DISPLAY").is_some() || is_gnome())
        .then(settings)
        .flatten();
    let of_gtk = || {
        let own = variable("XDG_CONFIG_HOME").map(PathBuf::from);
        let own = own.or_else(|| Some(PathBuf::from(variable("HOME")?).join(".config")));
        let folders = own.into_iter().chain([PathBuf::from("/etc")]);
        folders
            .filter_map(|folder| file(folder.join("gtk-3.0/settings.ini")))
            .find_map(|file| in_file(&file))
    };
    let font = of_desktop.or_else(of_gtk)?;
    let families = families(font.trim().trim_matches('\''));
    (!families.is_empty()).then(|| families.to_owned())
}

fn in_file(file: &str) -> Option<String> {
    file.lines().find_map(|line| {
        let (name, font) = line.split_once('=')?;
        (name.trim() == "gtk-font-name").then(|| font.trim().to_owned())
    })
}

/// A font is written as "Noto Sans Bold 11".
fn families(font: &str) -> &str {
    let (mut families, size) = font.rsplit_once(' ').unwrap_or((font, ""));
    if size.trim_end_matches("px").parse::<f32>().is_err() {
        families = font;
    }
    while let Some((rest, last)) = families.trim_end().rsplit_once(' ') {
        let last = last.replace('-', "").to_lowercase();
        if !STYLES.contains(&last.as_str()) {
            break;
        }
        families = rest;
    }
    families.trim_end_matches([' ', ','])
}

/// The family that is there for it.
fn installed(families: &str) -> Option<SharedString> {
    answer("fc-match", &["-f", "%{family[0]}", &pattern(families)]).map(SharedString::from)
}

/// In a pattern of fontconfig, a size follows "-" and the rest follows ":".
fn pattern(families: &str) -> String {
    let mut pattern = String::new();
    for letter in families.chars() {
        if matches!(letter, '\\' | '-' | ':') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    pattern
}

fn answer(program: &str, arguments: &[&str]) -> Option<String> {
    let answer = Command::new(program).args(arguments).output().ok()?;
    let text = String::from_utf8(answer.stdout).ok()?;
    (answer.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Chromium took in the same surroundings.
    #[test]
    fn takes_the_font_of_the_desktop() {
        let family = |variables: &[(&str, &str)], settings: Option<&str>, file: Option<&str>| {
            chosen(
                |name| {
                    let mut all = variables.iter();
                    all.find(|(own, _)| *own == name)
                        .map(|(_, value)| (*value).to_owned())
                },
                || settings.map(str::to_owned),
                |path| {
                    (*path == *"/own/gtk-3.0/settings.ini")
                        .then_some(file)?
                        .map(str::to_owned)
                },
            )
        };
        let home = ("XDG_CONFIG_HOME", "/own");
        let wayland = [home, ("WAYLAND_DISPLAY", "wayland-0")];
        let gnome = [home, ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")];
        let set = Some("'Liberation Serif Bold 11'\n");
        let file = Some("[Settings]\ngtk-font-name = Noto Sans CJK JP 11\n");

        let serif = Some("Liberation Serif".to_owned());
        assert_eq!(family(&wayland, set, file), serif);
        assert_eq!(family(&gnome, set, file), serif);
        let japanese = Some("Noto Sans CJK JP".to_owned());
        assert_eq!(family(&[home], set, file), japanese);
        assert_eq!(family(&wayland, None, file), japanese);
        assert_eq!(family(&[home], set, None), None);
    }

    #[test]
    fn a_family_has_neither_size_nor_style() {
        for (font, family) in [
            ("Cantarell 11", "Cantarell"),
            ("Ubuntu Sans Semi-Bold Italic 10.5", "Ubuntu Sans"),
            ("Noto Sans, 10", "Noto Sans"),
            ("Source Sans 3", "Source Sans"),
            ("Source Sans 3 11", "Source Sans 3"),
            ("Sans 14px", "Sans"),
            ("Cantarell", "Cantarell"),
        ] {
            assert_eq!(families(font), family);
        }
    }

    /// Without the marks, fontconfig looks for "system" and "Font".
    #[test]
    fn a_hyphen_stays_in_the_name() {
        assert_eq!(pattern("system-ui"), r"system\-ui");
        assert_eq!(pattern("Font-X:Y, Sans"), r"Font\-X\:Y, Sans");
    }
}
