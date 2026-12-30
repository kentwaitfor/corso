//! The one queue of messages to a client. Answers and updates share it, so that they arrive in
//! the order in which they happened.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::ws::Message;
use corso_browser_tools::Registration;
use corso_core::agents::notices::Presence;
use corso_events::{Event, EventBus, Snapshot};
use corso_protocol::{
    CreationSnapshotKind, DaemonFrame, SessionEventSubscription as SessionEvent,
    SessionOutboundMessage, encode,
};
use corso_workspaces::Directory;
use tokio::sync::{Notify, mpsc, oneshot};
use uuid::Uuid;

use super::lists::List;
use super::load::Working;
use super::parcels::{Departures, Done, Parcels};
use super::pieces::Pieces;
use super::provider_requests::{Form, Old};
use super::server_info::session;
use super::sessions::Session;
use super::written::Written;
use super::{Daemon, projectless, wire};

mod agents;
mod archives;
mod checkouts;
mod conversations;
mod creations;
mod host;
mod icons;
mod labels;
mod looks;
mod notices;
mod plugins;
mod programs;
mod setups;
mod terminals;
mod workspaces;

pub use agents::WantedAgents;
pub use looks::Looks;
pub use terminals::{NoSlot, TerminalFilter, WantedTerminals};

/// What tells the user to look at something.
const NOTICES: [SessionEvent; 3] = [
    SessionEvent::AgentAttentionRequired,
    SessionEvent::TerminalAttentionRequired,
    SessionEvent::PluginNotification,
];

/// A message was over [`wire::LARGEST`] and did not go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Logical message too large")]
pub struct TooLarge {
    /// Its length as JavaScript counts it, or a part of it that is too long for Paseo already.
    pub letters: usize,
}

pub enum Outgoing {
    Text(Waiting<String>),
    /// A page of a conversation, which can be long.
    Page(Waiting<Pieces>),
    /// What a terminal shows.
    Frame(Waiting<Vec<u8>>),
    Update(Arc<Event>),
    /// Bytes, and whom to tell when they are out.
    Bytes(Vec<u8>, oneshot::Sender<()>),
    /// A message between a client and another daemon, and what happens once it is out.
    Passed(Waiting<Option<Message>>, Done),
    /// Answered when its turn comes, with the text of the request.
    List(Box<List>, String, Working),
}

/// A message that waits until the daemon gets to it. It counts as waiting until this is dropped.
pub struct Waiting<T> {
    what: T,
    size: usize,
    all: Arc<AtomicUsize>,
}

impl<T: Default> Waiting<T> {
    /// `None` if too much waits already.
    fn new(what: T, size: usize, all: &Arc<AtomicUsize>) -> Option<Self> {
        let one = Self {
            what,
            size,
            all: Arc::clone(all),
        };
        let before = all.fetch_add(size, Ordering::Relaxed);
        (before + size <= wire::LARGEST).then_some(one)
    }

    /// Leaves the message empty. It still counts.
    pub fn take(&mut self) -> T {
        std::mem::take(&mut self.what)
    }
}

