//! The program of an AI provider on the machine of a daemon: which version is there, whether there
//! is a newer one, and how far its own updater is.

use std::collections::VecDeque;

/// Whether the program is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// With its version, if it tells one.
    Installed(Option<String>),
    NotInstalled,
    /// Nobody could look. With the reason.
    Failed(String),
}

/// What a daemon knows about the program of a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installation {
    /// `None` if the provider can't be asked.
    pub found: Option<Found>,
    /// A page that tells how to install it.
    pub install_page: Option<String>,
    /// A page that tells how to update it.
    pub update_page: Option<String>,
    /// Whether the daemon can start its updater.
    pub can_update: bool,
}

impl Installation {
    pub const fn is_installed(&self) -> bool {
        matches!(self.found, Some(Found::Installed(_)))
    }

    /// Whether there is anything to say about it.
    pub const fn says_something(&self) -> bool {
        self.found.is_some() || self.install_page.is_some()
    }
}

/// What the provider said when it was asked for a newer version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Newer {
    /// It has the newest.
    No,
    Yes {
        /// As the provider writes them, each once.
        versions: Vec<String>,
        message: Option<String>,
    },
    /// Nobody can tell. This never counts as the newest.
    Unknown(Option<String>),
}

impl Newer {
    pub fn yes(versions: Vec<String>, message: Option<String>) -> Self {
        let mut once: Vec<String> = vec![];
        for version in versions {
            if !once.contains(&version) {
                once.push(version);
            }
        }
        Self::Yes {
            versions: once,
            message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    Running,
    /// With what the updater said at the end, if it said something.
    Done(Option<String>),
    Failed(String),
}

/// So many characters of what an updater writes are kept, as the daemon does. Paseo counts them in
/// UTF-16.
const MOST: usize = 64 * 1024;

/// One run of the updater of a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub id: String,
    pub stage: Stage,
    /// What it wrote, in the pieces in which it came.
    output: VecDeque<String>,
    /// The start of the output is gone.
    pub is_cut: bool,
}

impl Update {
    pub fn new(id: String, stage: Stage, output: Vec<String>, is_cut: bool) -> Self {
        Self {
            id,
            stage,
            output: output.into(),
            is_cut,
        }
    }

    pub fn output(&self) -> String {
        self.output.iter().map(String::as_str).collect()
    }

    pub fn is_running(&self) -> bool {
        self.stage == Stage::Running
    }

    fn cut(&mut self, most: usize) {
        let mut length: usize = self.output.iter().map(|text| length(text)).sum();
        while length > most && self.output.len() > 1 {
            length -= self
                .output
                .pop_front()
                .map_or(0, |text| self::length(&text));
            self.is_cut = true;
        }
        if let Some(last) = self.output.back_mut()
            && self::length(last) > most
        {
            *last = end_of(last, most).to_owned();
            self.is_cut = true;
        }
    }
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The last so many characters. One that would be cut in half is left out.
fn end_of(text: &str, most: usize) -> &str {
    let mut left = most;
    let mut start = text.len();
    for (at, letter) in text.char_indices().rev() {
        let Some(rest) = left.checked_sub(letter.len_utf16()) else {
            break;
        };
        (left, start) = (rest, at);
    }
    &text[start..]
}

/// What a daemon tells about the updates of a provider, to all who look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// All that there is. It comes first, and again after each lost connection.
    Now(Option<Update>),
    /// An update went on. It has only the output that is new.
    More(Update),
    /// The update with this ID is forgotten.
    Gone(String),
}

/// The last update of a provider since its daemon started, as one who looks knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Updates {
    last: Option<Update>,
    /// The one that was seen running.
    running: Option<String>,
}

impl Updates {
    pub const fn last(&self) -> Option<&Update> {
        self.last.as_ref()
    }

    pub fn is_running(&self) -> bool {
        self.last.as_ref().is_some_and(Update::is_running)
    }

    /// True if an update that was seen running has worked, so that there is another version now.
    #[must_use]
    pub fn hear(&mut self, news: News) -> bool {
        match news {
            News::Now(update) => self.last = update,
            News::More(more) => {
                let before = self.last.take().filter(|last| last.id == more.id);
                let mut next = match before {
                    Some(mut before) => {
                        before.stage = more.stage;
                        before.output.extend(more.output);
                        before
                    }
                    None => more,
                };
                next.cut(MOST);
                self.last = Some(next);
            }
            News::Gone(id) => {
                self.last.take_if(|last| last.id == id);
                return false;
            }
        }
        let Some(last) = &self.last else {
            return false;
        };
        if last.is_running() {
            self.running = Some(last.id.clone());
            return false;
        }
        let was_running = self.running.take_if(|id| *id == last.id).is_some();
        was_running && matches!(last.stage, Stage::Done(_))
    }

    /// The daemon started this one for us. News about it may have come before the answer.
    pub fn started(&mut self, update: Update) {
        if self.last.as_ref().is_none_or(|last| last.id != update.id) {
            self.last = Some(update);
        }
    }
}

/// What was asked of a daemon.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Answer<T> {
    #[default]
    Waiting,
    Told(T),
    /// With the reason.
    Failed(String),
}

impl<T> Answer<T> {
    pub const fn told(&self) -> Option<&T> {
        match self {
            Self::Told(told) => Some(told),
            Self::Waiting | Self::Failed(_) => None,
        }
    }
}

