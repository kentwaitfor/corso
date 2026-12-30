//! A plugin that runs: getting it ready, its connection to the daemon as a client, and calls to it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use crate::listeners::Listeners;
use crate::messages::{
    Content, Frame, FromPlugin, Initialize, OfSubscription, OfTunnel, Ready, ToPlugin, TunnelOffer,
};
use crate::notifications::Notifier;
use crate::process::{Launch, News, Process, Stream};
use crate::providers::wire::ToProvider;
use crate::providers::{Connections, Way};
use crate::sessions::{NotAttached, PluginId, Server};
use crate::subscriptions::Subscription;
use crate::tunnels::Door;
use crate::worktrees::{ManagerOffer, Task};
use corso_core::program_updates::Piece;
use corso_tunnels::TunnelProvider;

/// How long a plugin has to get ready, and to answer a call.
const LIMIT: Duration = Duration::from_secs(30);
/// How long a tool of an agent can take.
const TOOL_LIMIT: Duration = Duration::from_secs(10 * 60);
/// How long a plugin that did not get ready has to end.
const LAST_CHANCE: Duration = Duration::from_secs(2);

/// Why a plugin did not start, in Paseo's words.
#[derive(Debug, thiserror::Error)]
pub enum NotStarted {
    #[error(transparent)]
    System(#[from] std::io::Error),
    #[error(transparent)]
    NotAttached(#[from] NotAttached),
    #[error("Plugin {0} did not initialize")]
    TooSlow(PluginId),
    #[error("Plugin {0} exited during initialization")]
    Ended(PluginId),
    #[error("Plugin {0} sent an invalid message: {1}")]
    Unreadable(PluginId, crate::messages::Unreadable),
    /// What the plugin itself says.
    #[error("{0}")]
    Refused(String),
}

/// Why a call has no answer, in Paseo's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoAnswer {
    #[error("Plugin {0} does not contribute RPC {1}")]
    Unknown(PluginId, String),
    #[error("Plugin {0} does not contribute subscription {1}")]
    UnknownSubscription(PluginId, String),
    #[error("Plugin RPC timed out: {0}.{1}")]
    TooSlow(PluginId, String),
    #[error("Plugin process exited: {0}")]
    Ended(PluginId),
    /// The daemon stopped it.
    #[error("Plugin stopped: {0}")]
    Stopped(PluginId),
    /// What the plugin itself says.
    #[error("{0}")]
    Failed(String),
}

/// What is to be kept of a plugin while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// It printed this, which can end in the middle of a line.
    Printed(Stream, Vec<u8>),
    /// A line for its log that is not from the plugin.
    Line(Stream, String),
    /// It has other tunnel providers than before.
    Tunnels,
    /// These settings of its own are not as before.
    Settings(String),
    /// Always the last one.
    Ended,
}

/// It ends when this is dropped.
#[derive(Debug)]
pub struct Plugin {
    pub id: PluginId,
    /// What it brings, except for its tunnel providers, which can change.
    pub ready: Ready,
    process: Arc<Process>,
    calls: Arc<Calls>,
    offers: Arc<Mutex<Vec<TunnelOffer>>>,
    hooks: Arc<Mutex<Vec<String>>>,
    /// How it takes care of worktrees now.
    pub(crate) manager: Arc<Mutex<Option<ManagerOffer>>>,
    open_tunnels: Arc<Listeners<OfTunnel>>,
    subscriptions: Arc<Listeners<OfSubscription>>,
    /// The way to its AI providers.
    pub(crate) way: Way,
}

