//! Tells agents about the agents that they follow. It listens to the daemon's updates and keeps
//! what it needs of them, so that it sees everything in the order in which it happened. Agents on
//! other daemons are watched from here, each in a task of its own.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use corso_core::agents::following::{
    Beginning, Count, Ending, Event, FarEvent, FarView, Following, Follows, Gone, How, Notice,
    Sight, Step, View,
};
use corso_core::agents::letters::{From, Letter, Sender};
use corso_core::agents::{Outcome, Request, Status};
use corso_core::timeline::{Item, ToolStatus};
use corso_events::{
    ConversationEvent, Departure, Event as DaemonEvent, EventBus, Snapshot, Stream,
};
use corso_storage::Storage;
use corso_system::clock::now;
use futures_util::future::BoxFuture;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

/// The wait before something is tried again, and the longest one after many tries.
pub const RETRY: Duration = Duration::from_secs(1);
pub const LONGEST_RETRY: Duration = Duration::from_secs(30);

/// Takes letters to agents.
pub trait Post: Send + Sync + 'static {
    /// Ends when the agent's provider has the letter, or when the letter was taken back. A letter
    /// with the id of an earlier one is that one.
    fn send(&self, to: String, letter: Letter) -> BoxFuture<'static, Result<(), String>>;

    /// The agent waits for the end of so many others.
    fn awaits(&self, agent: String, others: Count) -> BoxFuture<'static, ()>;
}

/// Looks at agents on other daemons.
pub trait Lookout: Send + Sync + 'static {
    /// Shows everything that happens to the agent, until this is dropped.
    fn watch(&self, server: String, agent: String, show: Show) -> BoxFuture<'static, ()>;
}

pub type Show = Box<dyn Fn(FarEvent) + Send + Sync>;

/// The way to the task that does the work.
#[derive(Clone)]
pub struct Followers {
    inbox: mpsc::UnboundedSender<Input>,
}

enum Input {
    Update(Arc<DaemonEvent>),
    /// The notice of this subscription arrived.
    Told(String),
    /// The agent on another daemon that this subscription is for did something.
    Saw(String, FarEvent),
    /// Whoever could have answered this question instead of the user had the time for it.
    Waited(Question),
    Call(Box<dyn FnOnce(&mut Desk) + Send>),
    Stop,
}

/// A question of an agent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Question {
    agent: String,
    request: String,
}

/// How long the followers of an agent hear nothing of its question while a plugin may answer it.
const GRACE: Duration = Duration::from_secs(20);

/// How an agent begins to follow another one.
#[derive(Debug, Clone, Default)]
pub struct Follow {
    pub follower: String,
    pub followed: String,
    /// The daemon that has the followed agent, if it is not this one.
    pub server: Option<String>,
    /// `None` leaves it as it is.
    pub by_birth: Option<bool>,
    /// The last turn that the follower knows about already.
    pub last: Option<String>,
    pub beginning: Beginning,
}

impl Followers {
    /// `agents` are those that the daemon has now. What they follow goes on.
    pub fn start(
        agents: Vec<Seen>,
        server: String,
        storage: Arc<Storage>,
        updates: &EventBus,
        post: Arc<dyn Post>,
    ) -> rusqlite::Result<Self> {
        let known = storage.subscriptions.all()?;
        let (inbox, inputs) = mpsc::unbounded_channel();
        let listener = inbox.clone();
        updates.listen(move |update| listener.send(Input::Update(Arc::clone(update))).is_ok());
        let sights = agents.into_iter().map(|seen| (seen.agent.id.clone(), seen));
        let mut desk = Desk {
            follows: Follows::new(server.clone()),
            sights: Sights {
                agents: sights.collect(),
                held: HashMap::new(),
            },
            holds: Box::new(|| false),
            server,
            storage,
            post,
            inbox: inbox.downgrade(),
            lookout: None,
            watched: HashMap::new(),
        };
        for following in known {
            desk.follows.restore(&desk.sights, following);
        }
        tokio::spawn(desk.work(inputs));
        Ok(Self { inbox })
    }

