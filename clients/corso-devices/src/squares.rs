//! The code for a phone to scan.
//!
//! The daemon draws it for a terminal, with two rows of squares in each line of text. Reading them
//! back needs no second program that knows how to make such codes.

/// The smallest code there is.
const LEAST: usize = 21;

/// The squares of a QR code, without the light room around it.
#[derive(Clone, PartialEq, Eq)]
pub struct Squares {
    width: usize,
    /// Row by row.
    dark: Vec<bool>,
}

impl std::fmt::Debug for Squares {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Whoever has the squares has the link.
        write!(f, "Squares({}, hidden)", self.width)
    }
}

impl Squares {
    /// `None` if the text is no code.
    pub fn read(drawn: &str) -> Option<Self> {
        let mut rows: Vec<Vec<bool>> = vec![];
        for line in drawn.lines() {
            let letters = without_colors(line);
            let both = letters.chars().map(|letter| {
                Some(match letter {
                    '█' => (true, true),
                    '▀' => (true, false),
                    '▄' => (false, true),
                    ' ' => (false, false),
                    _ => return None,
                })
            });
            let both: Vec<_> = both.collect::<Option<_>>()?;
            rows.push(both.iter().map(|(upper, _)| *upper).collect());
            rows.push(both.iter().map(|(_, lower)| *lower).collect());
        }
        let has_dark = |row: &Vec<bool>| row.contains(&true);
        let top = rows.iter().position(has_dark)?;
        let bottom = rows.iter().rposition(has_dark)?;
        let rows = &rows[top..=bottom];
        let left = rows.iter().filter_map(|row| row.iter().position(|it| *it));
        let left = left.min()?;
        let width = rows.len();
        // Every code has a width of 21 and four more for each larger one.
        if width < LEAST || !(width - LEAST).is_multiple_of(4) {
            return None;
        }
        let mut dark = Vec::with_capacity(width * width);
        for row in rows {
            // Light squares at the end may be missing.
            let own = row.iter().skip(left).copied();
            if own.clone().skip(width).any(|it| it) {
                return None;
            }
            dark.extend(own.chain(std::iter::repeat(false)).take(width));
        }
        Some(Self { width, dark })
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    /// The dark squares, as lines from left to right: row, first column and length.
    pub fn lines(&self) -> impl Iterator<Item = (usize, usize, usize)> {
        let rows = self.dark.chunks(self.width).enumerate();
        rows.flat_map(|(row, squares)| {
            let mut at = 0;
            std::iter::from_fn(move || {
                let first = at + squares[at..].iter().position(|dark| *dark)?;
                let length = squares[first..].iter().take_while(|dark| **dark).count();
                at = first + length;
                Some((row, first, length))
            })
        })
    }
}

/// Leaves out what sets the colors of a terminal.
fn without_colors(line: &str) -> String {
    let mut parts = line.split("\x1b[");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |text, part| {
        text + part.split_once('m').map_or(part, |(_, rest)| rest)
    })
}
