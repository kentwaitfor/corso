//! How far lines are indented in the languages that are read line by line.

use super::{CHUNK, Line, MAX_LINE, Mode, Stuck, read_line};

/// So much is read again at most to indent a line. The original gives up on a line that needs more.
const FARTHEST: usize = 10_000;

/// Indents one line after the other, each after the ones before it, as these are by then.
pub trait Indent {
    /// How many columns the line is indented that starts at a place, or that a break there would start. `after` is
    /// what comes then in this line, without the spaces before it. `None` leaves the line as it is.
    fn columns(&mut self, place: usize, after: &str) -> Option<usize>;
}

pub struct Indenter<'a, M> {
    code: &'a [u16],
    mode: M,
    /// Up to here it was read before any line changed, and a letter more, as in the original.
    known: usize,
    /// What is not read yet.
    next: usize,
    /// The first line that was asked about since it started to read there.
    since: Option<usize>,
    /// The lines that are indented anew, and how far.
    changed: Vec<(usize, usize)>,
}

impl<'a, M: Mode> Indenter<'a, M> {
    pub fn new(code: &'a [u16]) -> Self {
        Self {
            code,
            mode: M::default(),
            known: 0,
            next: 0,
            since: None,
            changed: Vec::new(),
        }
    }

    fn line_end(&self, start: usize) -> usize {
        let rest = self.code[start..].iter();
        let length = rest.take_while(|unit| **unit != u16::from(b'\n')).count();
        start + length
    }

    /// Where the last chunk before a place ends. The original keeps what it knew there.
    fn last_chunk(&self, place: usize) -> Option<usize> {
        let (mut start, mut at, mut last) = (0, 0, None);
        while at < self.code.len() {
            at = (self.line_end(at) + 1).min(self.code.len());
            if at > place {
                break;
            }
            if at >= start + CHUNK || at == self.code.len() {
                (start, last) = (at, Some(at));
            }
        }
        last
    }

    /// Reads the code before a place as it is, up to the end of a chunk.
    fn start(&mut self, place: usize) -> Result<(), Stuck> {
        self.mode = M::default();
        self.since = None;
        let chunk = self.last_chunk(place);
        let mut at = 0;
        while at < chunk.unwrap_or(0) {
            let end = self.line_end(at);
            let mut line = Line::new(&self.code[at..end]);
            read_line(&mut self.mode, &mut line, end - at, MAX_LINE, |_, _| {})?;
            at = end + 1;
        }
        self.known = chunk.map_or(0, |chunk| chunk + 1);
        self.next = self.known;
        Ok(())
    }

    fn read_to(&mut self, place: usize) -> Result<(), Stuck> {
        while self.next < place {
            let mut before = self.code[..self.next].iter();
            let start = before.rposition(|unit| *unit == u16::from(b'\n'));
            let start = start.map_or(0, |feed| feed + 1);
            let end = self.line_end(start);
            let mut line = Line::new(&self.code[start..end]);
            let changed = self.changed.binary_search_by_key(&start, |(line, _)| *line);
            line.indented = changed.ok().map(|at| self.changed[at].1);
            let until = place.min(end) - start;
            read_line(&mut self.mode, &mut line, until, usize::MAX, |_, _| {})?;
            self.next = end + 1;
        }
        Ok(())
    }
}

impl<M: Mode> Indent for Indenter<'_, M> {
    fn columns(&mut self, place: usize, after: &str) -> Option<usize> {
        if self.since.is_none_or(|since| since + FARTHEST < place) {
            self.start(place).ok()?;
        }
        if self.known + FARTHEST < place {
            return None;
        }
        if self.read_to(place).is_err() {
            self.since = None;
            return None;
        }
        self.since.get_or_insert(place);
        let columns = self.mode.indent(after)?;
        if let Ok(columns) = usize::try_from(columns) {
            // A line with only spaces loses them.
            let columns = if after.is_empty() { 0 } else { columns };
            self.changed.push((place, columns));
        }
        Some(columns.max(0).unsigned_abs())
    }
}