    /// Agents on other daemons are seen from now on.
    pub fn look_out(&self, lookout: Arc<dyn Lookout>) {
        let begin = move |desk: &mut Desk| {
            desk.lookout = Some(lookout);
            for (id, watched) in std::mem::take(&mut desk.watched) {
                desk.watch(id, watched.agent, watched.server);
            }
        };
        // It fails if the work has ended already.
        let _ = self.inbox.send(Input::Call(Box::new(begin)));
    }

    /// While `holds` says so, others may answer an agent's question before its followers hear of it.
    pub fn hold_questions(&self, holds: impl Fn() -> bool + Send + 'static) {
        let begin = move |desk: &mut Desk| desk.holds = Box::new(holds);
        // It fails if the work has ended already.
        let _ = self.inbox.send(Input::Call(Box::new(begin)));
    }

    /// Nothing that happens from now on is told. The end of the daemon is not the agents' end.
    pub fn stop(&self) {
        // It fails if the work has ended already.
        let _ = self.inbox.send(Input::Stop);
    }

    pub async fn follow(&self, follow: Follow) -> Option<rusqlite::Result<Following>> {
        self.call(move |desk| {
            let Follow {
                follower,
                followed,
                server,
                by_birth,
                last,
                beginning,
            } = follow;
            let subscriptions = &desk.storage.subscriptions;
            let (server, last) = (server.as_deref(), last.as_deref());
            let following =
                subscriptions.add(&follower, &followed, server, by_birth, last, &now())?;
            desk.follows
                .follow(&desk.sights, following.clone(), beginning);
            Ok(following)
        })
        .await
    }

    /// `false` if the agent did not follow the other one.
    pub async fn unfollow(
        &self,
        follower: String,
        followed: String,
        server: Option<String>,
    ) -> bool {
        let call = move |desk: &mut Desk| {
            let server = server.as_deref();
            desk.follows
                .unfollow(&desk.sights, &follower, &followed, server)
        };
        self.call(call).await.unwrap_or_default()
    }

    /// What the agent follows, in the order in which it began.
    pub async fn all_of(&self, follower: String) -> Vec<Following> {
        let all = move |desk: &mut Desk| {
            let all = desk.follows.all_of(&follower).into_iter();
            all.cloned().collect()
        };
        self.call(all).await.unwrap_or_default()
    }

    /// The last thing that is known of an agent on another daemon that this subscription is for.
    pub async fn far_view(&self, id: String) -> Option<FarView> {
        self.call(move |desk| desk.follows.far_view(&id).cloned())
            .await?
    }

    /// Runs `work` between two updates. `None` if the daemon ends.
    pub async fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Desk) -> T + Send + 'static,
    ) -> Option<T> {
        let (answer, done) = oneshot::channel();
        let call = Input::Call(Box::new(move |desk| drop(answer.send(work(desk)))));
        self.inbox.send(call).ok()?;
        done.await.ok()
    }
}

/// An agent as the updates show it.
pub struct Seen {
    pub agent: Snapshot,
    /// The last thing that it said.
    pub answer: Option<String>,
    /// The turn and the id of the message that its next words may belong to.
    speaks: Option<(Option<String>, Option<String>)>,
    /// Until the news that the turn ended comes, which is after the agent shows it.
    running: bool,
    /// What the running turn is about.
    topic: Topic,
    /// The last turn that was only about other agents.
    last: Option<(String, BTreeSet<String>)>,
    /// Who wrote the messages that wait for it. See [`DaemonEvent::Queue`].
    waiting: Vec<Option<Sender>>,
}

/// What came to an agent in one turn.
#[derive(Default)]
struct Topic {
    /// The agents that it got news about.
    agents: BTreeSet<String>,
    /// Somebody asked for something, too.
    more: bool,
}

fn gone(departure: &Departure) -> Gone<'_> {
    Gone {
        agent: &departure.agent,
        title: departure.title.as_deref(),
        end: departure.end,
        by: departure.by.as_deref(),
    }
}

impl Seen {
    pub fn new(agent: Snapshot, answer: Option<String>, waiting: Vec<Option<Sender>>) -> Self {
        Self {
            running: agent.turn().is_some(),
            agent,
            answer,
            speaks: None,
            waiting,
            topic: Topic::default(),
            last: None,
        }
    }
}

struct Sights {
    agents: HashMap<String, Seen>,
    /// Questions that their followers do not hear of yet.
    held: HashMap<Question, Box<Request>>,
}