impl Plugin {
    /// Starts a plugin and waits until it is ready. `notes` hears of it from the start.
    pub async fn start(
        id: PluginId,
        launch: Launch,
        first: Initialize,
        server: Arc<dyn Server>,
        notes: mpsc::UnboundedSender<Note>,
    ) -> Result<Self, NotStarted> {
        let (process, mut news) = Process::start(launch)?;
        let process = Arc::new(process);
        let mut keeper = Keeper {
            id: id.clone(),
            process: Arc::downgrade(&process),
            server,
            line: None,
            notes,
            calls: Arc::default(),
            offers: Arc::default(),
            hooks: Arc::default(),
            manager: Arc::default(),
            open_tunnels: Arc::default(),
            subscriptions: Arc::default(),
            connections: Arc::default(),
            updates: Arc::default(),
            notifier: Notifier::new(Instant::now()),
        };
        let version = first.app_version.clone();
        let ready = async {
            keeper.attach()?;
            process.tell(ToPlugin::Initialize(first))?;
            let ready = timeout(LIMIT, keeper.get_ready(&mut news)).await;
            ready.map_err(|_| NotStarted::TooSlow(id.clone()))?
        };
        match ready.await {
            Ok(ready) => {
                tracing::info!(pluginId = %id, methods = ?ready.methods, "Loaded plugin");
                let calls = Arc::clone(&keeper.calls);
                let offers = Arc::clone(&keeper.offers);
                let hooks = Arc::clone(&keeper.hooks);
                let manager = Arc::clone(&keeper.manager);
                let open_tunnels = Arc::clone(&keeper.open_tunnels);
                let subscriptions = Arc::clone(&keeper.subscriptions);
                let way = Way {
                    plugin: id.clone(),
                    version,
                    process: Arc::downgrade(&process),
                    calls: Arc::clone(&calls),
                    connections: Arc::clone(&keeper.connections),
                    updates: Arc::clone(&keeper.updates),
                };
                tokio::spawn(keeper.keep(news));
                Ok(Self {
                    id,
                    ready,
                    process,
                    calls,
                    offers,
                    hooks,
                    manager,
                    open_tunnels,
                    subscriptions,
                    way,
                })
            }
            Err(error) => {
                process.terminate();
                // A plugin that hangs does not hold this up.
                let _ = timeout(LAST_CHANCE, keeper.leave()).await;
                tokio::spawn(async move {
                    let _ = timeout(LAST_CHANCE, process.has_ended()).await;
                    drop(process);
                    keeper.keep(news).await;
                });
                Err(error)
            }
        }
    }

    pub async fn invoke(&self, method: &str, input: Content) -> Result<Content, NoAnswer> {
        if !self.ready.methods.iter().any(|known| known == method) {
            return Err(NoAnswer::Unknown(self.id.clone(), method.into()));
        }
        let ask = |request| ToPlugin::Invoke {
            request,
            method: method.into(),
            input,
        };
        let answer = self
            .calls
            .ask(&self.id, &self.process, method, ask, |_| None);
        answer.await
    }

    /// Those that it has now.
    pub fn tunnel_providers(&self) -> Vec<Arc<dyn TunnelProvider>> {
        let door = Door {
            plugin: self.id.clone(),
            process: Arc::downgrade(&self.process),
            calls: Arc::clone(&self.calls),
            open: Arc::clone(&self.open_tunnels),
        };
        let offers = self.offers.lock().unwrap_or_else(PoisonError::into_inner);
        let offers = offers.iter().cloned();
        offers.map(|offer| door.provider(offer)).collect()
    }

    /// Whether the plugin wants to hear of this.
    pub fn has_hook(&self, name: &str) -> bool {
        let hooks = self.hooks.lock().unwrap_or_else(PoisonError::into_inner);
        hooks.iter().any(|hook| hook == name)
    }

    /// Tells the plugin at once, so that it hears of everything in order. What this returns waits for its answer.
    pub fn hook(
        self: Arc<Self>,
        name: &str,
        input: Value,
    ) -> impl Future<Output = Result<Content, NoAnswer>> + Send + use<> {
        let ask = |request| ToPlugin::Hook {
            request,
            name: name.into(),
            input,
        };
        let asked = self.calls.tell(&self.process, ask);
        async move {
            let forget = |request| Some(ToPlugin::CancelHook(request));
            let (id, process) = (&self.id, &self.process);
            self.calls.answer(id, process, "hook", asked?, forget).await
        }
    }

