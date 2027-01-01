//! The AI providers of a daemon: how each is, and which of its models a person wants to see.

use std::collections::{BTreeMap, HashSet};

use crate::installation::{Answer, Found, Program, Stage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

/// Whether the provider answered when the daemon looked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Ready,
    /// The daemon is looking.
    Loading,
    /// Its program is not there.
    Unavailable,
    /// With what it said, if it said something.
    Failed(Option<String>),
}

/// A provider as its daemon tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub label: String,
    pub is_on: bool,
    pub status: Status,
    /// Those that can be chosen.
    pub models: Vec<Model>,
    /// When it last answered, as the daemon wrote it.
    pub answered: Option<String>,
    /// A page about it.
    pub docs: Option<String>,
}

/// The line below the name of a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Summary {
    /// Nobody knows yet. The line has its place.
    Pending,
    /// With the version of its program, if somebody knows it, and how many models it has.
    Ready {
        version: Option<String>,
        models: usize,
    },
    /// With the version that is there now.
    CanUpdate(Option<String>),
    /// With the version that it gets, if there is only one.
    Updating(Option<String>),
    /// With what it said, if it said something.
    Failing(Option<String>),
    NotInstalled,
    Off,
}

impl Summary {
    /// What is not installed has nothing to turn on.
    pub fn has_switch(&self) -> bool {
        *self != Self::NotInstalled
    }
}

/// Which models the page of a provider lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lists {
    /// Its own and those that a person added.
    All,
    /// Only those that a person added, because it does not run.
    Added,
    None,
}

impl Provider {
    /// An update comes first, because somebody has just started it. Then comes what keeps the
    /// provider from running.
    pub fn summary(&self, program: &Program) -> Summary {
        if program.is_updating() {
            let only = match program.newer_versions() {
                Some([only]) => Some(only.clone()),
                _ => None,
            };
            return Summary::Updating(only);
        }
        // Turning on what is not there would change nothing.
        if program.is_missing() {
            return Summary::NotInstalled;
        }
        if !self.is_on {
            return Summary::Off;
        }
        match &self.status {
            Status::Unavailable => return Summary::NotInstalled,
            Status::Failed(_) => return Summary::Failing(self.problem().map(Into::into)),
            Status::Ready | Status::Loading => {}
        }
        let last = program.updates.last().filter(|_| program.is_supported);
        if let Some(Stage::Failed(why)) = last.map(|last| &last.stage) {
            return Summary::Failing(said(why).map(Into::into));
        }
        // The last count stays while the daemon looks again.
        let has_none_yet = self.status == Status::Loading && self.models.is_empty();
        let is_waiting = program.is_supported && *program.installation() == Answer::Waiting;
        if has_none_yet || is_waiting {
            return Summary::Pending;
        }
        let version = match program.found() {
            Some(Found::Installed(version)) => version.clone(),
            _ => None,
        };
        if program.newer_versions().is_some() {
            return Summary::CanUpdate(version);
        }
        Summary::Ready {
            version,
            models: self.models.len(),
        }
    }

    /// What the provider said about its failure, if it said something.
    fn problem(&self) -> Option<&str> {
        let Status::Failed(Some(why)) = &self.status else {
            return None;
        };
        said(why)
    }

    /// What its page says first, if it is on and fails.
    pub fn failure(&self, program: &Program) -> Option<&str> {
        let is_there = !program.is_missing();
        let fails = self.is_on && is_there && matches!(self.status, Status::Failed(_));
        fails.then(|| self.problem().unwrap_or(UNKNOWN))
    }

    pub fn lists(&self, program: &Program) -> Lists {
        match &self.status {
            _ if !self.is_on || program.is_missing() => Lists::None,
            Status::Unavailable => Lists::None,
            Status::Failed(_) => Lists::Added,
            Status::Ready | Status::Loading => Lists::All,
        }
    }
}

fn said(why: &str) -> Option<&str> {
    Some(why.trim()).filter(|why| !why.is_empty())
}

/// Of a failure without a reason.
pub const UNKNOWN: &str = "Unknown error";

/// What a person chose about the models of one provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    /// Models that a person added.
    pub added: Vec<Model>,
    /// The IDs of those that come first where one is chosen. Without any, all are equal.
    pub shown: Vec<String>,
}

/// What a person chose about the providers of a daemon.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// By the ID of the provider.
    pub of: BTreeMap<String, Chosen>,
    /// Whether the daemon knows which models come first, as it does since 0.18.1.
    pub has_shown: bool,
}

/// What a person wants to be different about one provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderChange {
    Turn(bool),
    /// The whole list, in this order.
    Show(Vec<String>),
    AddModel(String),
    RemoveModel(String),
}

/// A model comes after those that are chosen already, or goes.
pub fn toggled(shown: &[String], id: &str) -> Vec<String> {
    let mut next: Vec<_> = shown.iter().filter(|own| *own != id).cloned().collect();
    if next.len() == shown.len() {
        next.push(id.to_owned());
    }
    next
}

/// First the chosen ones, in the order in which they were chosen. The others follow as they come.
pub fn shown_first<'a>(models: &'a [Model], shown: &[String]) -> Vec<&'a Model> {
    let find = |id: &String| models.iter().find(|model| model.id == *id);
    let mut all: Vec<_> = shown.iter().filter_map(find).collect();
    let known: HashSet<_> = all.iter().map(|model| &model.id).collect();
    let others = models.iter().filter(|model| !known.contains(&model.id));
    let others: Vec<_> = others.collect();
    all.extend(others);
    all
}

/// How many of the chosen ones the provider still has.
pub fn count_shown(models: &[Model], shown: &[String]) -> usize {
    let has = |id: &&String| models.iter().any(|model| model.id == **id);
    shown.iter().filter(has).count()
}

