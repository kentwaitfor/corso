//! The picture of a provider that a plugin brings. The apps draw it, so it must not be able to do anything.

use std::path::{Component, Path, PathBuf};

const LARGEST: usize = 64 * 1024;

/// Reads the picture from the plugin's folder.
pub(crate) fn read(folder: &Path, icon: &str) -> Result<String, String> {
    let wrong = |why: &str| format!("Invalid plugin provider icon \"{icon}\": {why}");
    let outside = || wrong("path leaves the plugin directory");
    let missing = || wrong("file does not exist or is not a regular file");
    let folder = folder.canonicalize().map_err(|error| error.to_string())?;
    if !plain(&folder.join(icon)).starts_with(&folder) {
        return Err(outside());
    }
    let file = folder.join(icon).canonicalize().map_err(|_| missing())?;
    if !file.starts_with(&folder) {
        return Err(outside());
    }
    if !file.is_file() {
        return Err(missing());
    }
    let svg = std::fs::read(&file).map_err(|error| error.to_string())?;
    let svg = String::from_utf8_lossy(&svg).into_owned();
    match problem(&svg) {
        Some(why) => Err(wrong(why)),
        None => Ok(svg),
    }
}

/// The path without `.` and `..`, whatever is on the disk.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    plain
}

/// Why the apps would not draw it.
fn problem(svg: &str) -> Option<&'static str> {
    if svg.len() > LARGEST {
        return Some("exceeds 64 KiB");
    }
    let low = svg.to_ascii_lowercase();
    if !low.trim_start().starts_with("<svg") || !has_element(low.trim_start(), "svg") {
        return Some("not an SVG document");
    }
    for (element, why) in [
        ("script", "script elements are not allowed"),
        ("foreignobject", "foreignObject elements are not allowed"),
        ("style", "style elements are not allowed"),
    ] {
        if has_element(&low, element) {
            return Some(why);
        }
    }
    if has_handler(&low) {
        return Some("event-handler attributes are not allowed");
    }
    let has_script = low.match_indices("javascript").any(|(at, word)| {
        let rest = low[at + word.len()..].trim_start();
        rest.starts_with(':')
    });
    if has_script {
        return Some("javascript URLs are not allowed");
    }
    (!links(&low).all(|link| link.starts_with('#')))
        .then_some("external href references are not allowed")
}

fn has_element(low: &str, name: &str) -> bool {
    let start = format!("<{name}");
    low.match_indices(&start).any(|(at, _)| {
        let next = low[at + start.len()..].chars().next();
        next.is_some_and(|next| next == '>' || next.is_whitespace())
    })
}

/// What follows each attribute, by where its name starts.
fn attributes<'a>(low: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    low.match_indices(name).filter_map(move |(at, _)| {
        let is_start = low[..at].ends_with(char::is_whitespace);
        is_start.then(|| &low[at + name.len()..])
    })
}

/// Whether there is an attribute such as `onload`.
fn has_handler(low: &str) -> bool {
    attributes(low, "on").any(|rest| {
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let after = rest.trim_start_matches(is_name);
        after.len() < rest.len() && after.trim_start().starts_with('=')
    })
}

/// What the picture refers to.
fn links(low: &str) -> impl Iterator<Item = &str> {
    let all = attributes(low, "href").chain(attributes(low, "xlink:href"));
    all.filter_map(|rest| {
        let value = rest.trim_start().strip_prefix('=')?.trim_start();
        for quote in ['"', '\''] {
            if let Some(quoted) = value.strip_prefix(quote)
                && let Some((link, _)) = quoted.split_once(quote)
            {
                return Some(link);
            }
        }
        let end = value.find(|c: char| c.is_whitespace() || c == '>');
        Some(&value[..end.unwrap_or(value.len())])
    })
}

#[cfg(test)]
mod tests {
    use corso_system::files::TestFolder;

    use super::*;

    #[test]
    fn a_picture_cannot_do_anything() {
        for (svg, why) in [
            ("<svg xmlns=\"a\"><use href='#a'/></svg>", None),
            (" \n<SVG><path/></SVG>", None),
            ("<svgs>", Some("not an SVG document")),
            ("<?xml?><svg>", Some("not an SVG document")),
            ("<svg><script >", Some("script elements are not allowed")),
            (
                "<svg><foreignObject>",
                Some("foreignObject elements are not allowed"),
            ),
            ("<svg><style>", Some("style elements are not allowed")),
            (
                "<svg onLoad = 'a'>",
                Some("event-handler attributes are not allowed"),
            ),
            ("<svg on='a' icon='b'>", None),
            (
                "<svg a='javascript :b'>",
                Some("javascript URLs are not allowed"),
            ),
            (
                "<svg><a xlink:href=\"https://a.test\">",
                Some("external href references are not allowed"),
            ),
            (
                "<svg><a href=a>",
                Some("external href references are not allowed"),
            ),
        ] {
            assert_eq!(problem(svg), why, "{svg}");
        }
        let long = format!("<svg>{}", " ".repeat(LARGEST));
        assert_eq!(problem(&long), Some("exceeds 64 KiB"));
    }

    #[test]
    fn a_picture_is_in_the_folder_of_its_plugin() {
        let outside = TestFolder::new();
        std::fs::write(outside.0.join("a.svg"), "<svg>").unwrap();
        let plugin = TestFolder::new();
        std::fs::write(plugin.0.join("a.svg"), "<svg>").unwrap();
        std::os::unix::fs::symlink(outside.0.join("a.svg"), plugin.0.join("b.svg")).unwrap();
        assert_eq!(
            read(&plugin.0, "./x/../a.svg").unwrap_err(),
            missing("./x/../a.svg")
        );
        assert_eq!(read(&plugin.0, "./a.svg").unwrap(), "<svg>");
        let leaves = |icon: &str| {
            format!("Invalid plugin provider icon \"{icon}\": path leaves the plugin directory")
        };
        for icon in ["../a.svg", "b.svg", "/etc/hosts"] {
            assert_eq!(read(&plugin.0, icon).unwrap_err(), leaves(icon));
        }
        for icon in [".", "c.svg"] {
            assert_eq!(read(&plugin.0, icon).unwrap_err(), missing(icon));
        }
    }

    fn missing(icon: &str) -> String {
        format!(
            "Invalid plugin provider icon \"{icon}\": file does not exist or is not a regular file"
        )
    }
}