    /// Lets an agent use one of the plugin's tools. Dropping this ends the tool's work.
    pub async fn call_tool(
        &self,
        agent: Value,
        name: &str,
        input: Value,
    ) -> Result<Content, NoAnswer> {
        let ask = |request| ToPlugin::CallTool {
            request,
            agent,
            name: name.into(),
            input,
        };
        let forget = |request| Some(ToPlugin::CancelTool(request));
        let asked = self.calls.tell(&self.process, ask)?;
        self.calls
            .answer_within(
                TOOL_LIMIT,
                &self.id,
                &self.process,
                "tool.call",
                asked,
                forget,
            )
            .await
    }

    /// Asks for something to be done with a worktree. Dropping this ends the plugin's work.
    pub(crate) async fn manage(
        &self,
        task: Task,
        input: Value,
        limit: Duration,
    ) -> Result<Content, NoAnswer> {
        let ask = |request| ToPlugin::Worktree {
            request,
            task,
            input,
        };
        let forget = |request| Some(ToPlugin::CancelWorktree(request));
        let asked = self.calls.tell(&self.process, ask)?;
        let (id, process) = (&self.id, &self.process);
        self.calls
            .answer_within(limit, id, process, task.name(), asked, forget)
            .await
    }

    /// The agent does not have the plugin's tools any more.
    pub fn detach_tools(&self, agent: &str) {
        // One that ended has none either.
        let _ = self.process.tell(ToPlugin::DetachTools(agent.into()));
    }

    /// Asks for the news of this name. They end when what this returns is dropped.
    pub async fn subscribe(&self, method: &str, input: Content) -> Result<Subscription, NoAnswer> {
        if !self.ready.subscriptions.iter().any(|known| known == method) {
            return Err(NoAnswer::UnknownSubscription(
                self.id.clone(),
                method.into(),
            ));
        }
        let name = self.calls.name();
        let news = self.subscriptions.add(&name);
        let news = news.ok_or_else(|| NoAnswer::Ended(self.id.clone()))?;
        let subscription = Subscription::new(news, Arc::downgrade(&self.process));
        let ask = |request| ToPlugin::Subscribe {
            request,
            subscription: name,
            method: method.into(),
            input,
        };
        let answer = self
            .calls
            .ask(&self.id, &self.process, method, ask, |_| None);
        match answer.await {
            Ok(_) => Ok(subscription),
            Err(error) => {
                // The plugin may still begin with it if it was only too slow.
                if !matches!(error, NoAnswer::TooSlow(..)) {
                    subscription.forget();
                }
                Err(error)
            }
        }
    }

    /// Closes the connections to its AI providers. No new ones open.
    pub fn close_providers(&self) {
        let why = NoAnswer::Stopped(self.id.clone()).to_string();
        self.way.connections.retire(&self.process, &why);
    }

    /// Returns once it has ended, by itself or by force. Whoever waits for something from it learns that at once.
    pub async fn stop(&self) {
        let why = NoAnswer::Stopped(self.id.clone());
        self.subscriptions
            .end(|| OfSubscription::Over(Some(why.to_string())));
        self.close_providers();
        self.calls.end(&why);
        self.process.stop().await;
    }
}

type Answer = Result<Content, NoAnswer>;

/// A request that the plugin has already.
struct Asked {
    request: String,
    answer: oneshot::Receiver<Answer>,
}

/// Tells the plugin that nobody waits any more, if this is dropped before the answer came.
struct Waits<'a, F: FnOnce(String) -> Option<ToPlugin>> {
    calls: &'a Calls,
    process: &'a Process,
    open: Option<(String, F)>,
}

impl<F: FnOnce(String) -> Option<ToPlugin>> Drop for Waits<'_, F> {
    fn drop(&mut self) {
        if let Some((request, forget)) = self.open.take() {
            self.calls.take(&request);
            if let Some(forget) = forget(request) {
                let _ = self.process.tell(forget);
            }
        }
    }
}

/// The calls that wait for an answer.
#[derive(Debug, Default)]
pub(crate) struct Calls {
    /// `None` once no answer can come any more.
    waiting: Mutex<Option<HashMap<String, oneshot::Sender<Answer>>>>,
    count: AtomicU64,
}