impl Sight for Sights {
    fn view(&self, agent: &str) -> Option<View> {
        let Seen { agent, answer, .. } = self.agents.get(agent)?;
        let is_told = |request: &&Request| {
            let question = Question {
                agent: agent.id.clone(),
                request: request.id.clone(),
            };
            !self.held.contains_key(&question)
        };
        Some(View {
            title: agent.title.clone(),
            status: agent.status(),
            archived: agent.archived_at.is_some(),
            last_turn: agent.last_turn().map(str::to_owned),
            answer: answer.clone(),
            error: agent.last_error.clone(),
            requests: agent.requests().iter().filter(is_told).cloned().collect(),
            updated_at: agent.updated_at.clone(),
        })
    }

    fn works(&self, id: &str, except: &BTreeSet<&str>) -> bool {
        let Some(seen) = self.agents.get(id) else {
            return false;
        };
        let topic = &seen.topic;
        let excepted = !topic.more
            && !topic.agents.is_empty()
            && topic.agents.iter().all(|agent| except.contains(&**agent));
        let agent = &seen.agent;
        (seen.running && !excepted)
            || agent.next_turn()
            // Without the agents that it follows: two that follow each other would never end.
            || agent.works_in_background()
            || !agent.requests().is_empty()
            || seen.waiting.iter().any(|sender| {
                !matches!(sender, Some(Sender::Notice(from, _)) if except.contains(&*from.agent))
            })
    }

    fn came_from(&self, agent: &str, turn: &str, from: &str) -> bool {
        let last = self.agents.get(agent).and_then(|seen| seen.last.as_ref());
        last.is_some_and(|(known, about)| known == turn && about.iter().eq([from]))
    }
}

/// Everything that the task knows.
pub struct Desk {
    follows: Follows,
    sights: Sights,
    server: String,
    storage: Arc<Storage>,
    post: Arc<dyn Post>,
    holds: Box<dyn Fn() -> bool + Send>,
    /// Weak, so that the task ends when nobody else needs it.
    inbox: mpsc::WeakUnboundedSender<Input>,
    lookout: Option<Arc<dyn Lookout>>,
    watched: HashMap<String, Watched>,
}

/// An agent on another daemon.
struct Watched {
    agent: String,
    server: String,
    /// The task that watches it, which ends with this. There is none before the lookout is there.
    _task: JoinSet<()>,
}

/// What the names of the rows begin with that show letters from agents or about them.
const LETTER: &str = "paseo-agent-message:";

impl Desk {
    async fn work(mut self, mut inputs: mpsc::UnboundedReceiver<Input>) {
        self.act().await;
        while let Some(input) = inputs.recv().await {
            match input {
                Input::Update(update) => self.hear(&update),
                Input::Told(id) => self.follows.told(&self.sights, &id),
                Input::Waited(question) => self.waited(question),
                Input::Saw(id, event) => self.follows.saw(&self.sights, &id, event),
                Input::Call(call) => call(&mut self),
                Input::Stop => return,
            }
            self.act().await;
        }
    }

    fn hear(&mut self, update: &DaemonEvent) {
        match update {
            DaemonEvent::Agent(agent) | DaemonEvent::AsSaved(agent) => self.see(agent),
            DaemonEvent::Removed { agent, .. } => drop(self.sights.agents.remove(agent)),
            DaemonEvent::Stream(stream) => self.read(stream),
            DaemonEvent::Queue { agent, senders } => {
                if let Some(seen) = self.sights.agents.get_mut(agent) {
                    seen.waiting.clone_from(senders);
                }
                self.follows.queue_changed(&self.sights, agent);
            }
            DaemonEvent::Message { agent, sender } => {
                let sender = sender.as_ref();
                self.follows.got_message(&self.sights, agent, sender);
            }
            DaemonEvent::Leaves(agent) => self.follows.leaves(agent),
            DaemonEvent::Stays(agent) => self.follows.stays(&self.sights, agent),
            DaemonEvent::Left(departure) => self.leave(departure),
            DaemonEvent::Missed(departure) => self.tell_writers(departure),
            _ => {}
        }
    }

    fn tell_writers(&mut self, departure: &Departure) {
        for (message, sender) in &departure.missed {
            if let Some(sender) = sender {
                let gone = gone(departure);
                self.follows.missed(&self.sights, gone, message, sender);
            }
        }
    }