impl<T> Drop for Waiting<T> {
    fn drop(&mut self) {
        self.all.fetch_sub(self.size, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct Outbox {
    /// How many bytes wait here.
    waiting: Arc<AtomicUsize>,
    /// How many are on their way.
    leaving: Arc<AtomicUsize>,
    /// Told once if the client is too far behind.
    behind: Arc<Notify>,
    /// The name of this connection.
    pub id: Uuid,
    pub session: Arc<Session>,
    /// How it wants lists of providers.
    pub form: Form,
    queue: mpsc::UnboundedSender<Outgoing>,
    wanted: Arc<Mutex<Wanted>>,
    icons: Arc<Mutex<HashMap<String, icons::Told>>>,
    /// Told when the client may look at another workspace.
    looks: Arc<Notify>,
}

/// What the client asked to hear about.
#[derive(Default)]
struct Wanted {
    agents: Vec<WantedAgents>,
    timelines: Vec<(String, HashSet<String>)>,
    workspaces: Vec<workspaces::WantedWorkspaces>,
    /// The workspaces that come back just now.
    returning: HashSet<String>,
    /// The new workspaces whose first agent is about to start.
    expecting: HashSet<String>,
    queues: Vec<conversations::WantedQueue>,
    heads: Vec<archives::WantedHead>,
    events: Vec<(String, Vec<SessionEvent>)>,
    /// The subscriptions to notices that may also notify the user, and what the notices are about.
    notifying: Vec<(String, SessionEvent)>,
    /// Where the user is, once the client has said it.
    presence: Option<Presence>,
    /// The address for messages, if the client is on a phone.
    phone: Option<String>,
    /// Creations, by kind and by the key that the client gave them.
    creations: Vec<(String, CreationSnapshotKind, String)>,
    setups: Vec<setups::WantedSetup>,
    programs: Vec<programs::WantedProgram>,
    /// Lists of clients, and whether they have programs too.
    clients: Vec<(String, bool)>,
    /// Lists of daemons on other machines.
    hosts: Vec<String>,
    /// Lists of tunnels.
    tunnels: Vec<String>,
    /// The web pages that the client offers to agents. It has them until this is dropped.
    browsers: Vec<(String, Registration)>,
    /// Copies of the labels, and the last change that each one has.
    labels: Vec<(String, u64)>,
    /// Dropped when the client wants no more news of a file.
    files: Vec<(String, oneshot::Sender<()>)>,
    /// The same for news from plugins.
    plugins: Vec<(String, oneshot::Sender<()>)>,
    /// Lists of terminals.
    terminals: Vec<WantedTerminals>,
    /// The terminals that the client shows.
    shown: terminals::Shown,
    /// The same for changed lines. The number marks the bytes that belong to them.
    diffs: Vec<(String, Option<u8>, oneshot::Sender<()>)>,
}

pub struct Inbox {
    pub queue: mpsc::UnboundedReceiver<Outgoing>,
    /// Told once if the client is too far behind.
    pub behind: Arc<Notify>,
}

impl Outbox {
    pub fn new(updates: &EventBus, session: Arc<Session>, form: Form) -> (Self, Inbox) {
        let (queue, receiver) = mpsc::unbounded_channel();
        let behind = Arc::new(Notify::new());
        let listener = queue.downgrade();
        updates.listen(move |update| {
            // The connection owns the queue. Without it there is nobody to tell.
            let Some(queue) = listener.upgrade() else {
                return false;
            };
            queue.send(Outgoing::Update(Arc::clone(update))).is_ok()
        });
        let outbox = Self {
            id: Uuid::new_v4(),
            session,
            form,
            queue,
            waiting: Arc::default(),
            leaving: Arc::default(),
            behind: Arc::clone(&behind),
            wanted: Arc::default(),
            icons: Arc::default(),
            looks: Arc::clone(&updates.looks),
        };
        (
            outbox,
            Inbox {
                queue: receiver,
                behind,
            },
        )
    }

    /// Waits for space. If the client is gone, the message has nowhere to go and is dropped.
    pub async fn send(&self, message: SessionOutboundMessage) {
        self.frame(session(message)).await;
    }

    /// The message as this client knows it. `None` if it has no right to hear it.
    pub fn fit(&self, mut frame: DaemonFrame) -> Option<DaemonFrame> {
        if let DaemonFrame::Session(session) = &mut frame {
            if !self.form.rows.fit(&mut session.message) {
                return None;
            }
            if !self.session.rights().allow_answer(&session.message) {
                return None;
            }
            if !self.form.projectless {
                projectless::leave_out(&mut session.message);
            }
        }
        Some(frame)
    }

    /// Sends a message, unless the client has no right to hear it.
    pub async fn frame(&self, frame: DaemonFrame) {
        // It is in the log. Paseo tells the client only about conversations.
        let _ = self.offer(frame).await;
    }

    /// The same, for messages whose client has to learn that they are too large.
    pub async fn offer(&self, frame: DaemonFrame) -> Result<(), TooLarge> {
        let Some(text) = self.write(frame) else {
            return Ok(());
        };
        if text.len() > wire::LARGEST {
            let letters = text.encode_utf16().count();
            tracing::error!(letters, "a message is too large");
            return Err(TooLarge { letters });
        }
        let size = text.len();
        self.put(Waiting::new(text, size, &self.waiting).map(Outgoing::Text));
        Ok(())
    }

    /// Sends a page of a conversation whose entries are written already.
    pub async fn offer_page(&self, frame: DaemonFrame, entries: Written) -> Result<(), TooLarge> {
        let Some(frame) = self.write(frame) else {
            return Ok(());
        };
        let page = entries.within(&frame).inspect_err(|error| {
            tracing::error!(letters = error.letters, "a message is too large");
        })?;
        let size = page.len();
        self.put(Waiting::new(page, size, &self.waiting).map(Outgoing::Page));
        Ok(())
    }

    /// The text of a message. `None` if there is nothing to send.
    fn write(&self, frame: DaemonFrame) -> Option<String> {
        let frame = self.fit(frame)?;
        self.session.load.goes(&frame, self.held());
        let written = encode(&frame);
        written
            .inspect_err(|error| tracing::error!(%error, "a message does not fit the protocol"))
            .ok()
    }

    /// `None` stands for a message that is too much for a client that is far behind.
    fn put(&self, message: Option<Outgoing>) {
        match message {
            Some(message) => {
                let _ = self.queue.send(message);
            }
            None => self.behind.notify_one(),
        }
    }

    /// Returns when the bytes are out, or `false` if the client is gone.
    pub async fn bytes(&self, bytes: Vec<u8>) -> bool {
        let (sender, out) = oneshot::channel();
        let sent = self.queue.send(Outgoing::Bytes(bytes, sender));
        sent.is_ok() && out.await.is_ok()
    }

    /// Passes on a message that is not from this daemon.
    pub async fn pass(&self, message: Message, done: Done) {
        let size = match &message {
            Message::Text(text) => text.len(),
            Message::Binary(bytes) => bytes.len(),
            _ => 0,
        };
        let waiting = Waiting::new(Some(message), size, &self.waiting);
        self.put(waiting.map(|message| Outgoing::Passed(message, done)));
    }

    /// How many bytes the client has not taken yet.
    pub fn held(&self) -> usize {
        self.waiting.load(Ordering::Relaxed) + self.leaving.load(Ordering::Relaxed)
    }

    /// The way out for what is ready.
    pub fn parcels(&self) -> (Parcels, Departures) {
        Parcels::new(Arc::clone(&self.leaving), Arc::clone(&self.behind))
    }

    /// Waits until the client is gone.
    pub async fn gone(&self) {
        self.queue.closed().await;
    }

    /// Tells only this client how an agent is, after what it hears already.
    pub fn as_saved(&self, agent: Snapshot) {
        let update = Event::AsSaved(agent);
        let _ = self.queue.send(Outgoing::Update(Arc::new(update)));
    }

    pub async fn list(&self, list: List, text: String, working: Working) {
        let list = Outgoing::List(Box::new(list), text, working);
        let _ = self.queue.send(list);
    }

    /// Old clients have one subscription of a kind, and change it by asking for another one.
    fn make_room<T>(&self, subscriptions: &mut Vec<T>) {
        if self.form.old.is_some() {
            subscriptions.clear();
        }
    }

    pub fn follow_events(&self, subscription: String, events: Vec<SessionEvent>, notifies: bool) {
        let mut wanted = self.wanted();
        self.make_room(&mut wanted.events);
        for event in NOTICES {
            if notifies && events.contains(&event) {
                wanted.notifying.push((subscription.clone(), event));
            }
        }
        wanted.events.push((subscription, events));
        drop(wanted);
        self.looks_elsewhere();
    }

    pub fn offer_browser(&self, subscription: String, registration: Registration) {
        let mut wanted = self.wanted();
        self.make_room(&mut wanted.browsers);
        wanted.browsers.push((subscription, registration));
    }

    /// The names under which the client offers web pages.
    pub fn offered_browsers(&self) -> Vec<String> {
        let wanted = self.wanted();
        wanted.browsers.iter().map(|(id, _)| id.clone()).collect()
    }

    /// How many subscriptions the client has, and to how many kinds of things.
    pub fn followed(&self) -> (usize, usize) {
        let wanted = self.wanted();
        let kinds = [
            wanted.agents.len(),
            wanted.timelines.len(),
            wanted.workspaces.len(),
            wanted.queues.len(),
            wanted.heads.len(),
            wanted.events.len(),
            wanted.creations.len(),
            wanted.setups.len(),
            wanted.programs.len(),
            wanted.clients.len(),
            wanted.hosts.len(),
            wanted.tunnels.len(),
            wanted.browsers.len(),
            wanted.files.len(),
            wanted.plugins.len(),
            wanted.terminals.len(),
            wanted.shown.count(),
            wanted.labels.len(),
            wanted.diffs.len(),
        ];
        let used = kinds.iter().filter(|count| **count > 0);
        (kinds.iter().sum(), used.count())
    }

    /// What it returns ends when the client wants no more news under this name.
    pub fn follow_file(&self, subscription: String) -> oneshot::Receiver<()> {
        let (wanted, ended) = oneshot::channel();
        let files = &mut self.wanted().files;
        files.retain(|(id, _)| *id != subscription);
        files.push((subscription, wanted));
        ended
    }

    /// The same for changed lines that come as messages.
    pub fn follow_diff(&self, subscription: String) -> oneshot::Receiver<()> {
        let (wanted, ended) = oneshot::channel();
        let diffs = &mut self.wanted().diffs;
        diffs.retain(|(id, ..)| *id != subscription);
        diffs.push((subscription, None, wanted));
        ended
    }

    /// The same for changed lines that come as bytes, with the number that marks them. `None` if all
    /// numbers are in use.
    pub fn follow_diff_bytes(&self, subscription: String) -> Option<(u8, oneshot::Receiver<()>)> {
        let (wanted, ended) = oneshot::channel();
        let diffs = &mut self.wanted().diffs;
        let is_free = |slot: &u8| diffs.iter().all(|(_, used, _)| *used != Some(*slot));
        let slot = (0..=u8::MAX).find(is_free)?;
        diffs.push((subscription, Some(slot), wanted));
        Some((slot, ended))
    }

    pub fn release(&self, subscription: &str) {
        let mut wanted = self.wanted();
        wanted.agents.retain(|one| one.subscription != subscription);
        wanted.queues.retain(|one| one.subscription != subscription);
        wanted.heads.retain(|one| one.subscription != subscription);
        wanted.events.retain(|(id, _)| id != subscription);
        wanted.notifying.retain(|(id, _)| id != subscription);
        wanted.creations.retain(|(id, ..)| id != subscription);
        wanted.setups.retain(|one| one.subscription != subscription);
        wanted
            .programs
            .retain(|one| one.subscription != subscription);
        wanted.clients.retain(|(id, _)| id != subscription);
        wanted.hosts.retain(|id| id != subscription);
        wanted.tunnels.retain(|id| id != subscription);
        wanted.browsers.retain(|(id, _)| id != subscription);
        wanted.timelines.retain(|(id, _)| id != subscription);
        wanted.files.retain(|(id, _)| id != subscription);
        wanted.plugins.retain(|(id, _)| id != subscription);
        wanted.terminals.retain(|one| one.id != subscription);
        wanted.shown.leave(|one| one.subscription == subscription);
        wanted.labels.retain(|(id, _)| id != subscription);
        wanted.diffs.retain(|(id, ..)| id != subscription);
        wanted
            .workspaces
            .retain(|wanted| wanted.subscription != subscription);
        drop(wanted);
        self.looks_elsewhere();
    }

    /// The messages an update becomes for this client, one for each subscription.
    pub async fn messages(&self, update: &Event, daemon: &Daemon) -> Vec<DaemonFrame> {
        let mut messages = self.usual(update, daemon).await;
        messages.extend(self.archived(update, daemon).await);
        messages
    }

    async fn usual(&self, update: &Event, daemon: &Daemon) -> Vec<DaemonFrame> {
        match update {
            Event::Agent(agent) | Event::AsSaved(agent) => {
                let is_saved = matches!(update, Event::AsSaved(_));
                let mut messages = self.agent(agent, is_saved, daemon).await;
                // A workspace shows what its agents do.
                if let Some(workspace) = &agent.workspace_id {
                    messages.extend(self.workspace(workspace, daemon).await);
                }
                messages
            }
            Event::Removed { agent, workspace } => {
                let mut messages = self.removed(agent, daemon).await;
                if let Some(workspace) = workspace {
                    messages.extend(self.workspace(workspace, daemon).await);
                }
                messages
            }
            Event::Checkout(folder) => self.checkout(folder, daemon),
            Event::Workspace(id) => self.workspace(id, daemon).await,
            Event::Expects(id) => {
                self.wanted().expecting.insert(id.clone());
                vec![]
            }
            Event::Returns(id) => {
                self.wanted().returning.insert(id.clone());
                vec![]
            }
            Event::Returned(id) => {
                self.wanted().returning.remove(id);
                vec![]
            }
            Event::Project(id) => self.project(id, daemon).await,
            Event::ProjectRemoved {
                project,
                workspaces,
            } => self.removed_project(project, workspaces, daemon).await,
            Event::Label(news) => self.label(news),
            Event::Queue { agent, .. } => self.queue(agent, daemon).await,
            // These are for plugins.
            Event::AgentMade(_)
            | Event::AgentClosed(_)
            | Event::WorkspaceMade(_)
            | Event::WorkspaceLeft(_) => vec![],
            // These are for agents that follow other agents.
            Event::Message { .. }
            | Event::Leaves(_)
            | Event::Stays(_)
            | Event::Left(_)
            | Event::Missed(_) => vec![],
            Event::Settings => self.settings(daemon),
            Event::Providers(offer) => self.providers(offer),
            Event::Mark(_) => Vec::new(),
            Event::Terminals { cwd } => self.terminals(cwd, daemon).await,
            Event::ScriptTerminals => self.all_terminals(daemon).await,
            Event::Scripts(workspace) => self.scripts(workspace, daemon).await,
            Event::ProjectConfig(folder) => {
                let places = daemon.workspaces.places().await;
                let mut messages = vec![];
                for workspace in places.in_folder(folder) {
                    messages.extend(self.workspace(workspace, daemon).await);
                }
                messages
            }
            Event::TerminalNotice(notice) => self.terminal_notice(notice, daemon).await,
            Event::Password => self.password(daemon),
            Event::Retired(retired) => self.retired(retired, daemon).await,
            Event::Clients => self.client_list(daemon),
            Event::Hosts => self.host_list(daemon),
            Event::Tunnel(tunnel) => self.tunnel(tunnel, daemon).await,
            Event::Plugin(id) => self.plugin(id),
            Event::PluginNotice(notice, told) => self.plugin_notice(notice, *told, daemon),
            Event::PluginSettings { plugin, settings } => self.plugin_settings(plugin, settings),
            Event::Creation(at) => self.creation(at),
            Event::Setup(news) => self.setup(news),
            Event::Program(news) => self.program(news),
            Event::Notice(notice) => match self.form.old {
                Some(old) => self.old_notice(old, notice, daemon).await,
                None => self.notice(notice, daemon),
            },
            Event::Background { agent, items } => self.background(agent, items),
            Event::Subagent(update) => self.subagent(update, daemon).await,
            Event::Stream(news) => self.stream(news),
        }
    }

    /// The names of the subscriptions to an event. Old clients get it once, without a name.
    fn followers(&self, event: SessionEvent) -> Vec<Option<String>> {
        let wanted = self.wanted();
        let wanted = wanted.events.iter();
        let mut wanted = wanted.filter(|(_, events)| events.contains(&event));
        match self.form.old {
            None => wanted.map(|(id, _)| Some(id.clone())).collect(),
            Some(old) if wanted.next().is_some() || old.gets(event) => vec![None],
            Some(_) => vec![],
        }
    }

    fn wanted(&self) -> std::sync::MutexGuard<'_, Wanted> {
        // Every change to the lists is a single step, so they are whole after a panic.
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Old {
    /// Whether it gets an event that it did not ask for.
    fn gets(self, event: SessionEvent) -> bool {
        match event {
            SessionEvent::ProjectUpdate => self.knows_projects && !self.asks_for_events,
            SessionEvent::AgentPermissionRequest
            | SessionEvent::AgentPermissionResolved
            | SessionEvent::ProvidersSnapshotUpdate => !self.asks_for_events,
            SessionEvent::AgentProviderSubagentsUpdate => self.knows_subagents,
            SessionEvent::ActivityLog
            | SessionEvent::CheckoutStatusUpdate
            | SessionEvent::ScriptStatusUpdate
            | SessionEvent::StatusDaemonConfigChanged
            | SessionEvent::StatusServerInfo
            | SessionEvent::WorkspaceSetupProgress => true,
            // The daemon has no other events yet that such clients get unasked.
            _ => false,
        }
    }
}

pub async fn placement(
    workspaces: &Directory,
    workspace: Option<&str>,
) -> Option<corso_protocol::ProjectPlacementPayload> {
    let entry = workspaces.find(workspace?).await?;
    super::describe::placement(&entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_clients_that_ask_for_it_get_the_log() {
        let updates = EventBus::default();
        let (outbox, mut inbox) = Outbox::new(&updates, Session::of("c"), Form::default());
        outbox.follow_events(
            "other".into(),
            vec![SessionEvent::AgentPermissionRequest],
            false,
        );
        outbox.log("unheard").await;
        assert!(inbox.queue.try_recv().is_err());

        outbox.follow_events("mine".into(), vec![SessionEvent::ActivityLog], false);
        outbox.log("no such agent").await;
        let Ok(Outgoing::Text(mut text)) = inbox.queue.try_recv() else {
            panic!("nothing was logged");
        };
        let log: serde_json::Value = serde_json::from_str(&text.take()).unwrap();
        let payload = &log["message"]["payload"];
        assert_eq!(payload["subscriptionId"], "mine");
        assert_eq!(payload["content"], "no such agent");
        assert!(inbox.queue.try_recv().is_err());
    }

    #[test]
    fn an_old_client_has_one_subscription_of_a_kind() {
        for (old, expected) in [(Some(Old::default()), 2), (None, 4)] {
            let form = Form {
                old,
                ..Form::default()
            };
            let (outbox, _inbox) = Outbox::new(&EventBus::default(), Session::of("c"), form);
            for name in ["first", "second"] {
                outbox.follow_timelines(name.into(), HashSet::new());
                outbox.follow_events(name.into(), vec![SessionEvent::ActivityLog], false);
            }
            assert_eq!(outbox.followed(), (expected, 2));
            let last = outbox.wanted().timelines.pop();
            assert_eq!(last.map(|(name, _)| name).as_deref(), Some("second"));
        }
    }

    #[test]
    fn what_waits_is_counted_until_it_is_gone() {
        let all = Arc::default();
        let half = || {
            let size = wire::LARGEST / 2 + 1;
            Waiting::new("a".repeat(size), size, &all)
        };
        let first = half();
        assert!(first.is_some() && half().is_none());
        drop(first);
        assert!(half().is_some());
    }
}