impl Calls {
    fn waiting(&self) -> MutexGuard<'_, Option<HashMap<String, oneshot::Sender<Answer>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `what` is its name for the user, and `forget` tells the plugin that nobody waits any more.
    pub async fn ask(
        &self,
        plugin: &PluginId,
        process: &Process,
        what: &str,
        ask: impl FnOnce(String) -> ToPlugin,
        forget: impl FnOnce(String) -> Option<ToPlugin>,
    ) -> Result<Content, NoAnswer> {
        let asked = self.tell(process, ask)?;
        self.answer(plugin, process, what, asked, forget).await
    }

    fn tell(
        &self,
        process: &Process,
        ask: impl FnOnce(String) -> ToPlugin,
    ) -> Result<Asked, NoAnswer> {
        let (request, answer) = self.begin();
        if let Err(error) = process.tell(ask(request.clone())) {
            self.take(&request);
            return Err(NoAnswer::Failed(error.to_string()));
        }
        Ok(Asked { request, answer })
    }

    async fn answer(
        &self,
        plugin: &PluginId,
        process: &Process,
        what: &str,
        asked: Asked,
        forget: impl FnOnce(String) -> Option<ToPlugin>,
    ) -> Result<Content, NoAnswer> {
        self.answer_within(LIMIT, plugin, process, what, asked, forget)
            .await
    }

    async fn answer_within(
        &self,
        limit: Duration,
        plugin: &PluginId,
        process: &Process,
        what: &str,
        Asked { request, answer }: Asked,
        forget: impl FnOnce(String) -> Option<ToPlugin>,
    ) -> Result<Content, NoAnswer> {
        let mut waits = Waits {
            calls: self,
            process,
            open: Some((request, forget)),
        };
        let answer = timeout(limit, answer).await;
        if answer.is_ok() {
            waits.open = None;
        }
        match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(NoAnswer::Ended(plugin.clone())),
            Err(_) => Err(NoAnswer::TooSlow(plugin.clone(), what.into())),
        }
    }

    /// Lets a provider's program update itself, which can take any time. `report` gets what that prints.
    pub async fn update(
        way: &Way,
        ask: impl FnOnce(String) -> ToProvider,
        report: &(dyn Fn(Piece) + Sync),
    ) -> Result<Value, String> {
        let gone = || NoAnswer::Ended(way.plugin.clone());
        let process = way.process.upgrade().ok_or_else(|| gone().to_string())?;
        let mut pieces = None;
        let asked = way.calls.tell(&process, |request| {
            // Before the plugin hears of it, so that nothing is lost.
            pieces = way.updates.add(&request);
            ToPlugin::ToProvider(Box::new(ask(request)))
        });
        let asked = asked.map_err(|error| error.to_string())?;
        let mut pieces = pieces.ok_or_else(|| gone().to_string())?;
        let cancel = |request_id| {
            let cancel = ToProvider::CancelInstallation { request_id };
            Some(ToPlugin::ToProvider(Box::new(cancel)))
        };
        let what = "provider.installation.update";
        let answer =
            way.calls
                .answer_within(Duration::MAX, &way.plugin, &process, what, asked, cancel);
        let mut answer = std::pin::pin!(answer);
        let answer = loop {
            tokio::select! {
                biased;
                Some(piece) = pieces.next() => report(piece),
                answer = &mut answer => break answer,
            }
        };
        match answer.map_err(|error| error.to_string())? {
            Content::Json(answer) => Ok(answer.unwrap_or_default()),
            Content::Bytes(_) => Err(format!("The plugin answered {what} with bytes")),
        }
    }

    fn end(&self, why: &NoAnswer) {
        for waits in self.waiting().take().into_iter().flatten() {
            let _ = waits.1.send(Err(why.clone()));
        }
    }

    /// One that no other call or subscription has.
    fn name(&self) -> String {
        self.count.fetch_add(1, Ordering::Relaxed).to_string()
    }

    fn begin(&self) -> (String, oneshot::Receiver<Answer>) {
        let request = self.name();
        let (answer, waits) = oneshot::channel();
        if let Some(waiting) = &mut *self.waiting() {
            waiting.insert(request.clone(), answer);
        }
        (request, waits)
    }

    fn take(&self, request: &str) -> Option<oneshot::Sender<Answer>> {
        self.waiting().as_mut()?.remove(request)
    }
}