    fn leave(&mut self, departure: &Departure) {
        self.tell_writers(departure);
        let gone = gone(departure);
        let writers = departure
            .missed
            .iter()
            .filter_map(|(_, sender)| match sender {
                Some(Sender::Agent(from)) => Some(&*from.agent),
                _ => None,
            });
        let writers: Vec<_> = writers.collect();
        let worked = departure.worked;
        self.follows.gone(&self.sights, gone, worked, &writers);
        let subscriptions = &self.storage.subscriptions;
        if let Err(error) = subscriptions.remove_follower(&departure.agent) {
            tracing::error!(%error, "what a former agent follows was not forgotten");
        }
    }

    fn see(&mut self, agent: &Snapshot) {
        let Some(seen) = self.sights.agents.get_mut(&agent.id) else {
            let seen = Seen::new(agent.clone(), None, vec![]);
            self.sights.agents.insert(agent.id.clone(), seen);
            return;
        };
        let fails = agent.status() == Status::Error && seen.agent.status() != Status::Error;
        let expected = seen.agent.next_turn() && !agent.next_turn();
        // The list itself comes before the agent that has it.
        let rests = seen.agent.works_in_background() && !agent.works_in_background();
        let alone = seen.agent.parent().is_some() && seen.agent.parent() != agent.parent();
        seen.agent.clone_from(agent);
        let running = seen.running;
        let answer = seen.answer.clone();
        if alone {
            self.follows.detached(&self.sights, &agent.id);
        }
        // The end of a turn comes with its own news.
        if running {
            return;
        }
        let event = if fails {
            Event::Ended(Ending {
                how: How::Failed(agent.last_error.clone().unwrap_or_default()),
                turn: agent.last_turn().map(str::to_owned),
                answer,
                next_turn: false,
            })
        } else if expected || rests {
            Event::Changed
        } else {
            return;
        };
        self.follows.happened(&self.sights, &agent.id, event);
    }

    fn read(&mut self, stream: &Stream) {
        let Some(seen) = self.sights.agents.get_mut(&stream.agent) else {
            return;
        };
        let event = match &stream.news {
            ConversationEvent::Started => {
                seen.running = true;
                seen.topic = Topic::default();
                Event::Started
            }
            ConversationEvent::Row { item, .. } => return self.read_row(stream, item),
            ConversationEvent::Asked(request) if (self.holds)() => {
                return self.hold(&stream.agent, request);
            }
            ConversationEvent::Asked(request) => Event::Asked(request.clone()),
            ConversationEvent::Answered { request, .. } => {
                self.sights.held.remove(&Question {
                    agent: stream.agent.clone(),
                    request: request.clone(),
                });
                Event::Answered(request.clone())
            }
            ConversationEvent::Ended {
                outcome, next_turn, ..
            } => {
                seen.running = false;
                let Topic { agents, more } = std::mem::take(&mut seen.topic);
                if let Some(turn) = stream.turn.clone().filter(|_| !more && !agents.is_empty()) {
                    seen.last = Some((turn, agents));
                }
                Event::Ended(Ending {
                    how: match outcome {
                        Outcome::Completed { .. } => How::Completed,
                        Outcome::Failed { error, .. } => How::Failed(error.clone()),
                        Outcome::Canceled { .. } => How::Canceled,
                    },
                    turn: stream.turn.clone(),
                    answer: seen.answer.clone(),
                    next_turn: *next_turn,
                })
            }
            ConversationEvent::Saved(_) => return,
        };
        self.follows.happened(&self.sights, &stream.agent, event);
    }

    fn hold(&mut self, agent: &str, request: &Request) {
        let question = Question {
            agent: agent.into(),
            request: request.id.clone(),
        };
        let request = Box::new(request.clone());
        if self.sights.held.insert(question.clone(), request).is_some() {
            return;
        }
        let inbox = self.inbox.clone();
        tokio::spawn(async move {
            tokio::time::sleep(GRACE).await;
            if let Some(inbox) = inbox.upgrade() {
                let _ = inbox.send(Input::Waited(question));
            }
        });
    }

    fn waited(&mut self, question: Question) {
        if let Some(request) = self.sights.held.remove(&question) {
            let asked = Event::Asked(request);
            self.follows.happened(&self.sights, &question.agent, asked);
        }
    }

