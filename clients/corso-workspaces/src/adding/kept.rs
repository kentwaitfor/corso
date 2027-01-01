//! What daemons found lately, so that the same search does not have to wait again.

use std::time::Duration;

use web_time::Instant;

use super::search::{Answer, Question};

/// For this long nothing else is expected.
const FRESH: Duration = Duration::from_secs(15);
/// For this long an answer still stands until there is a new one.
const USEFUL: Duration = Duration::from_mins(5);

#[derive(Debug, Clone)]
struct Kept<T> {
    question: Question,
    answer: Answer<T>,
    since: Instant,
}

/// The answers of the last minutes, whatever was opened and closed since then.
#[derive(Debug, Clone)]
pub struct KeptAnswers<T>(Vec<Kept<T>>);

impl<T> Default for KeptAnswers<T> {
    fn default() -> Self {
        Self(vec![])
    }
}

/// What is known without the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalled<T> {
    pub answer: Option<Answer<T>>,
    /// Whether the daemon has to be asked too.
    pub is_old: bool,
}

impl<T: Clone> KeptAnswers<T> {
    pub fn recall(&mut self, question: &Question, now: Instant) -> Recalled<T> {
        let age = |kept: &Kept<T>| now.saturating_duration_since(kept.since);
        self.0.retain(|kept| age(kept) < USEFUL);
        let kept = self.0.iter().find(|kept| kept.question == *question);
        Recalled {
            answer: kept.map(|kept| kept.answer.clone()),
            is_old: kept.is_none_or(|kept| age(kept) >= FRESH),
        }
    }

    /// A search that failed leaves what was found before.
    pub fn keep(&mut self, question: &Question, answer: &Answer<T>, now: Instant) {
        if matches!(answer, Answer::Failed) {
            return;
        }
        self.0.retain(|kept| kept.question != *question);
        self.0.push(Kept {
            question: question.clone(),
            answer: answer.clone(),
            since: now,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::HostId;

    fn question(host: &str) -> Question {
        Question {
            host: HostId(host.into()),
            text: "alpha".into(),
        }
    }

    fn found(path: &str) -> Answer<String> {
        Answer::Found(vec![path.into()], None)
    }

    #[test]
    fn an_answer_is_enough_for_a_while_and_then_only_until_the_next() {
        let (mut kept, start) = (KeptAnswers::default(), Instant::now());
        let own = question("a");
        kept.keep(&own, &found("/alpha"), start);
        for (seconds, is_known, is_old) in [(14, true, false), (15, true, true), (300, false, true)]
        {
            let recalled = kept.recall(&own, start + Duration::from_secs(seconds));
            assert_eq!(recalled.answer.is_some(), is_known, "{seconds}");
            assert_eq!(recalled.is_old, is_old, "{seconds}");
        }
    }

    #[test]
    fn another_host_has_answers_of_its_own() {
        let (mut kept, now) = (KeptAnswers::default(), Instant::now());
        kept.keep(&question("a"), &found("/alpha"), now);
        assert_eq!(kept.recall(&question("b"), now).answer, None);
    }

    #[test]
    fn a_failure_is_not_kept() {
        let (mut kept, now) = (KeptAnswers::default(), Instant::now());
        let own = question("a");
        kept.keep(&own, &Answer::Failed, now);
        assert!(kept.recall(&own, now).is_old);
        kept.keep(&own, &found("/alpha"), now);
        kept.keep(&own, &Answer::Failed, now);
        assert_eq!(kept.recall(&own, now).answer, Some(found("/alpha")));
    }
}