/// The plugin's connection to the daemon.
struct Line {
    /// `None` once the plugin has closed it.
    to_daemon: Option<Arc<mpsc::UnboundedSender<Frame>>>,
    /// Done once nothing is left of it on either side.
    over: tokio::task::JoinHandle<()>,
}

impl Line {
    fn is_open(&self) -> bool {
        self.to_daemon.as_ref().is_some_and(|to| !to.is_closed())
    }
}

/// Takes what comes from a plugin to where it belongs.
struct Keeper {
    id: PluginId,
    process: Weak<Process>,
    server: Arc<dyn Server>,
    line: Option<Line>,
    notes: mpsc::UnboundedSender<Note>,
    calls: Arc<Calls>,
    offers: Arc<Mutex<Vec<TunnelOffer>>>,
    hooks: Arc<Mutex<Vec<String>>>,
    manager: Arc<Mutex<Option<ManagerOffer>>>,
    open_tunnels: Arc<Listeners<OfTunnel>>,
    subscriptions: Arc<Listeners<OfSubscription>>,
    connections: Arc<Connections>,
    updates: Arc<Listeners<Piece>>,
    notifier: Notifier,
}

impl Keeper {
    fn manage(&self, offer: Option<ManagerOffer>) {
        *self.manager.lock().unwrap_or_else(PoisonError::into_inner) = offer;
    }

    fn hook(&self, names: Vec<String>) {
        *self.hooks.lock().unwrap_or_else(PoisonError::into_inner) = names;
    }

    fn offer(&self, offers: Vec<TunnelOffer>) {
        *self.offers.lock().unwrap_or_else(PoisonError::into_inner) = offers;
    }

    fn notify(&mut self, request: String, input: &Value) {
        let show = |notice| self.server.notify(notice);
        let answer = self.notifier.send(&self.id, input, Instant::now(), show);
        if let Some(process) = self.process.upgrade() {
            let _ = process.tell(ToPlugin::Notified { request, answer });
        }
    }

    fn attach(&mut self) -> Result<(), NotAttached> {
        let connection = self.server.attach(&self.id)?;
        let (mut from, closed) = (connection.from_daemon, connection.closed);
        let to_daemon = Arc::new(connection.to_daemon);
        let to = Arc::downgrade(&to_daemon);
        let process = Weak::clone(&self.process);
        let over = tokio::spawn(async move {
            while let Some(frame) = from.recv().await {
                let Some(process) = process.upgrade() else {
                    break;
                };
                if !matches!(process.hand_over(ToPlugin::Frame(frame)).await, Ok(true)) {
                    break;
                }
            }
            drop(from);
            let _ = closed.await;
            // Only now, because the plugin may say hello again at once. If it closed the connection itself, it may
            // have done that already, and must not take this for the end of its new one.
            if to.strong_count() > 0
                && let Some(process) = process.upgrade()
            {
                let _ = process.tell(ToPlugin::CloseConnection);
            }
        });
        self.line = Some(Line {
            to_daemon: Some(to_daemon),
            over,
        });
        Ok(())
    }

    /// Ends the connection to the daemon and waits until nothing is left of it.
    async fn leave(&mut self) {
        if let Some(line) = self.line.take() {
            drop(line.to_daemon);
            let _ = line.over.await;
        }
    }