impl<T> From<Result<T, String>> for Answer<T> {
    fn from(told: Result<T, String>) -> Self {
        told.map_or_else(Self::Failed, Self::Told)
    }
}

/// All that a person can see about the program of a provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Program {
    /// Whether the daemon knows anything about programs. Without it the rest means nothing.
    pub is_supported: bool,
    installation: Answer<Option<Installation>>,
    /// It was there when somebody could look the last time.
    was_there: bool,
    /// `None` if the provider can't be asked for a newer one.
    pub newer: Answer<Option<Newer>>,
    pub updates: Updates,
    /// The daemon was asked to start an update, and has not answered.
    pub is_starting: bool,
    /// Why it did not start one.
    pub problem: Option<String>,
}

impl Program {
    pub const fn installation(&self) -> &Answer<Option<Installation>> {
        &self.installation
    }

    pub fn set_installation(&mut self, told: Result<Option<Installation>, String>) {
        if let Ok(told) = &told {
            self.was_there = told.as_ref().is_some_and(Installation::is_installed);
        }
        self.installation = told.into();
    }

    /// Whether it makes sense to ask for a newer version.
    pub const fn was_there(&self) -> bool {
        self.was_there
    }

    pub fn known(&self) -> Option<&Installation> {
        self.installation.told()?.as_ref()
    }

    pub fn found(&self) -> Option<&Found> {
        let known = self.known().filter(|_| self.is_supported);
        known?.found.as_ref()
    }

    pub fn is_missing(&self) -> bool {
        self.found() == Some(&Found::NotInstalled)
    }

    pub fn is_updating(&self) -> bool {
        self.is_supported && (self.is_starting || self.updates.is_running())
    }

    /// The versions that it could get, if there are any.
    pub fn newer_versions(&self) -> Option<&[String]> {
        match self.newer.told() {
            Some(Some(Newer::Yes { versions, .. })) if self.is_supported && self.was_there => {
                Some(versions)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Among them the cases of Paseo's `provider-update-progress.test.ts`.

    use super::*;

    fn update(id: &str, stage: Stage, output: &[&str]) -> Update {
        let output = output.iter().map(|text| (*text).into()).collect();
        Update::new(id.into(), stage, output, false)
    }

    fn running(id: &str, output: &[&str]) -> Update {
        update(id, Stage::Running, output)
    }

    #[test]
    fn output_adds_up_and_another_update_starts_empty() {
        let mut updates = Updates::default();
        assert!(!updates.hear(News::Now(Some(running("one", &["a"])))));
        assert!(!updates.hear(News::More(running("one", &["b", "c"]))));
        assert_eq!(updates.last().unwrap().output(), "abc");
        assert!(!updates.hear(News::More(running("two", &["d"]))));
        assert_eq!(updates.last().unwrap().output(), "d");
        assert!(!updates.hear(News::Gone("one".into())));
        assert!(updates.is_running());
        assert!(!updates.hear(News::Gone("two".into())));
        assert_eq!(updates.last(), None);
    }

    #[test]
    fn the_oldest_output_goes_first() {
        let mut one = running("one", &["abc", "def", "gh"]);
        one.cut(5);
        assert_eq!((one.output().as_str(), one.is_cut), ("defgh", true));
        let mut one = running("one", &["abc", "defghi"]);
        one.cut(4);
        assert_eq!((one.output().as_str(), one.is_cut), ("fghi", true));
        let mut one = running("one", &["ab", "cd"]);
        one.cut(4);
        assert_eq!((one.output().as_str(), one.is_cut), ("abcd", false));
        // This one counts as two.
        let mut one = running("one", &["a🦀b"]);
        one.cut(2);
        assert_eq!(one.output(), "b");
    }

    #[test]
    fn only_an_update_that_was_seen_running_brings_another_version() {
        let done = |id| update(id, Stage::Done(None), &[]);
        let mut updates = Updates::default();
        // It ended before anybody looked.
        assert!(!updates.hear(News::Now(Some(done("old")))));
        assert!(!updates.hear(News::More(running("one", &[]))));
        assert!(updates.hear(News::More(done("one"))));
        assert!(!updates.hear(News::More(done("one"))));
        // Its end was missed while there was no connection.
        assert!(!updates.hear(News::More(running("two", &[]))));
        assert!(updates.hear(News::Now(Some(done("two")))));
        assert!(!updates.hear(News::More(running("three", &[]))));
        let failed = update("three", Stage::Failed("No room".into()), &[]);
        assert!(!updates.hear(News::More(failed)));
    }

    #[test]
    fn the_answer_to_a_start_takes_nothing_back() {
        let mut updates = Updates::default();
        updates.started(running("one", &[]));
        assert!(updates.is_running());
        assert!(!updates.hear(News::More(running("one", &["a"]))));
        updates.started(running("one", &[]));
        assert_eq!(updates.last().unwrap().output(), "a");
    }

    #[test]
    fn a_version_is_named_once() {
        let versions = ["2", "3", "2"].map(Into::into).into();
        let Newer::Yes { versions, .. } = Newer::yes(versions, None) else {
            unreachable!()
        };
        assert_eq!(versions, ["2", "3"]);
    }
}