    fn read_row(&mut self, stream: &Stream, item: &Item) {
        let Some(seen) = self.sights.agents.get_mut(&stream.agent) else {
            return;
        };
        if let Item::AssistantMessage { text, message_id } = item {
            let goes_on = seen.speaks.as_ref().is_some_and(|(turn, id)| {
                *turn == stream.turn && (message_id.is_none() || id == message_id)
            });
            match &mut seen.answer {
                Some(answer) if goes_on => answer.push_str(text),
                answer => *answer = Some(text.clone()),
            }
            seen.speaks = Some((stream.turn.clone(), message_id.clone()));
            return;
        }
        seen.speaks = None;
        match item {
            Item::UserMessage { .. } => seen.topic.more = true,
            Item::ToolCall(call) => {
                if let Some(letter) = call.call_id.strip_prefix(LETTER) {
                    if call.name == "agent_message" {
                        seen.topic.more = true;
                    } else {
                        let about = self.follows.about(letter).unwrap_or(letter);
                        seen.topic.agents.insert(about.into());
                    }
                    return;
                }
                let event = Event::Tool {
                    call: call.call_id.clone(),
                    name: call.name.clone(),
                    running: call.status == ToolStatus::Running,
                };
                self.follows.happened(&self.sights, &stream.agent, event);
            }
            _ => {}
        }
    }

    /// Does what the last input asks for.
    async fn act(&mut self) {
        loop {
            let steps = self.follows.steps();
            if steps.is_empty() {
                return;
            }
            for step in steps {
                let subscriptions = &self.storage.subscriptions;
                let saved = match step {
                    Step::Note { id, last } => subscriptions.note(&id, &last, &now()),
                    Step::Forget { id } => {
                        self.watched.remove(&id);
                        subscriptions.remove(&id)
                    }
                    Step::Watch { id, agent, server } => {
                        self.watch(id, agent, server);
                        Ok(())
                    }
                    Step::Tell(notice) => {
                        self.tell(notice);
                        Ok(())
                    }
                    Step::Waits { agent, count } => {
                        self.post.awaits(agent, count).await;
                        Ok(())
                    }
                };
                if let Err(error) = saved {
                    tracing::error!(%error, "who follows whom was not saved");
                }
            }
        }
    }

    fn watch(&mut self, id: String, agent: String, server: String) {
        let mut task = JoinSet::new();
        if let Some(lookout) = &self.lookout {
            let (inbox, saw) = (self.inbox.clone(), id.clone());
            let show = move |event| {
                if let Some(inbox) = inbox.upgrade() {
                    let _ = inbox.send(Input::Saw(saw.clone(), event));
                }
            };
            task.spawn(lookout.watch(server.clone(), agent.clone(), Box::new(show)));
        }
        let watched = Watched {
            agent,
            server,
            _task: task,
        };
        self.watched.insert(id, watched);
    }

