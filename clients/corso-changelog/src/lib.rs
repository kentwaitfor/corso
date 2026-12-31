//! Reads the notes about each release from a changelog.
//!
//! It relies on two things only: a `##` heading starts a release, and a `###` heading a section in
//! it. All else stays Markdown as it was written, so that nothing has to change here when the
//! changelog has something new.

use jiff::civil::Date;
use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Empty for a heading without a text.
    pub title: String,
    /// Markdown.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Without the link, brackets or "v" that may be around it.
    pub version: String,
    /// As it was written. Empty if the heading has none.
    pub date: String,
    /// Markdown before the first section. Empty if there is none.
    pub highlights: String,
    pub sections: Vec<Section>,
}

impl Release {
    /// When it came out, such as "September 8, 2026". What is not written as `2026-09-08` stays as
    /// it is.
    pub fn day(&self) -> String {
        let is_iso = self.date.len() == "2026-09-08".len();
        match self.date.parse::<Date>() {
            Ok(day) if is_iso => day.strftime("%B %-d, %Y").to_string(),
            _ => self.date.clone(),
        }
    }
}

struct Patterns {
    release: Regex,
    section: Regex,
    fence: Regex,
    /// The marks that a heading may end with.
    closing: Regex,
    link: Regex,
    dashed: Regex,
    bracketed_date: Regex,
}

impl Patterns {
    fn new() -> Self {
        let pattern = |text| Regex::new(text).expect("a pattern that is written here");
        Self {
            release: pattern(r"^ {0,3}##(?:[ \t]+(.*?))?[ \t]*$"),
            section: pattern(r"^ {0,3}###(?:[ \t]+(.*?))?[ \t]*$"),
            fence: pattern(r"^\s*(`{3,}|~{3,})"),
            closing: pattern(r"[ \t]+#+[ \t]*$"),
            link: pattern(r"\[([^\]]*)\]\([^)]*\)"),
            dashed: pattern(r"^(.*?)\s+[-–—]\s+(.+)$"),
            bracketed_date: pattern(r"^(.*?)\s*\((.+)\)$"),
        }
    }

    /// The version and the date in the heading of a release.
    fn split(&self, heading: &str) -> (String, String) {
        let plain = self.closing.replace(heading, "");
        let plain = self.link.replace_all(&plain, "$1");
        let plain = plain.trim();
        let dated = self.dashed.captures(plain);
        match dated.or_else(|| self.bracketed_date.captures(plain)) {
            Some(parts) => (version(&parts[1]), parts[2].trim().to_owned()),
            None => (version(plain), String::new()),
        }
    }
}

fn version(written: &str) -> String {
    let written = written.trim();
    let inside = written
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    let plain = inside.unwrap_or(written).trim();
    let number = plain
        .strip_prefix(['v', 'V'])
        .filter(|rest| rest.starts_with(|first: char| first.is_ascii_digit()));
    number.unwrap_or(plain).to_owned()
}

/// A release while it is read, by its lines.
struct Draft<'a> {
    version: String,
    date: String,
    highlights: Vec<&'a str>,
    sections: Vec<(String, Vec<&'a str>)>,
}

impl<'a> Draft<'a> {
    fn push(&mut self, line: &'a str) {
        let section = self.sections.last_mut().map(|(_, lines)| lines);
        section.unwrap_or(&mut self.highlights).push(line);
    }

    fn finish(self) -> Release {
        let sections = self.sections.into_iter().map(|(title, lines)| Section {
            title,
            body: joined(&lines),
        });
        Release {
            version: self.version,
            date: self.date,
            highlights: joined(&self.highlights),
            sections: sections.collect(),
        }
    }
}

/// Without the empty lines around them.
fn joined(lines: &[&str]) -> String {
    let is_text = |line: &&str| !line.trim().is_empty();
    let Some(first) = lines.iter().position(is_text) else {
        return String::new();
    };
    let last = lines.iter().rposition(is_text).unwrap_or(first);
    lines[first..=last].join("\n")
}

/// All releases of a changelog, in its order. What stands before the first is left out.
pub fn read(changelog: &str) -> Vec<Release> {
    let patterns = Patterns::new();
    let mut releases: Vec<Draft> = vec![];
    // What looks like a heading in a block of code is none.
    let mut fence: Option<&str> = None;
    for line in changelog.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(edge) = patterns.fence.captures(line).and_then(|found| found.get(1)) {
            let edge = edge.as_str();
            fence = match fence {
                None => Some(edge),
                Some(open) if edge[..1] == open[..1] && edge.len() >= open.len() => None,
                open => open,
            };
        }
        if fence.is_none() {
            let text = |pattern: &Regex| {
                let found = pattern.captures(line)?;
                Some(found.get(1).map_or("", |text| text.as_str()))
            };
            if let Some(heading) = text(&patterns.release) {
                let (version, date) = patterns.split(heading);
                releases.push(Draft {
                    version,
                    date,
                    highlights: vec![],
                    sections: vec![],
                });
                continue;
            }
            if let (Some(heading), Some(release)) = (text(&patterns.section), releases.last_mut()) {
                let title = patterns.closing.replace(heading, "");
                release.sections.push((title.trim().to_owned(), vec![]));
                continue;
            }
        }
        if let Some(release) = releases.last_mut() {
            release.push(line);
        }
    }
    releases.into_iter().map(Draft::finish).collect()
}
