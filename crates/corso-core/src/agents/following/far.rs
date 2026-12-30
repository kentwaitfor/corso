//! Agents of this daemon that follow agents on other ones.
//!
//! What such an agent does is only known from what the other daemon shows of it. It has no turns
//! here, so the time of its last change says what the follower knows already.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use super::super::{Request, Status};
use super::{Beginning, Following, Follows, Happened, How, Notice, Sight, Step, gone_id, is_here};
use crate::agents::news::End;
use crate::agents::reported::Reported;

/// An agent as the other daemon shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct FarView {
    pub title: Option<String>,
    pub status: Status,
    pub is_archived: bool,
    pub error: Option<String>,
    pub requests: Vec<Request>,
    pub updated_at: String,
    /// How many things it waits for, if the other daemon says that.
    pub waits_for: Option<usize>,
    /// Those of them that are on its own daemon.
    pub waits_there: usize,
    /// The agent that it works for, and the daemon of that one.
    pub parent: Option<(String, String)>,
}

/// Something that the other daemon shows.
#[derive(Debug, Clone, PartialEq)]
pub enum FarEvent {
    Tool {
        call: String,
        name: String,
        running: bool,
    },
    Started,
    /// The request with this id has its answer.
    Answered(String),
    Shown {
        /// `None` if there is no such agent.
        view: Option<Box<FarView>>,
        answer: Option<String>,
        what: Shown,
    },
    /// How it was when the look at it began. That can come later than the first news.
    First {
        view: Option<Box<FarView>>,
        answer: Option<String>,
        how: First,
    },
    /// The other daemon cannot be reached.
    Away,
    /// The other daemon is no longer known here.
    Removed,
}