    async fn get_ready(
        &mut self,
        news: &mut mpsc::UnboundedReceiver<News>,
    ) -> Result<Ready, NotStarted> {
        while let Some(news) = news.recv().await {
            match news {
                News::Said(FromPlugin::Ready(mut ready)) => {
                    self.offer(std::mem::take(&mut ready.tunnels));
                    self.hook(std::mem::take(&mut ready.hooks));
                    self.manage(ready.manager.take());
                    self.open_tunnels.begin();
                    self.subscriptions.begin();
                    self.connections.begin();
                    self.updates.begin();
                    *self.calls.waiting() = Some(HashMap::new());
                    return Ok(ready);
                }
                News::Said(FromPlugin::Fatal(error)) => return Err(NotStarted::Refused(error)),
                News::Said(FromPlugin::Frame(frame)) => self.pass(frame),
                News::Said(FromPlugin::CloseConnection) => self.plugin_closed(),
                News::Said(FromPlugin::SettingsChanged(id)) => self.note(Note::Settings(id)),
                // What it wants to hear of, and to take care of, comes again when it is ready.
                News::Said(FromPlugin::Hooks(_) | FromPlugin::Manager(_)) => {}
                News::Said(
                    FromPlugin::OfSubscription(..)
                    | FromPlugin::Answer { .. }
                    | FromPlugin::Tunnels(_)
                    | FromPlugin::OfConnection(..)
                    | FromPlugin::Updating(..)
                    | FromPlugin::Notify { .. }
                    | FromPlugin::OfTunnel(..),
                ) => {}
                News::Unreadable(error) => {
                    return Err(NotStarted::Unreadable(self.id.clone(), error));
                }
                News::Printed(stream, text) => self.note(Note::Printed(stream, text)),
                News::Ended => break,
            }
        }
        Err(NotStarted::Ended(self.id.clone()))
    }

    /// Until the plugin has ended.
    async fn keep(mut self, mut news: mpsc::UnboundedReceiver<News>) {
        while let Some(news) = news.recv().await {
            match news {
                News::Said(FromPlugin::Answer { request, answer }) => {
                    if let Some(waits) = self.calls.take(&request) {
                        let _ = waits.send(answer.map_err(NoAnswer::Failed));
                    }
                }
                News::Said(FromPlugin::Frame(frame)) => {
                    if !self.is_open() && is_hello(&frame) && self.process.strong_count() > 0 {
                        self.attach_again();
                    }
                    self.pass(frame);
                }
                News::Said(FromPlugin::CloseConnection) => self.plugin_closed(),
                News::Said(FromPlugin::Tunnels(offers)) => {
                    self.offer(offers);
                    self.note(Note::Tunnels);
                }
                News::Said(FromPlugin::OfTunnel(id, what)) => self.open_tunnels.tell(&id, what),
                News::Said(FromPlugin::OfSubscription(id, what)) => {
                    self.subscriptions.tell(&id, what);
                }
                News::Said(FromPlugin::OfConnection(id, what)) => {
                    let process = self.process.upgrade();
                    let told = self.connections.tell(process.as_deref(), &id, what);
                    if let Err(error) = told {
                        self.give_up(&error);
                    }
                }
                News::Said(FromPlugin::Updating(id, piece)) => self.updates.tell(&id, piece),
                News::Said(FromPlugin::Notify { request, input }) => self.notify(request, &input),
                News::Said(FromPlugin::SettingsChanged(id)) => self.note(Note::Settings(id)),
                News::Said(FromPlugin::Hooks(names)) => self.hook(names),
                News::Said(FromPlugin::Manager(offer)) => self.manage(offer),
                News::Said(FromPlugin::Ready(_) | FromPlugin::Fatal(_)) => {}
                News::Unreadable(error) => self.give_up(&error.to_string()),
                News::Printed(stream, text) => self.note(Note::Printed(stream, text)),
                News::Ended => break,
            }
        }
        let why = NoAnswer::Ended(self.id.clone());
        self.calls.end(&why);
        self.open_tunnels
            .end(|| OfTunnel::Gone(Some(why.to_string())));
        self.subscriptions
            .end(|| OfSubscription::Over(Some(why.to_string())));
        self.connections.end(&why.to_string());
        self.updates.close();
        self.leave().await;
        self.note(Note::Ended);
    }

    /// Ends a plugin that says something that nobody can read.
    fn give_up(&self, error: &str) {
        let id = &self.id;
        let text = format!("Plugin {id} sent an invalid message: {error}");
        self.line(Stream::Stderr, text);
        if let Some(process) = self.process.upgrade() {
            process.terminate();
        }
    }

    fn is_open(&self) -> bool {
        self.line.as_ref().is_some_and(Line::is_open)
    }

    /// A frame for a connection that is over is lost.
    fn pass(&self, frame: Frame) {
        let to = self.line.as_ref().and_then(|line| line.to_daemon.as_ref());
        if let Some(to) = to {
            let _ = to.send(frame);
        }
    }