    fn tell(&self, notice: Notice) {
        let news = notice.news(&self.server);
        let from = From {
            agent: notice.about.clone(),
            server: Some(notice.server.as_ref().unwrap_or(&self.server).clone()),
            title: Some(notice.title.clone()),
        };
        let letter = Letter {
            id: notice.id.clone(),
            sender: Some(Sender::Notice(from, news.event())),
            text: news.text(),
        };
        let (post, inbox) = (Arc::clone(&self.post), self.inbox.clone());
        tokio::spawn(async move {
            let mut wait = RETRY;
            while let Err(error) = post.send(notice.to.clone(), letter.clone()).await {
                // Nobody waits for the other notices, so they are sent only once, as in Paseo.
                let Some(_) = &notice.following else {
                    return tracing::warn!(error, "a notice was not delivered");
                };
                tracing::warn!(error, "a notice was not delivered yet");
                tokio::time::sleep(wait).await;
                wait = LONGEST_RETRY.min(wait * 2);
                if inbox.upgrade().is_none() {
                    return;
                }
            }
            if let (Some(id), Some(inbox)) = (notice.following, inbox.upgrade()) {
                let _ = inbox.send(Input::Told(id));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use corso_core::agents::{Agent, Errands, Plan, Session, Watch, Work};
    use corso_core::timeline::ToolCall;
    use corso_system::files::TestFolder;
    use futures_util::FutureExt;
    use serde_json::json;

    use super::*;

    /// Notes the letters. The first `fails` of them are not taken.
    #[derive(Default)]
    struct Mailbox {
        fails: Mutex<usize>,
        letters: Mutex<Vec<(String, Letter)>>,
        counts: Mutex<Vec<(String, Count)>>,
    }

    impl Post for Mailbox {
        fn send(&self, to: String, letter: Letter) -> BoxFuture<'static, Result<(), String>> {
            let mut fails = self.fails.lock().unwrap();
            let result = if *fails > 0 {
                *fails -= 1;
                Err("full".into())
            } else {
                self.letters.lock().unwrap().push((to, letter));
                Ok(())
            };
            std::future::ready(result).boxed()
        }

        fn awaits(&self, agent: String, others: Count) -> BoxFuture<'static, ()> {
            self.counts.lock().unwrap().push((agent, others));
            std::future::ready(()).boxed()
        }
    }

    struct Scene {
        post: Arc<Mailbox>,
        updates: EventBus,
        followers: Followers,
        storage: Arc<Storage>,
        _folder: TestFolder,
    }

    impl Scene {
        async fn new(agents: &[&Agent]) -> Self {
            let folder = TestFolder::new();
            let storage = Arc::new(Storage::open(&folder.0).unwrap());
            let (post, updates) = (Arc::new(Mailbox::default()), EventBus::default());
            let seen = agents
                .iter()
                .map(|&agent| Seen::new(agent.clone().into(), None, vec![]));
            let followers = Followers::start(
                seen.collect(),
                "here".into(),
                Arc::clone(&storage),
                &updates,
                Arc::<Mailbox>::clone(&post),
            );
            Self {
                post,
                updates,
                followers: followers.unwrap(),
                storage,
                _folder: folder,
            }
        }

        async fn follow(&self, follower: &str, followed: &str) -> Following {
            let follow = Follow {
                follower: follower.into(),
                followed: followed.into(),
                ..Follow::default()
            };
            self.followers.follow(follow).await.unwrap().unwrap()
        }

        fn news(&self, agent: &Agent, turn: &str, news: ConversationEvent) {
            self.updates.publish(DaemonEvent::Stream(Box::new(Stream {
                agent: agent.id.clone(),
                provider: "p".into(),
                turn: Some(turn.into()),
                at: "now".into(),
                news,
            })));
        }

        fn row(&self, agent: &Agent, turn: &str, item: Item) {
            let (seq, epoch) = (1, "e".into());
            self.news(
                agent,
                turn,
                ConversationEvent::Row {
                    item,
                    seq,
                    epoch,
                    retirements: 0,
                },
            );
        }

        /// Runs a turn as a live agent does. `begin` is what the turn is about.
        fn turn(&self, agent: &mut Agent, turn: &str, begin: Item) {
            let shows = |agent: &Agent| {
                self.updates
                    .publish(DaemonEvent::Agent(agent.clone().into()));
            };
            agent.start(turn.into(), "now").unwrap();
            shows(agent);
            self.news(agent, turn, ConversationEvent::Started);
            self.row(agent, turn, begin);
            for text in ["wrong", turn, " done"] {
                // The words of one message come in pieces.
                let id = if text == "wrong" { "1" } else { "2" };
                let (text, message_id) = (text.into(), Some(id.into()));
                self.row(agent, turn, Item::AssistantMessage { text, message_id });
            }
            let outcome = Outcome::Completed {
                usage: None,
                metrics: vec![],
            };
            assert!(agent.end(turn, &outcome, "now"));
            shows(agent);
            let ended = ConversationEvent::Ended {
                outcome,
                metrics: vec![],
                next_turn: false,
            };
            self.news(agent, turn, ended);
        }

        /// The letters since the last call, once everything is done.
        async fn letters(&self) -> Vec<(String, Letter)> {
            for _ in 0..4 {
                self.followers.call(|_| ()).await.unwrap();
                tokio::task::yield_now().await;
            }
            std::mem::take(&mut *self.post.letters.lock().unwrap())
        }
    }

    fn agent(id: &str) -> Agent {
        let plan = Plan {
            id: id.into(),
            title: Some(id.to_uppercase()),
            ..Plan::default()
        };
        let mut agent = Agent::new(plan, Session::default(), "then");
        agent.ready("then");
        agent
    }

    fn asked() -> Item {
        Item::UserMessage {
            text: "do it".into(),
            message_id: None,
            client_message_id: None,
            images: vec![],
        }
    }

    #[tokio::test]
    async fn a_follower_gets_a_letter_for_each_turn() {
        let (a, mut b) = (agent("a"), agent("b"));
        let scene = Scene::new(&[&a, &b]).await;
        let following = scene.follow("a", "b").await;
        for turn in ["1", "2"] {
            scene.turn(&mut b, turn, asked());
            let letters = scene.letters().await;
            assert_eq!(letters.len(), 1, "{letters:?}");
            let (to, letter) = &letters[0];
            assert_eq!(to, "a");
            assert_eq!(letter.id, format!("{}:idle:{turn}", following.id));
            assert_eq!(
                letter.text,
                format!(
                    "Agent b (B) finished.\n\nServer: here\n\n<agent-response>\n{turn} done\n\
                     </agent-response>"
                )
            );
        }
        let saved = scene.storage.subscriptions.all().unwrap();
        assert_eq!(saved[0].last.as_deref(), Some("2"));
        assert!(scene.followers.unfollow("a".into(), "b".into(), None).await);
        scene.letters().await;
        let counts = scene.post.counts.lock().unwrap().clone();
        assert_eq!(
            counts.last(),
            Some(&("a".into(), Count::default())),
            "{counts:?}"
        );
        let one = Count { all: 1, here: 1 };
        assert!(counts.contains(&("a".into(), one)), "{counts:?}");
        assert!(scene.storage.subscriptions.all().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_agent_is_done_when_its_work_in_the_background_is() {
        let (a, mut b) = (agent("a"), agent("b"));
        let scene = Scene::new(&[&a, &b]).await;
        scene.follow("a", "b").await;
        let work = Work {
            id: "1".into(),
            kind: "shell".into(),
            description: None,
            command: None,
            can_stop: false,
        };
        assert!(b.works_on(vec![work], "then", String::new));
        scene.turn(&mut b, "1", asked());
        assert_eq!(scene.letters().await, []);
        assert!(b.works_on(vec![], "now", String::new));
        // As a live agent tells it.
        scene.updates.publish(DaemonEvent::Background {
            agent: "b".into(),
            items: vec![],
        });
        scene.updates.publish(DaemonEvent::Agent(b.into()));
        let letters = scene.letters().await;
        assert_eq!(letters.len(), 1, "{letters:?}");
        assert!(letters[0].1.text.contains("1 done"));
    }

    #[tokio::test]
    async fn an_agent_is_not_done_while_it_follows_a_pull_request() {
        let (a, mut b) = (agent("a"), agent("b"));
        let scene = Scene::new(&[&a, &b]).await;
        scene.follow("a", "b").await;
        let watch = Watch {
            url: "https://github.com/a/b/pull/1".into(),
            description: "a/b #1".into(),
            since: "then".into(),
            token: "secret".into(),
        };
        assert!(b.has_errands(Errands::Watches, vec![watch.into()]));
        scene.turn(&mut b, "1", asked());
        assert_eq!(scene.letters().await, []);
        assert!(b.has_errands(Errands::Watches, vec![]));
        scene.updates.publish(DaemonEvent::Agent(b.into()));
        assert_eq!(scene.letters().await.len(), 1);
    }

    #[tokio::test]
    async fn an_answer_to_news_is_no_news() {
        let (a, mut b, c) = (agent("a"), agent("b"), agent("c"));
        let scene = Scene::new(&[&a, &b, &c]).await;
        scene.follow("a", "b").await;
        scene.follow("c", "b").await;
        let back = scene.follow("b", "a").await;
        let call = json!({
            "callId": format!("{LETTER}{}:idle:9", back.id), "name": "agent_finished",
            "status": "completed", "error": null, "detail": {},
        });
        let call: ToolCall = serde_json::from_value(call).unwrap();
        scene.turn(&mut b, "1", call.clone().into());
        let letters = scene.letters().await;
        let to: Vec<_> = letters.iter().map(|(to, _)| &**to).collect();
        assert_eq!(to, ["c"]);

        let message = ToolCall {
            name: "agent_message".into(),
            ..call
        };
        scene.turn(&mut b, "2", message.into());
        assert_eq!(scene.letters().await.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_letter_is_sent_again_until_it_arrives() {
        let (a, mut b) = (agent("a"), agent("b"));
        let scene = Scene::new(&[&a, &b]).await;
        scene.follow("a", "b").await;
        *scene.post.fails.lock().unwrap() = 2;
        scene.turn(&mut b, "1", asked());
        assert_eq!(scene.letters().await, []);
        tokio::time::sleep(RETRY * 4).await;
        assert_eq!(scene.letters().await.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_question_waits_while_a_plugin_may_answer_it() {
        let (a, mut b, c) = (agent("a"), agent("b"), agent("c"));
        let scene = Scene::new(&[&a, &b, &c]).await;
        scene.followers.hold_questions(|| true);
        scene.follow("a", "b").await;
        let request = |id: &str| -> Request {
            let request = json!({"id": id, "provider": "codex", "name": "shell", "kind": "tool"});
            serde_json::from_value(request).unwrap()
        };
        b.start("1".into(), "now").unwrap();
        scene.news(&b, "1", ConversationEvent::Started);
        for id in ["answered", "open"] {
            b.ask(request(id), "now");
            scene.updates.publish(DaemonEvent::Agent(b.clone().into()));
            let asked = ConversationEvent::Asked(Box::new(request(id)));
            scene.news(&b, "1", asked);
        }
        b.answered("answered", "now").unwrap();
        scene.updates.publish(DaemonEvent::Agent(b.clone().into()));
        let answer = json!({"behavior": "allow"});
        let answered = ConversationEvent::Answered {
            request: "answered".into(),
            answer: serde_json::from_value(answer).unwrap(),
        };
        scene.news(&b, "1", answered);
        // Somebody who only looks now has to wait too.
        scene.follow("c", "b").await;
        assert_eq!(scene.letters().await, []);
        tokio::time::sleep(GRACE + RETRY).await;
        let letters = scene.letters().await;
        let to: BTreeSet<_> = letters.iter().map(|(to, _)| &**to).collect();
        assert_eq!((letters.len(), to), (2, BTreeSet::from(["a", "c"])));
        let is_open = |(_, letter): &(String, Letter)| letter.text.contains("\"open\"");
        assert!(letters.iter().all(is_open), "{letters:?}");
    }

    /// Notes who is watched.
    #[derive(Default)]
    struct Tower(Mutex<Vec<(String, String, Show)>>);

    impl Lookout for Tower {
        fn watch(&self, server: String, agent: String, show: Show) -> BoxFuture<'static, ()> {
            self.0.lock().unwrap().push((server, agent, show));
            std::future::pending().boxed()
        }
    }

    #[tokio::test]
    async fn an_agent_on_another_daemon_is_watched_while_somebody_follows_it() {
        let a = agent("a");
        let scene = Scene::new(&[&a]).await;
        let follow = Follow {
            follower: "a".into(),
            followed: "b".into(),
            server: Some("there".into()),
            beginning: Beginning {
                active: true,
                first: false,
            },
            ..Follow::default()
        };
        let following = scene.followers.follow(follow).await.unwrap().unwrap();
        let tower = Arc::new(Tower::default());
        scene.followers.look_out(Arc::<Tower>::clone(&tower));
        scene.letters().await;
        let (server, watched, show) = tower.0.lock().unwrap().remove(0);
        assert_eq!((&*server, &*watched), ("there", "b"));
        let far = Count { all: 1, here: 0 };
        assert_eq!(*scene.post.counts.lock().unwrap(), [("a".into(), far)]);
        show(FarEvent::Removed);
        let letters = scene.letters().await;
        assert_eq!(letters.len(), 1, "{letters:?}");
        let letter = &letters[0].1;
        assert_eq!(letter.id, format!("{}:host-removed", following.id));
        let Some(Sender::Notice(from, _)) = &letter.sender else {
            panic!("{letter:?}");
        };
        assert_eq!(from.server.as_deref(), Some("there"));
        assert!(scene.storage.subscriptions.all().unwrap().is_empty());
        let watched = |desk: &mut Desk| desk.watched.len();
        assert_eq!(scene.followers.call(watched).await, Some(0));
    }
}