/// Why the other daemon shows the agent.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    State,
    Asked(Box<Request>),
    Ended {
        how: How,
        turn: Option<String>,
        /// Another turn follows at once.
        next_turn: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum First {
    Asks,
    Failed(Option<String>),
    Rests,
}

impl FarView {
    /// What a follower knows that knows about this.
    pub fn token(&self) -> String {
        match &*self.updated_at {
            "" => "settled:initial".into(),
            at => format!("remote:{at}"),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.status, Status::Running | Status::Initializing)
            || self.waits_there > 0
            || !self.requests.is_empty()
    }
}

/// One agent that follows another one there.
#[derive(Debug)]
pub(super) struct Far {
    of: Following,
    reported: Reported,
    /// The other agent did something since the last news.
    active: bool,
    first: bool,
    /// It has work now, as far as this daemon knows.
    works: bool,
    view: Option<Box<FarView>>,
    answer: Option<String>,
    asked: BTreeSet<String>,
    /// One for each time that the line to the other daemon was open.
    coming: VecDeque<Coming>,
    telling: Option<Telling>,
}

/// What the other daemon showed while the line to it was open, as far as nobody looked at it.
#[derive(Debug, Default)]
struct Coming {
    queue: VecDeque<Next>,
    /// The first of these comes before everything else.
    questions: Vec<(String, Arc<Questions>)>,
    heard: BTreeSet<String>,
    /// The answers that were there before [`FarEvent::First`].
    answered: BTreeSet<String>,
    has_begun: bool,
    /// Something ended, so [`FarEvent::First`] is old.
    has_ended: bool,
    /// The line is broken.
    is_over: bool,
}

#[derive(Debug)]
struct Questions {
    view: Option<Box<FarView>>,
    requests: Vec<Request>,
    answer: Option<String>,
}

#[derive(Debug)]
enum Next {
    Active(Option<Box<FarView>>),
    Changed {
        view: Option<Box<FarView>>,
        answer: Option<String>,
        told: bool,
    },
    Ended(Ended),
    Removed,
}

#[derive(Debug)]
struct Ended {
    view: Option<Box<FarView>>,
    answer: Option<String>,
    how: How,
    turn: Option<String>,
    /// Whether the follower knew it then. `None` is as it is when somebody looks at this.
    told: Option<bool>,
    first: bool,
}

/// What is on its way to the follower.
#[derive(Debug)]
enum Telling {
    End {
        token: String,
        finished: bool,
    },
    /// The first of these questions.
    Questions(VecDeque<Request>, Option<String>),
    /// There is nothing to follow after this.
    Last,
}

/// Whether the follower goes on to follow.
#[derive(Debug, PartialEq, Eq)]
enum Goes {
    On,
    Away,
}

impl Follows {
    pub(super) fn follow_far(&mut self, of: Following, beginning: Beginning) {
        let Beginning { active, first } = beginning;
        let Some(server) = of.server.clone() else {
            return;
        };
        if let Some(index) = self.find_far(&of.follower, &of.followed, &server) {
            let far = &mut self.far[index];
            far.of = of;
            far.active |= active;
            far.works |= active;
            far.first |= first;
            return;
        }
        self.steps.push(Step::Watch {
            id: of.id.clone(),
            agent: of.followed.clone(),
            server,
        });
        self.far.push(Far {
            of,
            reported: Reported::far(),
            active,
            first,
            works: active,
            view: None,
            answer: None,
            asked: BTreeSet::new(),
            coming: VecDeque::new(),
            telling: None,
        });
    }

    /// The other daemon showed something for the [`Step::Watch`] with this id.
    pub fn saw(&mut self, sight: &impl Sight, id: &str, event: FarEvent) {
        if let Some(far) = self.far.iter_mut().find(|far| far.of.id == id) {
            far.hears(event);
            self.run(sight);
        }
    }

    /// The last thing that is known of an agent on another daemon.
    pub fn far_view(&self, id: &str) -> Option<&FarView> {
        let far = self.far.iter().find(|far| far.of.id == id)?;
        far.view.as_deref()
    }

    pub(super) fn run_far(&mut self, sight: &impl Sight) {
        let mut index = 0;
        while let Some(far) = self.far.get_mut(index) {
            if far.run(sight, &self.home, &mut self.steps) == Goes::On {
                index += 1;
            } else {
                self.forget_far(index);
            }
        }
    }

    pub(super) fn forget_far(&mut self, index: usize) {
        let id = self.far.remove(index).of.id;
        self.steps.push(Step::Forget { id });
    }

    pub(super) fn find_far(&self, follower: &str, followed: &str, server: &str) -> Option<usize> {
        self.far.iter().position(|far| {
            let of = &far.of;
            of.follower == follower
                && of.followed == followed
                && of.server.as_deref() == Some(server)
        })
    }

    pub(super) fn far_from(&self, follower: &str) -> impl Iterator<Item = &Far> {
        self.far
            .iter()
            .filter(move |far| far.of.follower == follower)
    }
}

impl Coming {
    fn is_empty(&self) -> bool {
        self.queue.is_empty() && self.questions.is_empty()
    }

    fn push(&mut self, next: Next) {
        if let Next::Ended(Ended { first: false, .. }) = next {
            self.has_ended = true;
        }
        if matches!(
            (&next, self.queue.back()),
            (Next::Changed { .. }, Some(Next::Changed { .. }))
        ) {
            self.queue.pop_back();
        }
        self.queue.push_back(next);
    }

    fn ask(&mut self, questions: Questions) {
        let questions = Arc::new(questions);
        for request in &questions.requests {
            if self.heard.contains(&request.id) {
                continue;
            }
            let known = self.questions.iter_mut().find(|(id, _)| *id == request.id);
            match known {
                Some((_, old)) => *old = Arc::clone(&questions),
                None => {
                    let id = request.id.clone();
                    self.questions.push((id, Arc::clone(&questions)));
                }
            }
        }
    }

    fn first_question(&mut self) -> Option<Arc<Questions>> {
        let (_, questions) = self.questions.first()?;
        let questions = Arc::clone(questions);
        for Request { id, .. } in &questions.requests {
            self.heard.insert(id.clone());
            self.questions.retain(|(other, _)| other != id);
        }
        Some(questions)
    }

    fn answered(&mut self, id: &str) {
        if !self.has_begun {
            self.answered.insert(id.into());
        }
        self.heard.remove(id);
        self.questions.retain(|(other, _)| other != id);
    }
}

impl Far {
    pub(super) fn of(&self) -> &Following {
        &self.of
    }

    /// Whether the follower waits for it.
    pub(super) fn is_awaited(&self) -> bool {
        self.first || self.works || self.telling.is_some()
    }

    /// The agent there wrote to its follower.
    pub(super) fn wrote(&mut self) {
        self.reported.wrote();
    }

    fn hears(&mut self, event: FarEvent) {
        let told = self.reported.is_enough();
        if self.coming.back().is_none_or(|coming| coming.is_over) {
            self.coming.push_back(Coming::default());
        }
        let last = self.coming.len() - 1;
        let coming = &mut self.coming[last];
        let next = match event {
            FarEvent::Tool {
                call,
                name,
                running,
            } => return self.reported.uses_tool(&call, &name, running),
            FarEvent::Started => {
                self.reported.starts();
                Next::Active(None)
            }
            FarEvent::Answered(id) => return coming.answered(&id),
            FarEvent::Shown { view, answer, what } => match (what, view) {
                (_, None) => Next::Changed {
                    view: None,
                    answer: None,
                    told: false,
                },
                (Shown::Asked(request), view) => {
                    return coming.ask(Questions {
                        view,
                        requests: vec![*request],
                        answer,
                    });
                }
                (
                    Shown::Ended {
                        how,
                        turn,
                        next_turn,
                    },
                    Some(view),
                ) => {
                    self.reported.ends();
                    let runs = matches!(view.status, Status::Running | Status::Initializing);
                    if (next_turn || runs) && !matches!(how, How::Failed(_)) {
                        Next::Active(Some(view))
                    } else {
                        let clean = view.status == Status::Idle && how == How::Completed;
                        let how = match how {
                            How::Completed if view.status == Status::Error => {
                                How::Failed(String::new())
                            }
                            how => how,
                        };
                        Next::Ended(Ended {
                            view: Some(view),
                            answer,
                            how,
                            turn,
                            told: clean.then_some(told),
                            first: false,
                        })
                    }
                }
                (Shown::State, Some(view)) => {
                    if !view.is_archived && view.status == Status::Error {
                        Next::Ended(Ended {
                            view: Some(view),
                            answer,
                            how: How::Failed(String::new()),
                            turn: None,
                            told: None,
                            first: false,
                        })
                    } else if !view.is_archived && view.is_active() {
                        Next::Active(Some(view))
                    } else {
                        let view = Some(view);
                        Next::Changed { view, answer, told }
                    }
                }
            },
            FarEvent::First { view, answer, how } => {
                coming.has_begun = true;
                let answered = std::mem::take(&mut coming.answered);
                match (how, view) {
                    (First::Asks, Some(view)) => {
                        let mut requests = view.requests.clone();
                        requests.retain(|request| !answered.contains(&request.id));
                        return coming.ask(Questions {
                            view: Some(view),
                            requests,
                            answer,
                        });
                    }
                    (_, Some(view)) if view.is_active() => Next::Active(Some(view)),
                    _ if coming.has_ended => return,
                    (how, view) => {
                        let rests = how == First::Rests;
                        let idle = view
                            .as_ref()
                            .is_some_and(|view| view.status == Status::Idle);
                        Next::Ended(Ended {
                            view,
                            answer,
                            how: match how {
                                First::Failed(error) => How::Failed(error.unwrap_or_default()),
                                First::Asks | First::Rests => How::Completed,
                            },
                            turn: None,
                            told: (rests && idle).then_some(told),
                            first: true,
                        })
                    }
                }
            }
            FarEvent::Away => return coming.is_over = true,
            FarEvent::Removed => Next::Removed,
        };
        coming.push(next);
    }

    /// Handles what came, as far as nothing is on its way to the follower.
    fn run(&mut self, sight: &impl Sight, home: &str, steps: &mut Vec<Step>) -> Goes {
        while self.telling.is_none() {
            let Some(coming) = self.coming.front_mut() else {
                return Goes::On;
            };
            if coming.is_empty() {
                if !coming.is_over {
                    return Goes::On;
                }
                self.coming.pop_front();
                self.works = false;
                continue;
            }
            let questions = coming.first_question();
            let next = match questions {
                Some(_) => None,
                None => coming.queue.pop_front(),
            };
            if !is_here(sight, &self.of.follower) {
                return Goes::Away;
            }
            let goes = match (questions, next) {
                (Some(questions), _) => self.asks(&questions, home, steps),
                (None, Some(next)) => self.handle(next, home, steps),
                (None, None) => Goes::On,
            };
            if goes == Goes::Away {
                return goes;
            }
        }
        Goes::On
    }

    /// The follower's provider has the notice.
    pub(super) fn told(&mut self, steps: &mut Vec<Step>) -> bool {
        match self.telling.take() {
            Some(Telling::End { token, finished }) => {
                self.note(token, steps);
                self.first = false;
                self.works = self.view.as_ref().is_some_and(|view| view.is_active());
                self.active = self.works;
                if finished {
                    self.answer = None;
                }
            }
            Some(Telling::Questions(mut requests, answer)) => {
                if let Some(request) = requests.pop_front() {
                    self.asked.insert(request.id);
                }
                self.ask(requests, answer, steps);
            }
            Some(Telling::Last) => return false,
            None => {}
        }
        true
    }

    /// Keeps the view. `Away` if the agent has another parent now.
    fn sees(&mut self, view: Option<&FarView>, home: &str) -> Goes {
        let Some(view) = view else { return Goes::On };
        self.view = Some(Box::new(view.clone()));
        let parent = view.parent.as_ref();
        let own =
            parent.is_some_and(|(agent, server)| *agent == self.of.follower && server == home);
        if self.of.by_birth && !own {
            Goes::Away
        } else {
            Goes::On
        }
    }

    fn asks(&mut self, questions: &Questions, home: &str, steps: &mut Vec<Step>) -> Goes {
        if self.sees(questions.view.as_deref(), home) == Goes::Away {
            return Goes::Away;
        }
        self.active = true;
        self.works = true;
        self.first = false;
        let requests = &questions.requests;
        self.asked
            .retain(|id| requests.iter().any(|request| request.id == *id));
        let requests = requests.iter().cloned().collect();
        self.ask(requests, questions.answer.clone(), steps);
        Goes::On
    }

    /// Tells the first question that the follower does not know.
    fn ask(
        &mut self,
        mut requests: VecDeque<Request>,
        answer: Option<String>,
        steps: &mut Vec<Step>,
    ) {
        while let Some(request) = requests.front() {
            if !self.asked.contains(&request.id) {
                let id = format!("{}:permission:{}", self.of.id, request.id);
                let what = Happened::Asks(Box::new(request.clone()));
                let telling = Telling::Questions(requests, answer.clone());
                return self.tell(id, what, answer, telling, steps);
            }
            requests.pop_front();
        }
    }

    fn handle(&mut self, next: Next, home: &str, steps: &mut Vec<Step>) -> Goes {
        let view = match &next {
            Next::Active(view) | Next::Changed { view, .. } => view,
            Next::Ended(ended) => &ended.view,
            Next::Removed => &None,
        };
        if self.sees(view.as_deref(), home) == Goes::Away {
            return Goes::Away;
        }
        match next {
            Next::Active(_) => {
                self.first = false;
                self.answer = None;
                self.active = true;
                self.works = true;
            }
            Next::Changed { view, answer, told } => match view {
                Some(view) if !view.is_archived => {
                    if answer.is_some() {
                        self.answer.clone_from(&answer);
                    }
                    self.works = view.is_active();
                    if self.works {
                        self.active = true;
                    } else if self.active {
                        self.finishes(&view, answer, Some(told), false, false, steps);
                    }
                }
                view => return self.closes(view.is_some(), steps),
            },
            Next::Ended(ended) => match ended.view {
                Some(view) if !view.is_archived => {
                    if ended.answer.is_some() {
                        self.answer.clone_from(&ended.answer);
                    }
                    let Ended {
                        answer,
                        how,
                        turn,
                        told,
                        first,
                        ..
                    } = ended;
                    match how {
                        How::Completed => {
                            self.finishes(&view, answer, told, first, !first, steps);
                        }
                        How::Failed(error) => {
                            self.fails(&view, answer, turn, error, false, first, steps);
                        }
                        How::Canceled => {
                            self.fails(&view, answer, turn, String::new(), true, first, steps);
                        }
                    }
                }
                view => return self.closes(view.is_some(), steps),
            },
            Next::Removed => {
                let id = format!("{}:host-removed", self.of.id);
                self.tell(id, Happened::HostRemoved, None, Telling::Last, steps);
            }
        }
        Goes::On
    }

    fn closes(&mut self, is_archived: bool, steps: &mut Vec<Step>) -> Goes {
        if !self.active && !self.works && !self.first {
            return Goes::Away;
        }
        let end = match is_archived {
            true => End::Archived,
            false => End::Deleted,
        };
        let id = gone_id(&self.of.id, end, true);
        self.tell(id, Happened::Gone(end), None, Telling::Last, steps);
        Goes::On
    }

    /// `live` says that a turn ended just now.
    fn finishes(
        &mut self,
        view: &FarView,
        answer: Option<String>,
        told: Option<bool>,
        first: bool,
        live: bool,
        steps: &mut Vec<Step>,
    ) {
        if first && self.first {
            return;
        }
        if view.is_active() {
            self.active = true;
            self.works = true;
            self.answer = answer;
            return;
        }
        self.works = false;
        let token = view.token();
        let known = self.of.last.as_ref() == Some(&token);
        if !self.active && !live {
            // It ended while this daemon could not see it.
            let missed = first && self.of.last.is_some() && !known;
            if !missed {
                return;
            }
        }
        if known {
            return self.rest();
        }
        if told.unwrap_or_else(|| self.reported.is_enough()) {
            self.rest();
            return self.note(token, steps);
        }
        let answer = answer.or_else(|| self.answer.clone());
        let id = format!("{}:idle:{token}", self.of.id);
        let finished = true;
        let telling = Telling::End { token, finished };
        self.tell(id, Happened::Finished, answer, telling, steps);
    }

    #[allow(clippy::too_many_arguments)] // The parts of an ending, which its caller took apart.
    fn fails(
        &mut self,
        view: &FarView,
        answer: Option<String>,
        turn: Option<String>,
        error: String,
        canceled: bool,
        first: bool,
        steps: &mut Vec<Step>,
    ) {
        if first && self.first || !self.active && turn.is_none() && !first {
            return;
        }
        let error = Some(error).filter(|error| !error.trim().is_empty());
        let error = error.or_else(|| view.error.clone());
        let token = turn.unwrap_or_else(|| {
            let error = error.as_deref().unwrap_or("");
            format!("err:{}:{error}", view.updated_at)
        });
        if self.of.last.as_ref() == Some(&token) {
            return self.rest();
        }
        let (word, what) = match canceled {
            true => ("was canceled", Happened::Canceled(error)),
            false => ("errored", Happened::Failed(error)),
        };
        let id = format!("{}:{word}:{token}", self.of.id);
        let finished = false;
        self.tell(id, what, answer, Telling::End { token, finished }, steps);
    }

    fn tell(
        &mut self,
        id: String,
        what: Happened,
        answer: Option<String>,
        telling: Telling,
        steps: &mut Vec<Step>,
    ) {
        self.telling = Some(telling);
        let title = self.view.as_ref().and_then(|view| view.title.clone());
        steps.push(Step::Tell(Notice {
            id,
            to: self.of.follower.clone(),
            about: self.of.followed.clone(),
            server: self.of.server.clone(),
            title: title.unwrap_or_else(|| self.of.followed.clone()),
            what,
            answer,
            following: Some(self.of.id.clone()),
        }));
    }

    fn note(&mut self, token: String, steps: &mut Vec<Step>) {
        self.of.last = Some(token.clone());
        steps.push(Step::Note {
            id: self.of.id.clone(),
            last: token,
        });
    }

    /// There is nothing to tell.
    fn rest(&mut self) {
        self.active = false;
        self.first = false;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{Count, View};
    use super::*;
    use crate::agents::letters::{From, Sender};

    /// The agent "a", which only follows.
    struct Alone;

    impl Sight for Alone {
        fn view(&self, agent: &str) -> Option<View> {
            (agent == "a").then(|| View {
                title: None,
                status: Status::Idle,
                archived: false,
                last_turn: None,
                answer: None,
                error: None,
                requests: vec![],
                updated_at: "now".into(),
            })
        }

        fn works(&self, _: &str, _: &BTreeSet<&str>) -> bool {
            false
        }

        fn came_from(&self, _: &str, _: &str, _: &str) -> bool {
            false
        }
    }

    struct Scene {
        follows: Follows,
        told: Vec<String>,
        noted: Vec<String>,
        forgotten: bool,
        /// Notices stay on their way until [`Self::arrive`].
        slow: bool,
    }

    fn view(status: Status, at: &str) -> FarView {
        FarView {
            title: Some("B".into()),
            status,
            is_archived: false,
            error: None,
            requests: vec![],
            updated_at: at.into(),
            waits_for: None,
            waits_there: 0,
            parent: Some(("a".into(), "home".into())),
        }
    }

    fn shown(view: FarView, what: Shown) -> FarEvent {
        let view = Some(Box::new(view));
        let answer = Some("done".into());
        FarEvent::Shown { view, answer, what }
    }

    fn state(view: FarView) -> FarEvent {
        shown(view, Shown::State)
    }

    fn ended(how: How) -> Shown {
        let turn = Some("t".into());
        let next_turn = false;
        Shown::Ended {
            how,
            turn,
            next_turn,
        }
    }

    fn first(view: FarView, how: First) -> FarEvent {
        let (view, answer) = (Some(Box::new(view)), None);
        FarEvent::First { view, answer, how }
    }

    fn request(id: &str) -> Request {
        let request = json!({
            "id": id, "provider": "p", "name": "Bash", "kind": "tool",
        });
        serde_json::from_value(request).unwrap()
    }

    impl Scene {
        fn new(last: Option<&str>, beginning: Beginning) -> Self {
            let mut scene = Self {
                follows: Follows::new("home".into()),
                told: vec![],
                noted: vec![],
                forgotten: false,
                slow: false,
            };
            let following = Following {
                id: "s".into(),
                follower: "a".into(),
                followed: "b".into(),
                server: Some("there".into()),
                by_birth: true,
                last: last.map(str::to_owned),
                since: "then".into(),
            };
            scene.follows.follow(&Alone, following, beginning);
            scene.settle();
            scene
        }

        fn working() -> Self {
            let (active, first) = (true, false);
            Self::new(None, Beginning { active, first })
        }

        fn settle(&mut self) {
            loop {
                let steps = self.follows.steps();
                if steps.is_empty() {
                    return;
                }
                for step in steps {
                    match step {
                        Step::Tell(notice) => {
                            assert_eq!(notice.server.as_deref(), Some("there"));
                            self.told.push(notice.id);
                            if !self.slow {
                                self.arrive();
                            }
                        }
                        Step::Note { last, .. } => self.noted.push(last),
                        Step::Forget { .. } => self.forgotten = true,
                        _ => {}
                    }
                }
            }
        }

        fn arrive(&mut self) {
            self.follows.told(&Alone, "s");
        }

        fn sees(&mut self, event: FarEvent) -> Vec<String> {
            self.follows.saw(&Alone, "s", event);
            self.settle();
            std::mem::take(&mut self.told)
        }

        fn is_awaited(&self) -> bool {
            let count = self.follows.waits_for("a");
            assert_eq!(count.here, 0);
            count.all == 1
        }
    }

    #[test]
    fn a_follower_hears_once_that_an_agent_there_finished() {
        let mut scene = Scene::working();
        assert!(scene.is_awaited());
        let idle = || view(Status::Idle, "1");
        assert_eq!(
            scene.sees(shown(idle(), ended(How::Completed))),
            ["s:idle:remote:1"]
        );
        assert_eq!(scene.noted, ["remote:1"]);
        assert!(!scene.is_awaited());
        for event in [state(idle()), first(idle(), First::Rests)] {
            assert_eq!(scene.sees(event), [""; 0]);
        }
        assert_eq!(scene.sees(FarEvent::Started), [""; 0]);
        assert!(scene.is_awaited());
        let failed = ended(How::Failed("no".into()));
        assert_eq!(
            scene.sees(shown(view(Status::Error, "2"), failed)),
            ["s:errored:t"]
        );
        assert!(!scene.is_awaited());
    }

    #[test]
    fn an_agent_there_can_wait_for_others() {
        let mut scene = Scene::working();
        let mut waits = view(Status::Idle, "1");
        waits.waits_there = 1;
        assert_eq!(scene.sees(shown(waits, ended(How::Completed))), [""; 0]);
        assert!(scene.is_awaited());
        let rests = view(Status::Idle, "2");
        assert_eq!(scene.sees(state(rests)), ["s:idle:remote:2"]);
    }

    #[test]
    fn what_was_missed_is_told_after_a_restart() {
        let missed = |last| {
            let mut scene = Scene::new(last, Beginning::default());
            scene.sees(first(view(Status::Idle, "2"), First::Rests))
        };
        assert_eq!(missed(Some("remote:1")), ["s:idle:remote:2"]);
        assert_eq!(missed(Some("remote:2")), [""; 0]);
        assert_eq!(missed(None), [""; 0]);
    }

    #[test]
    fn the_first_look_is_old_after_the_end_of_a_turn() {
        let mut scene = Scene::working();
        scene.slow = true;
        let idle = view(Status::Idle, "1");
        assert_eq!(scene.sees(shown(idle, ended(How::Completed))).len(), 1);
        scene.sees(first(view(Status::Idle, "0"), First::Rests));
        scene.arrive();
        scene.settle();
        assert_eq!(scene.told, [""; 0]);
    }

    #[test]
    fn a_question_comes_first_and_only_once() {
        let mut scene = Scene::working();
        scene.slow = true;
        let asks = |id: &str| {
            let request = request(id);
            let mut view = view(Status::Running, "1");
            view.requests = vec![request.clone()];
            shown(view, Shown::Asked(Box::new(request)))
        };
        assert_eq!(scene.sees(asks("1")), ["s:permission:1"]);
        // Its answer is here before anybody was told.
        for event in [asks("2"), FarEvent::Answered("2".into()), asks("3")] {
            assert_eq!(scene.sees(event), [""; 0]);
        }
        scene.arrive();
        scene.settle();
        assert_eq!(std::mem::take(&mut scene.told), ["s:permission:3"]);
        scene.arrive();
        let mut view = view(Status::Running, "2");
        view.requests = vec![request("3")];
        assert_eq!(scene.sees(first(view, First::Asks)), [""; 0]);
    }

    #[test]
    fn an_agent_that_is_gone_there_is_not_followed() {
        let gone = || FarEvent::Shown {
            view: None,
            answer: None,
            what: Shown::State,
        };
        let mut scene = Scene::working();
        assert_eq!(scene.sees(gone()), ["s:closed:was deleted"]);
        assert!(scene.forgotten);

        let mut scene = Scene::working();
        let mut archived = view(Status::Closed, "1");
        archived.is_archived = true;
        assert_eq!(scene.sees(state(archived)), ["s:closed:was archived"]);

        // Nobody waited for this one.
        let mut scene = Scene::new(Some("remote:1"), Beginning::default());
        assert_eq!(scene.sees(gone()), [""; 0]);
        assert!(scene.forgotten);

        let mut scene = Scene::working();
        let mut other = view(Status::Running, "1");
        other.parent = None;
        assert_eq!(scene.sees(state(other)), [""; 0]);
        assert!(scene.forgotten);
    }

    #[test]
    fn nobody_waits_for_a_daemon_that_is_away() {
        let mut scene = Scene::working();
        assert_eq!(scene.sees(FarEvent::Away), [""; 0]);
        assert!(!scene.is_awaited());
        // It worked before, so its end is still news.
        let idle = view(Status::Idle, "1");
        assert_eq!(scene.sees(state(idle)), ["s:idle:remote:1"]);
        assert_eq!(scene.sees(FarEvent::Removed), ["s:host-removed"]);
        assert!(scene.forgotten);
        assert_eq!(scene.follows.waits_for("a"), Count::default());
    }

    #[test]
    fn an_agent_that_told_its_follower_is_no_news() {
        let mut scene = Scene::working();
        let from = |server: Option<&str>| {
            Sender::Agent(From {
                agent: "b".into(),
                server: server.map(str::to_owned),
                title: None,
            })
        };
        let ends = |at| shown(view(Status::Idle, at), ended(How::Completed));
        // An agent of this daemon with the same name is another one.
        for (server, at, told) in [
            (Some("home"), "1", 1),
            (None, "2", 1),
            (Some("there"), "3", 0),
        ] {
            scene.sees(FarEvent::Started);
            scene.follows.got_message(&Alone, "a", Some(&from(server)));
            assert_eq!(scene.sees(ends(at)).len(), told, "{server:?}");
        }
        assert_eq!(scene.noted.last().unwrap(), "remote:3");
    }
}