#[cfg(test)]
mod tests {
    //! The cases of Paseo's `row-summary.test.ts`, `detail-sections.test.ts` and
    //! `shown-models.test.ts` for what the port shows.

    use super::*;
    use crate::installation::{Installation, Newer, News, Update};

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            label: id.to_uppercase(),
            description: None,
        }
    }

    fn provider(is_on: bool, status: Status, models: &[&str]) -> Provider {
        Provider {
            id: "claude".into(),
            label: "Claude".into(),
            is_on,
            status,
            models: models.iter().map(|id| model(id)).collect(),
            answered: None,
            docs: None,
        }
    }

    #[test]
    fn a_line_says_how_a_provider_is() {
        let none = Program::default();
        let ready = |models| Summary::Ready {
            version: None,
            models,
        };
        let failed = |why: &str| Status::Failed(Some(why.into()));
        for (provider, summary, lists) in [
            (
                provider(true, Status::Ready, &["a", "b"]),
                ready(2),
                Lists::All,
            ),
            (
                provider(true, Status::Loading, &[]),
                Summary::Pending,
                Lists::All,
            ),
            (
                provider(true, Status::Loading, &["a"]),
                ready(1),
                Lists::All,
            ),
            (
                provider(true, Status::Unavailable, &[]),
                Summary::NotInstalled,
                Lists::None,
            ),
            (
                provider(false, Status::Unavailable, &[]),
                Summary::Off,
                Lists::None,
            ),
            (
                provider(true, failed(" No key \n"), &[]),
                Summary::Failing(Some("No key".into())),
                Lists::Added,
            ),
            (
                provider(true, failed("  "), &[]),
                Summary::Failing(None),
                Lists::Added,
            ),
        ] {
            let found = (provider.summary(&none), provider.lists(&none));
            assert_eq!(found, (summary, lists));
        }
    }

    #[test]
    fn only_a_provider_that_is_on_tells_a_failure() {
        let failed = || Status::Failed(None);
        let none = Program::default();
        assert_eq!(provider(true, failed(), &[]).failure(&none), Some(UNKNOWN));
        assert_eq!(provider(false, failed(), &[]).failure(&none), None);
        assert_eq!(
            provider(true, Status::Unavailable, &[]).failure(&none),
            None
        );
    }

    fn waiting() -> Program {
        let mut program = Program::default();
        program.is_supported = true;
        program
    }

    fn program(found: Option<Found>) -> Program {
        let mut program = waiting();
        program.set_installation(Ok(Some(Installation {
            found,
            ..Installation::default()
        })));
        program
    }

    fn installed() -> Program {
        program(Some(Found::Installed(Some("1.2".into()))))
    }

    fn newer(versions: &[&str]) -> Answer<Option<Newer>> {
        let versions = versions.iter().map(|version| (*version).into());
        Answer::Told(Some(Newer::yes(versions.collect(), None)))
    }

    #[test]
    fn a_line_says_which_version_there_is() {
        let own = provider(true, Status::Ready, &["a", "b"]);
        let version = Some("1.2".to_owned());
        let ready = Summary::Ready {
            version: version.clone(),
            models: 2,
        };
        assert_eq!(own.summary(&installed()), ready);
        let mut can = installed();
        can.newer = newer(&["1.3"]);
        assert_eq!(own.summary(&can), Summary::CanUpdate(version));
        can.is_starting = true;
        assert_eq!(own.summary(&can), Summary::Updating(Some("1.3".into())));
        can.newer = newer(&["1.3", "2.0"]);
        assert_eq!(own.summary(&can), Summary::Updating(None));
        // Nobody has looked yet.
        let waiting = waiting();
        assert_eq!(own.summary(&waiting), Summary::Pending);
        let off = provider(false, Status::Unavailable, &[]);
        assert_eq!(off.summary(&waiting), Summary::Off);
    }

    #[test]
    fn a_missing_program_is_no_failure() {
        let gone = program(Some(Found::NotInstalled));
        for own in [
            provider(false, Status::Unavailable, &[]),
            provider(true, Status::Failed(Some("No such file".into())), &[]),
        ] {
            assert_eq!(own.summary(&gone), Summary::NotInstalled);
            assert_eq!(own.failure(&gone), None);
            assert_eq!(own.lists(&gone), Lists::None);
        }
    }

    #[test]
    fn a_failed_update_shows_until_the_daemon_forgets_it() {
        let own = provider(true, Status::Ready, &["a"]);
        let mut program = installed();
        let failed = Update::new(
            "one".into(),
            Stage::Failed(" No room ".into()),
            vec![],
            false,
        );
        let _ = program.updates.hear(News::Now(Some(failed)));
        let failing = Summary::Failing(Some("No room".into()));
        assert_eq!(own.summary(&program), failing);
        let off = provider(false, Status::Unavailable, &[]);
        assert_eq!(off.summary(&program), Summary::Off);
        let _ = program.updates.hear(News::Gone("one".into()));
        assert_ne!(own.summary(&program), failing);
    }

    #[test]
    fn chosen_models_come_first() {
        let models = ["a", "b", "c"].map(model);
        let shown = toggled(&["c".into(), "gone".into()], "a");
        assert_eq!(shown, ["c", "gone", "a"]);
        let ids: Vec<_> = shown_first(&models, &shown)
            .into_iter()
            .map(|model| &*model.id)
            .collect();
        assert_eq!(ids, ["c", "a", "b"]);
        assert_eq!(count_shown(&models, &shown), 2);
        assert_eq!(toggled(&shown, "c"), ["gone", "a"]);
    }
}
