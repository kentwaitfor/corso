//! Where the user says that a plugin is.

/// A place as the user wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<'a> {
    /// A folder of this computer, and where in it the plugin is.
    Folder {
        folder: &'a str,
        inside: Option<&'a str>,
    },
    /// In Git, in npm, or in a list of plugins.
    Elsewhere,
}

impl<'a> Source<'a> {
    pub fn read(text: &'a str) -> Self {
        let is_marked = text.starts_with("npm:")
            || text.starts_with("github:")
            || (text.starts_with("git:") && !text.starts_with("git://"));
        let (folder, inside) = split(text);
        if is_marked || !is_folder(folder) {
            return Self::Elsewhere;
        }
        Self::Folder { folder, inside }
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

/// Takes the path of the plugin inside its folder from the end.
fn split(text: &str) -> (&str, Option<&str>) {
    match text.rsplit_once(':') {
        Some((folder, inside)) if !text.contains("://") && is_portable(inside) => {
            (folder, Some(inside))
        }
        _ => (text, None),
    }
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
        for (text, source) in [
            ("/a/b", folder("/a/b", None)),
            ("~/a:plugins/b", folder("~/a", Some("plugins/b"))),
            (".:.", folder(".", Some("."))),
            ("../a", folder("../a", None)),
            ("/a:../b", folder("/a:../b", None)),
            ("C:\\a", folder("C:\\a", None)),
            (".a", Source::Elsewhere),
            ("npm:/a", Source::Elsewhere),
            ("git:/a", Source::Elsewhere),
            ("owner/repo", Source::Elsewhere),
            ("https://git.example/a", Source::Elsewhere),
            ("git@git.example:a", Source::Elsewhere),
        ] {
            assert_eq!(Source::read(text), source, "{text}");
        }
    }
}