    fn plugin_closed(&mut self) {
        if let Some(line) = &mut self.line {
            line.to_daemon = None;
        }
    }

    /// The plugin lost its connection and comes back.
    fn attach_again(&mut self) {
        match self.attach() {
            Ok(()) => self.line(Stream::Stdout, "Re-attached plugin session".into()),
            Err(error) => {
                self.line(
                    Stream::Stderr,
                    format!("Failed to re-attach plugin session: {error}"),
                );
                tracing::warn!(pluginId = %self.id, %error, "Failed to re-attach a plugin session");
            }
        }
    }

    fn line(&self, stream: Stream, text: String) {
        self.note(Note::Line(stream, format!("[paseo] {text}")));
    }

    fn note(&self, note: Note) {
        let _ = self.notes.send(note);
    }
}

fn is_hello(frame: &Frame) -> bool {
    let Frame::Text(text) = frame else {
        return false;
    };
    serde_json::from_str::<Value>(text).is_ok_and(|message| message["type"] == "hello")
}

#[cfg(test)]
mod tests {
    use corso_events::PluginNotice;
    use corso_system::files::TestFolder;
    use futures_util::future::BoxFuture;
    use serde_json::json;
    use tokio::task::JoinHandle;

    use super::*;
    use crate::sessions::Connection;

    /// Says hello when it starts and whenever it loses its connection, and is ready once it is welcome.
    const PLUGIN: &str = r#"
        use strict; use JSON::PP;
        open(my $pipe, "+<&=", 3) or die; binmode $pipe; $| = 1;
        my $json = JSON::PP->new->utf8;
        sub get { my $n = shift; my $all = ""; while (length $all < $n) {
            sysread($pipe, $all, $n - length $all, length $all) or exit } $all }
        sub put { my $text = $json->encode(shift); syswrite($pipe, pack("NN", length $text, 0) . $text) }
        sub hello { put({ type => "paseo_frame", isBinary => JSON::PP::false, data => '{"type":"hello"}' }) }
        while (1) {
            my ($long, $more) = unpack("NN", get(8));
            my $message = $json->decode(get($long)); get($more);
            my ($type, $request) = ($message->{type}, $message->{requestId});
            exit if $type eq "shutdown";
            if ($type eq "initialize") {
                put({ type => "fatal", error => "Not today" }) if $ARGV[0] eq "refuses";
                put({ type => "nonsense" }) if $ARGV[0] eq "babbles";
                exit if $ARGV[0] eq "ends";
                hello();
            }
            hello() if $type eq "paseo_close";
            put({ type => "ready", methods => ["same", "fail", "leave", "end"] })
                if $type eq "paseo_frame" and $message->{data} eq "welcome";
            next if $type ne "invoke";
            my $method = $message->{method};
            exit if $method eq "end";
            put({ type => "error", requestId => $request, error => "As asked" }) if $method eq "fail";
            if ($method eq "leave") { put({ type => "paseo_close" }); hello() }
            put({ type => "result", requestId => $request, output => $message->{input} }) if $method ne "fail";
        }
    "#;

    /// The daemon's side of a connection.
    struct Side {
        from_plugin: mpsc::UnboundedReceiver<Frame>,
        to_plugin: mpsc::Sender<Frame>,
        /// The connection counts as over when this is dropped.
        _over: oneshot::Sender<()>,
    }

    struct Stub(mpsc::UnboundedSender<Side>);

    impl Server for Stub {
        fn notify(&self, _: PluginNotice) -> bool {
            unreachable!()
        }

        fn providers_changed(&self) -> BoxFuture<'_, ()> {
            unreachable!()
        }

