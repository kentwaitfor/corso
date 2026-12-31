//! Folders that the user already ran agents in, offered as projects to add.

use std::collections::{HashMap, HashSet};

use jiff::{SignedDuration, Timestamp};

/// Who worked in a folder this often and not longer ago than that most likely wants it.
const OFTEN: i64 = 3;
const RECENT: SignedDuration = SignedDuration::from_hours(30 * 24);

/// A folder in the history of one provider, or of several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub root: String,
    pub name: String,
    pub sessions: i64,
    /// A time as JavaScript writes it.
    pub last_used: String,
}

impl Suggestion {
    fn add(&mut self, other: &Self) {
        self.sessions += other.sessions;
        if other.last_used > self.last_used {
            self.last_used.clone_from(&other.last_used);
        }
    }

    /// `None` if the daemon sent something else.
    pub fn used_at(&self) -> Option<Timestamp> {
        self.last_used.parse().ok()
    }

    fn is_likely(&self, now: Timestamp) -> bool {
        let is_recent = |at| now.duration_since(at) <= RECENT;
        self.sessions >= OFTEN && self.used_at().is_some_and(is_recent)
    }
}

/// Why a folder was not added. The daemon does not always say it.
pub type Failure = Option<String>;

/// A suggestion as the user sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub suggestion: Suggestion,
    pub is_checked: bool,
    pub failure: Option<Failure>,
}

/// One provider, with its answer once it came.
type Asked = (String, Option<Vec<Suggestion>>);

/// What is offered while the setup is open. Each provider is asked separately, so that a slow one
/// holds up no other.
#[derive(Debug, Clone)]
pub struct Suggestions {
    /// `None` until the daemon told its providers.
    providers: Option<Vec<Asked>>,
    /// The projects that the daemon has.
    projects: HashSet<String>,
    /// What the user decided. It stays when another answer comes.
    choices: HashMap<String, bool>,
    failures: HashMap<String, Failure>,
    /// The folders that are being added.
    adding: Option<HashSet<String>>,
    began_at: Timestamp,
}

impl Suggestions {
    pub fn new(now: Timestamp) -> Self {
        Self {
            providers: None,
            projects: HashSet::new(),
            choices: HashMap::new(),
            failures: HashMap::new(),
            adding: None,
            began_at: now,
        }
    }

    /// Takes the providers that are turned on, and tells which of them are to be asked.
    pub fn set_providers(&mut self, now: Vec<String>) -> Vec<String> {
        let mut before = self.providers.take().unwrap_or_default();
        let mut new = vec![];
        let all = now.into_iter().map(|provider| {
            let known = before.iter().position(|(own, _)| *own == provider);
            known.map_or_else(
                || {
                    new.push(provider.clone());
                    (provider.clone(), None)
                },
                |place| before.swap_remove(place),
            )
        });
        self.providers = Some(all.collect());
        new
    }

    /// One that can't read its history answers with nothing.
    pub fn answer(&mut self, provider: &str, found: Vec<Suggestion>) {
        let mut all = self.providers.iter_mut().flatten();
        if let Some((_, answer)) = all.find(|(own, _)| own == provider) {
            *answer = Some(found);
        }
    }

    pub fn set_projects(&mut self, roots: impl IntoIterator<Item = String>) {
        self.projects = roots.into_iter().collect();
    }

    /// Whether more may come.
    pub fn is_reading(&self) -> bool {
        let all = self.providers.as_ref();
        all.is_none_or(|all| all.iter().any(|(_, answer)| answer.is_none()))
    }

    pub const fn is_adding(&self) -> bool {
        self.adding.is_some()
    }

    /// One for each folder that is no project yet, the last used first.
    pub fn offers(&self) -> Vec<Offer> {
        let mut all: Vec<Suggestion> = vec![];
        let answers = self.providers.iter().flatten();
        for found in answers.filter_map(|(_, answer)| answer.as_ref()).flatten() {
            if self.projects.contains(&found.root) {
                continue;
            }
            match all.iter_mut().find(|own| own.root == found.root) {
                Some(own) => own.add(found),
                None => all.push(found.clone()),
            }
        }
        all.sort_by(|a, b| b.last_used.cmp(&a.last_used));
        let offer = |suggestion: Suggestion| Offer {
            is_checked: self.is_checked(&suggestion),
            failure: self.failures.get(&suggestion.root).cloned(),
            suggestion,
        };
        all.into_iter().map(offer).collect()
    }

    fn is_checked(&self, suggestion: &Suggestion) -> bool {
        let chosen = self.choices.get(&suggestion.root).copied();
        chosen.unwrap_or_else(|| suggestion.is_likely(self.began_at))
    }

    /// The folders that the user wants, in the order that is seen.
    pub fn checked(&self) -> Vec<String> {
        let checked = self.offers().into_iter().filter(|offer| offer.is_checked);
        checked.map(|offer| offer.suggestion.root).collect()
    }

