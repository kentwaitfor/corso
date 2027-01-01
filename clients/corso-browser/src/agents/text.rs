//! JavaScript counts text in UTF-16 units, and the limits for agents count like that.

pub(super) fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first part of a text. A letter that does not fit as a whole is left out.
pub(super) fn first(text: &str, most: usize) -> &str {
    let mut units = 0;
    for (at, letter) in text.char_indices() {
        units += letter.len_utf16();
        if units > most {
            return &text[..at];
        }
    }
    text
}
