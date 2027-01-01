//! What went wrong with a file, in the words of Node.js, which clients know from Paseo.

use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// An error in the words that clients know.
pub fn said(error: &io::Error, call: &str, path: &Path) -> String {
    match known(error) {
        Some(reason) => format!("{reason}, {call} '{}'", path.display()),
        None if path.as_os_str().as_bytes().contains(&0) => {
            let path = quoted(&path.to_string_lossy());
            format!(
                "The argument 'path' must be a string, Uint8Array, or URL without null bytes. \
                 Received {path}"
            )
        }
        None => error.to_string(),
    }
}

/// A text as Node.js shows it in an error, cut where it cuts it.
fn quoted(text: &str) -> String {
    const LONGEST: usize = 128;
    let has = |mark| text.contains(mark);
    let mark = match () {
        () if !has('\'') => '\'',
        () if !has('"') => '"',
        () if !has('`') && !text.contains("${") => '`',
        () => '\'',
    };
    let mut shown = String::from(mark);
    for letter in text.chars() {
        match letter {
            '\u{8}' => shown.push_str("\\b"),
            '\t' => shown.push_str("\\t"),
            '\n' => shown.push_str("\\n"),
            '\u{c}' => shown.push_str("\\f"),
            '\r' => shown.push_str("\\r"),
            '\\' => shown.push_str("\\\\"),
            '\'' if mark == '\'' => shown.push_str("\\'"),
            letter if letter.is_control() => {
                shown.push_str(&format!("\\x{:02X}", u32::from(letter)));
            }
            letter => shown.push(letter),
        }
    }
    shown.push(mark);
    // JavaScript counts some letters twice.
    let mut length = 0;
    let end = shown.char_indices().find(|(_, letter)| {
        length += letter.len_utf16();
        length > LONGEST
    });
    match end {
        Some((end, _)) => format!("{}...", &shown[..end]),
        None => shown,
    }
}

/// Why a whole file could not be read, in the same words.
pub fn unread(error: &io::Error, path: &Path) -> String {
    match error.kind() {
        // Only the reading fails, and by then nobody knows the path.
        io::ErrorKind::IsADirectory => "EISDIR: illegal operation on a directory, read".into(),
        _ => said(error, "open", path),
    }
}

pub fn reason(error: &io::Error) -> String {
    known(error).unwrap_or_else(|| error.to_string())
}

fn known(error: &io::Error) -> Option<String> {
    let (code, words) = match error
        .raw_os_error()
        .map(rustix::io::Errno::from_raw_os_error)
    {
        Some(rustix::io::Errno::NOENT) => ("ENOENT", "no such file or directory"),
        Some(rustix::io::Errno::EXIST) => ("EEXIST", "file already exists"),
        Some(rustix::io::Errno::NOTDIR) => ("ENOTDIR", "not a directory"),
        Some(rustix::io::Errno::ACCESS) => ("EACCES", "permission denied"),
        Some(rustix::io::Errno::PERM) => ("EPERM", "operation not permitted"),
        Some(rustix::io::Errno::NAMETOOLONG) => ("ENAMETOOLONG", "name too long"),
        Some(rustix::io::Errno::NOTEMPTY) => ("ENOTEMPTY", "directory not empty"),
        Some(rustix::io::Errno::INVAL) => ("EINVAL", "invalid argument"),
        Some(rustix::io::Errno::LOOP) => ("ELOOP", "too many symbolic links encountered"),
        _ => return None,
    };
    Some(format!("{code}: {words}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Measured with Node.js 24.
    #[test]
    fn a_text_is_quoted_as_node_does_it() {
        for (text, shown) in [
            ("a\0b", r"'a\x00b'"),
            ("a'b", r#""a'b""#),
            ("a'\"b", r#"`a'"b`"#),
            ("a'\"`b", r#"'a\'"`b'"#),
            ("\\\n\t\u{8}\u{b}\u{7f}\u{80}é", r"'\\\n\t\b\x0B\x7F\x80é'"),
        ] {
            assert_eq!(quoted(text), shown);
        }
        let long = quoted(&format!("{}{}", "😀".repeat(60), "a".repeat(100)));
        assert_eq!(long, format!("'{}{}...", "😀".repeat(60), "a".repeat(7)));
    }
}