    /// Nothing changes while folders are being added.
    pub fn turn(&mut self, root: &str) {
        if self.is_adding() {
            return;
        }
        let offers = self.offers();
        if let Some(offer) = offers.iter().find(|own| own.suggestion.root == root) {
            self.choices.insert(root.to_owned(), !offer.is_checked);
        }
    }

    /// The folders to add now, one after the other. [`Self::added`] hears how that went.
    pub fn add(&mut self) -> Vec<String> {
        let checked = self.checked();
        self.adding = Some(checked.iter().cloned().collect());
        checked
    }

    /// Takes the folders that could not be added. True if the user can go on: nothing failed, and
    /// no answer brought another checked folder meanwhile.
    pub fn added(&mut self, failures: HashMap<String, Failure>) -> bool {
        let tried = self.adding.take().unwrap_or_default();
        let has_more = self.checked().iter().any(|root| !tried.contains(root));
        self.failures = failures;
        self.failures.is_empty() && !has_more
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(root: &str, sessions: i64, last_used: &str) -> Suggestion {
        Suggestion {
            root: root.into(),
            name: root.trim_start_matches('/').into(),
            sessions,
            last_used: format!("{last_used}T00:00:00.000Z"),
        }
    }

    fn roots(suggestions: &Suggestions) -> Vec<(String, bool)> {
        let offers = suggestions.offers().into_iter();
        offers
            .map(|offer| (offer.suggestion.root, offer.is_checked))
            .collect()
    }

    fn suggestions(providers: &[&str]) -> Suggestions {
        let mut own = Suggestions::new("2026-07-01T00:00:00Z".parse().unwrap());
        let all: Vec<_> = providers.iter().map(ToString::to_string).collect();
        assert_eq!(own.set_providers(all.clone()), all);
        own
    }

    #[test]
    fn answers_of_several_providers_become_one_row_for_each_folder() {
        let mut own = suggestions(&["claude", "codex"]);
        own.answer(
            "claude",
            vec![found("/a", 2, "2026-06-20"), found("/b", 9, "2026-06-25")],
        );
        assert!(own.is_reading());
        assert_eq!(roots(&own), [("/b".into(), true), ("/a".into(), false)]);
        own.answer("codex", vec![found("/a", 1, "2026-06-30")]);
        assert!(!own.is_reading());
        assert_eq!(roots(&own), [("/a".into(), true), ("/b".into(), true)]);
        assert_eq!(own.offers()[0].suggestion.sessions, 3);
        own.set_projects(["/a".into()]);
        assert_eq!(roots(&own), [("/b".into(), true)]);
    }

    #[test]
    fn only_folders_used_often_and_recently_are_checked_at_first() {
        let mut own = suggestions(&["claude"]);
        let mut broken = found("/broken", 9, "2026-06-30");
        broken.last_used = "yesterday".into();
        own.answer(
            "claude",
            vec![
                found("/last-day", 3, "2026-06-01"),
                found("/too-old", 9, "2026-05-31"),
                found("/too-few", 2, "2026-06-30"),
                broken,
            ],
        );
        assert_eq!(own.checked(), ["/last-day"]);
    }

    #[test]
    fn a_choice_stays_when_another_answer_comes() {
        let mut own = suggestions(&["claude", "codex"]);
        own.answer("claude", vec![found("/a", 3, "2026-06-20")]);
        own.turn("/a");
        own.answer("codex", vec![found("/a", 5, "2026-06-21")]);
        assert_eq!(roots(&own), [("/a".into(), false)]);
        own.turn("/a");
        assert_eq!(own.checked(), ["/a"]);
    }

    #[test]
    fn a_provider_is_asked_once_and_keeps_its_answer() {
        let mut own = suggestions(&["claude"]);
        own.answer("claude", vec![found("/a", 3, "2026-06-20")]);
        let now = vec!["codex".into(), "claude".into()];
        assert_eq!(own.set_providers(now), ["codex"]);
        assert_eq!(own.checked(), ["/a"]);
        assert!(own.is_reading());
        assert!(own.set_providers(vec!["claude".into()]).is_empty());
        assert!(!own.is_reading());
    }

    #[test]
    fn the_user_goes_on_only_if_all_were_added_and_nothing_new_came() {
        let mut own = suggestions(&["claude", "codex"]);
        own.answer(
            "claude",
            vec![found("/a", 3, "2026-06-20"), found("/b", 3, "2026-06-21")],
        );
        assert_eq!(own.add(), ["/b", "/a"]);
        own.turn("/a");
        assert_eq!(own.checked().len(), 2);
        own.set_projects(["/b".into()]);
        let why = Some("no such folder".to_owned());
        assert!(!own.added([("/a".to_owned(), why.clone())].into()));
        assert_eq!(own.offers()[0].failure, Some(why));

        assert_eq!(own.add(), ["/a"]);
        own.answer("codex", vec![found("/c", 3, "2026-06-20")]);
        own.set_projects(["/a".into(), "/b".into()]);
        assert!(!own.added(HashMap::new()));
        assert_eq!(own.add(), ["/c"]);
        assert!(own.added(HashMap::new()));
    }
}
