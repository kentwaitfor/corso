//! The last lines that each plugin printed, with those that the daemon adds.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::process::Stream;
use crate::sessions::PluginId;

/// As in Paseo.
const MOST_LINES: usize = 500;
const MOST_BYTES: usize = 256 * 1024;
const LONGEST_LINE: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Counts from 1, also over lines that are gone.
    pub number: u64,
    pub at: jiff::Timestamp,
    pub stream: Stream,
    pub text: String,
}

#[derive(Debug, Default)]
struct Tail {
    lines: VecDeque<Line>,
    bytes: usize,
    count: u64,
}

#[derive(Debug, Default)]
pub struct LogTails(Mutex<HashMap<PluginId, Tail>>);

impl LogTails {
    fn lock(&self) -> MutexGuard<'_, HashMap<PluginId, Tail>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, plugin: &PluginId, stream: Stream, text: &[u8]) {
        let text = &text[..text.len().min(LONGEST_LINE)];
        let text = String::from_utf8_lossy(text).into_owned();
        let mut all = self.lock();
        let tail = all.entry(plugin.clone()).or_default();
        tail.count += 1;
        let line = Line {
            number: tail.count,
            at: jiff::Timestamp::now(),
            stream,
            text,
        };
        tracing::info!(
            pluginId = %plugin,
            sequence = line.number,
            stream = stream.name(),
            message = line.text,
            "Plugin output"
        );
        tail.bytes += line.text.len();
        tail.lines.push_back(line);
        while (tail.lines.len() > MOST_LINES || tail.bytes > MOST_BYTES)
            && let Some(gone) = tail.lines.pop_front()
        {
            tail.bytes -= gone.text.len();
        }
    }

    /// Oldest first.
    pub fn of(&self, plugin: &PluginId) -> Vec<Line> {
        let all = self.lock();
        let tail = all.get(plugin);
        tail.map_or_else(Vec::new, |tail| tail.lines.iter().cloned().collect())
    }

    pub fn forget(&self, plugin: &PluginId) {
        self.lock().remove(plugin);
    }
}

/// Makes lines of what one run of a plugin prints.
#[derive(Debug, Default)]
pub struct Lines {
    stdout: Unfinished,
    stderr: Unfinished,
    count: u64,
}

#[derive(Debug, Default)]
struct Unfinished {
    text: Vec<u8>,
    is_too_long: bool,
    /// When something was added last, compared with the other stream.
    touched: u64,
}

impl Unfinished {
    fn add(&mut self, text: &[u8]) {
        let room = LONGEST_LINE - self.text.len();
        self.is_too_long |= text.len() > room;
        self.text.extend_from_slice(&text[..text.len().min(room)]);
    }

    fn finish(&mut self) -> Vec<u8> {
        let Self {
            mut text,
            is_too_long,
            ..
        } = std::mem::take(self);
        if !is_too_long && text.last() == Some(&b'\r') {
            text.pop();
        }
        text
    }
}

impl Lines {
    /// Gives each line that this ends.
    pub fn take(&mut self, stream: Stream, text: &[u8], mut line: impl FnMut(&[u8])) {
        self.count += 1;
        let unfinished = match stream {
            Stream::Stdout => &mut self.stdout,
            Stream::Stderr => &mut self.stderr,
        };
        for piece in text.split_inclusive(|byte| *byte == b'\n') {
            let (piece, is_whole) = match piece.strip_suffix(b"\n") {
                Some(piece) => (piece, true),
                None => (piece, false),
            };
            unfinished.add(piece);
            if is_whole {
                line(&unfinished.finish());
            } else {
                unfinished.touched = self.count;
            }
        }
    }

    /// Gives what is left when the plugin has ended, in the order in which it came.
    pub fn end(&mut self) -> Vec<(Stream, Vec<u8>)> {
        let mut left = [
            (Stream::Stdout, std::mem::take(&mut self.stdout)),
            (Stream::Stderr, std::mem::take(&mut self.stderr)),
        ];
        left.sort_by_key(|(_, unfinished)| unfinished.touched);
        let left = left.into_iter().filter(|(_, it)| !it.text.is_empty());
        left.map(|(stream, mut it)| (stream, it.finish())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_plugin_prints_becomes_lines() {
        let mut lines = Lines::default();
        let mut seen = vec![];
        lines.take(Stream::Stdout, b"one\r\ntw", |line| {
            seen.push(line.to_vec())
        });
        lines.take(Stream::Stderr, b"other", |line| seen.push(line.to_vec()));
        lines.take(Stream::Stdout, b"o\n\nthree", |line| {
            seen.push(line.to_vec());
        });
        assert_eq!(seen, [&b"one"[..], b"two", b""]);
        let left = [
            (Stream::Stderr, b"other".to_vec()),
            (Stream::Stdout, b"three".to_vec()),
        ];
        assert_eq!(lines.end(), left);
        assert_eq!(lines.end(), []);
    }

    #[test]
    fn a_line_that_is_too_long_is_cut() {
        let mut lines = Lines::default();
        let long = [vec![b'a'; LONGEST_LINE + 5], b"\nb\n".to_vec()].concat();
        let mut seen = vec![];
        lines.take(Stream::Stdout, &long, |line| seen.push(line.len()));
        assert_eq!(seen, [LONGEST_LINE, 1]);
    }

    #[test]
    fn only_the_last_lines_are_kept() {
        let (tails, plugin) = (LogTails::default(), PluginId::new("p"));
        for _ in 0..MOST_LINES + 3 {
            tails.add(&plugin, Stream::Stdout, b"a");
        }
        let kept = tails.of(&plugin);
        assert_eq!((kept.len(), kept[0].number), (MOST_LINES, 4));
        for _ in 0..17 {
            tails.add(&plugin, Stream::Stderr, &[b'a'; LONGEST_LINE + 1]);
        }
        assert_eq!(tails.of(&plugin).len(), 16);
        tails.forget(&plugin);
        assert_eq!(tails.of(&plugin), []);
    }
}
