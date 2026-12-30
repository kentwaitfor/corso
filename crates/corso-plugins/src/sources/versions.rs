//! Which version of an npm package is newer, by the rules of npm.

use std::cmp::Ordering;

/// A part of what comes after the `-` in `1.0.0-beta.2`. Numbers come before words.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    main: [u64; 3],
    early: Vec<Part>,
}

impl Version {
    pub fn read(text: &str) -> Result<Self, String> {
        Self::parse(text.trim()).ok_or_else(|| format!("Invalid Version: {text}"))
    }

    fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let (text, build) = match text.split_once('+') {
            Some((text, build)) => (text, Some(build)),
            None => (text, None),
        };
        let is_word = |part: &str| {
            let is_fine = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
            !part.is_empty() && part.bytes().all(is_fine)
        };
        if build.is_some_and(|build| !build.split('.').all(is_word)) {
            return None;
        }
        let (main, early) = match text.split_once('-') {
            Some((main, early)) => (main, early.split('.').collect()),
            None => (text, vec![]),
        };
        let numbers: Option<Vec<_>> = main.split('.').map(number).collect();
        let part = |part: &str| match part.bytes().all(|byte| byte.is_ascii_digit()) {
            true => number(part).map(Part::Number),
            false => Some(Part::Word(part.into())),
        };
        let early = early.into_iter();
        let early: Option<Vec<_>> = early.map(|it| part(it).filter(|_| is_word(it))).collect();
        Some(Self {
            main: numbers?.try_into().ok()?,
            early: early?,
        })
    }
}

fn number(text: &str) -> Option<u64> {
    let is_plain = text.bytes().all(|byte| byte.is_ascii_digit());
    let is_plain = is_plain && (text == "0" || !text.starts_with('0'));
    text.parse().ok().filter(|_| is_plain)
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        // One without anything after it is the finished one.
        let is_done = |version: &Self| version.early.is_empty();
        let main = self.main.cmp(&other.main);
        let done = is_done(self).cmp(&is_done(other));
        main.then(done).then_with(|| self.early.cmp(&other.early))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_ordered_as_npm_does() {
        let ordered = [
            "0.9.10",
            "1.0.0-1",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "v1.0.0",
            "1.0.1",
            "1.10.0",
        ];
        let ordered = ordered.map(|text| Version::read(text).unwrap());
        assert!(ordered.is_sorted_by(|one, next| one < next));
        assert_eq!(Version::read("1.0.0+a"), Version::read("1.0.0+b"));
    }

    #[test]
    fn other_texts_are_no_versions() {
        for text in [
            "",
            "1",
            "1.0",
            "1.0.0.0",
            "01.0.0",
            "1.0.0-",
            "1.0.0-a..b",
            "1.0.0-01",
            "1.0.0+",
            "latest",
            "+1.0.0",
        ] {
            assert!(Version::read(text).is_err(), "{text}");
        }
    }
}