        fn attach(&self, _: &PluginId) -> Result<Connection, NotAttached> {
            let (to_daemon, from_plugin) = mpsc::unbounded_channel();
            let (to_plugin, from_daemon) = mpsc::channel(1);
            let (over, is_over) = oneshot::channel::<()>();
            let side = Side {
                from_plugin,
                to_plugin,
                _over: over,
            };
            self.0.send(side).unwrap();
            Ok(Connection {
                to_daemon,
                from_daemon,
                closed: tokio::spawn(async move { is_over.await.unwrap_or(()) }),
            })
        }
    }

    impl Side {
        async fn welcomes(&mut self) {
            let hello = Frame::Text(r#"{"type":"hello"}"#.into());
            assert_eq!(self.from_plugin.recv().await, Some(hello));
            let welcome = Frame::Text("welcome".into());
            self.to_plugin.send(welcome).await.unwrap();
        }
    }

    struct Test {
        starting: JoinHandle<Result<Plugin, NotStarted>>,
        sides: mpsc::UnboundedReceiver<Side>,
        notes: mpsc::UnboundedReceiver<Note>,
        _folder: TestFolder,
    }

    fn start(manner: &str) -> Test {
        let folder = TestFolder::new();
        let file = folder.0.join("plugin.pl");
        std::fs::write(&file, PLUGIN).unwrap();
        let launch = Launch {
            program: "/usr/bin/perl".into(),
            arguments: vec![file, manner.into()],
            first: None,
        };
        let first = Initialize {
            plugin_id: "p".into(),
            app_version: "0.22.4".into(),
            plugin_directory: "/".into(),
            settings_directory: None,
        };
        let (side, sides) = mpsc::unbounded_channel();
        let (note, notes) = mpsc::unbounded_channel();
        let server = Arc::new(Stub(side));
        let starting = Plugin::start(PluginId::new("p"), launch, first, server, note);
        Test {
            starting: tokio::spawn(starting),
            sides,
            notes,
            _folder: folder,
        }
    }

    fn json(value: Value) -> Content {
        Content::Json(Some(value))
    }

    #[tokio::test]
    async fn a_plugin_that_lost_its_connection_gets_a_new_one() {
        let mut test = start("");
        let mut side = test.sides.recv().await.unwrap();
        side.welcomes().await;
        let plugin = test.starting.await.unwrap().unwrap();

        // First the daemon ends it, then the plugin.
        drop(side);
        let mut side = test.sides.recv().await.unwrap();
        side.welcomes().await;
        let left = plugin.invoke("leave", json(json!(1))).await;
        assert_eq!(left, Ok(json(json!(1))));
        let mut again = test.sides.recv().await.unwrap();
        assert_eq!(side.from_plugin.recv().await, None);
        drop(side);
        again.welcomes().await;
        let same = plugin.invoke("same", json(json!("a"))).await;
        assert_eq!(same, Ok(json(json!("a"))));
        // The end of the older connection did not end this one.
        assert!(!again.to_plugin.is_closed());

        plugin.stop().await;
        assert_eq!(again.from_plugin.recv().await, None);
        drop(again);
        let line = "[paseo] Re-attached plugin session";
        let line = Note::Line(Stream::Stdout, line.into());
        for expected in [line.clone(), line, Note::Ended] {
            assert_eq!(test.notes.recv().await, Some(expected));
        }
    }

    #[tokio::test]
    async fn calls_tell_what_went_wrong() {
        let mut test = start("");
        test.sides.recv().await.unwrap().welcomes().await;
        let plugin = test.starting.await.unwrap().unwrap();
        for (method, error) in [
            ("other", "Plugin p does not contribute RPC other"),
            ("fail", "As asked"),
            ("end", "Plugin process exited: p"),
            ("same", "Plugin process exited: p"),
        ] {
            let answer = plugin.invoke(method, Content::Json(None)).await;
            assert_eq!(answer.unwrap_err().to_string(), error);
        }
    }

    #[tokio::test]
    async fn a_plugin_that_does_not_get_ready_is_ended() {
        for (manner, error) in [
            ("refuses", "Not today"),
            ("ends", "Plugin p exited during initialization"),
            ("babbles", "Plugin p sent an invalid message: "),
        ] {
            let mut test = start(manner);
            let side = test.sides.recv().await.unwrap();
            let failed = tokio::spawn(async move {
                let mut from = side.from_plugin;
                while from.recv().await.is_some() {}
            });
            let said = test.starting.await.unwrap().unwrap_err().to_string();
            assert!(said.starts_with(error), "{said}");
            failed.await.unwrap();
            assert_eq!(test.notes.recv().await, Some(Note::Ended));
        }
    }
}
