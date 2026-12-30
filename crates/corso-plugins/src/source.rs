//! Where the user says that a plugin is.

use crate::sources::registry::Listed;

/// A place as the user wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<'a> {
    /// A folder of this computer, and where in it the plugin is.
    Folder {
        folder: &'a str,
        inside: Option<&'a str>,
    },
    /// In Git, in npm, or in a list of plugins, and where in it the plugin is.
    Elsewhere {
        place: &'a str,
        inside: Option<&'a str>,
    },
}

impl<'a> Source<'a> {
    pub fn read(text: &'a str) -> Self {
        let mark = ["npm:", "github:", "git:"].into_iter();
        let mark = mark
            .filter(|mark| text.starts_with(mark) && !text.starts_with("git://"))
            .map(str::len)
            .next();
        let rest = &text[mark.unwrap_or_default()..];
        let inside = inside(rest, !text.starts_with("npm:"));
        let place = &text[..text.len() - inside.map_or(0, |inside| inside.len() + 1)];
        if mark.is_none() && is_folder(place) {
            let folder = place;
            return Self::Folder { folder, inside };
        }
        if Listed::read(text, None).is_some() {
            return Self::Elsewhere {
                place: text,
                inside: None,
            };
        }
        Self::Elsewhere { place, inside }
    }
}

fn is_folder(text: &str) -> bool {
    let is_slash = |byte: Option<&u8>| matches!(byte, Some(b'/' | b'\\'));
    let bytes = text.as_bytes();
    let after_dots = text.strip_prefix("..").or(text.strip_prefix('.'));
    let is_near =
        after_dots.is_some_and(|rest| rest.is_empty() || is_slash(rest.as_bytes().first()));
    let has_drive = bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && is_slash(bytes.get(2));
    is_near || text.starts_with(['/', '~']) || text.starts_with("\\\\") || has_drive
}

/// The path of the plugin inside its place, from the end of the text.
fn inside(text: &str, can_be_git: bool) -> Option<&str> {
    let (place, inside) = text.rsplit_once(':')?;
    if !is_portable(inside) {
        return None;
    }
    if let Some((_, after)) = text.split_once("://") {
        // Before the first `/` it is a port.
        let path = after.find('/')? + text.len() - after.len();
        return (place.len() >= path).then_some(inside);
    }
    // In `git@host:path` this is the path of the repository.
    let is_whole_repository = can_be_git
        && place.split_once('@').is_some_and(|(user, host)| {
            let is_name = |name: &str, not: char| {
                !name.is_empty()
                    && !name.contains(|letter: char| letter == not || letter.is_whitespace())
            };
            is_name(user, '/') && is_name(host, ':')
        });
    (!is_whole_repository).then_some(inside)
}

fn is_portable(path: &str) -> bool {
    path == "."
        || !path
            .split(['/', '\\'])
            .any(|part| ["", ".", ".."].contains(&part))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_told_from_other_places() {
        let folder = |folder, inside| Source::Folder { folder, inside };
        let other = |place, inside| Source::Elsewhere { place, inside };
        for (text, source) in [
            ("/a/b", folder("/a/b", None)),
            ("~/a:plugins/b", folder("~/a", Some("plugins/b"))),
            (".:.", folder(".", Some("."))),
            ("../a", folder("../a", None)),
            ("/a:../b", folder("/a:../b", None)),
            ("C:\\a", folder("C:\\a", None)),
            ("C:/:plugins/b", folder("C:/", Some("plugins/b"))),
            (".a", other(".a", None)),
            ("npm:/a", other("npm:/a", None)),
            ("npm:a@1.2.0:b", other("npm:a@1.2.0", Some("b"))),
            ("npm:@a/b@next:c/d", other("npm:@a/b@next", Some("c/d"))),
            ("git:/a", other("git:/a", None)),
            ("git:file:///a:b/c", other("git:file:///a", Some("b/c"))),
            ("owner/repo", other("owner/repo", None)),
            ("owner/repo:a/b", other("owner/repo", Some("a/b"))),
            ("github:owner/repo:a", other("github:owner/repo", Some("a"))),
            ("git.example:8443/a/b", other("git.example:8443/a/b", None)),
            (
                "https://git.example/a",
                other("https://git.example/a", None),
            ),
            (
                "https://git.example:1",
                other("https://git.example:1", None),
            ),
            (
                "ssh://git.example:22/a:b",
                other("ssh://git.example:22/a", Some("b")),
            ),
            ("git@git.example:a", other("git@git.example:a", None)),
            ("git@git.example:a:b", other("git@git.example:a", Some("b"))),
        ] {
            assert_eq!(Source::read(text), source, "{text}");
        }
    }
}
