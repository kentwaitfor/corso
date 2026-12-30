//! A connection between the daemon and a provider of a plugin. It carries all conversations of that provider.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::oneshot;
use uuid::Uuid;

use super::Way;
use super::talk::Talk;
use super::wire::{Can, Client, Connect, Input, OpenedSession, Program, Said, ToProvider, VERSION};
use crate::messages::{OfConnection, ToPlugin};
use crate::process::Process;
use crate::running::NoAnswer;

/// How long a provider has to connect.
const LIMIT: Duration = Duration::from_secs(30);
pub(crate) const OVER: &str = "Provider connection closed";

type Done<T> = oneshot::Sender<Result<T, String>>;

/// What comes of something that the provider said.
#[derive(Default)]
struct Mail {
    /// The conversations that hear something, in order.
    heard: Vec<(Arc<Talk>, Said)>,
    /// These come last, so that whoever waited finds the conversation as it is then.
    answers: Vec<(Done<Said>, Result<Said, String>)>,
}

/// All connections to the providers of one plugin.
#[derive(Debug, Default)]
pub(crate) struct Connections {
    /// `None` once the plugin has ended.
    all: Mutex<Option<HashMap<String, Known>>>,
}

#[derive(Debug)]
enum Known {
    Open(Arc<Connection>),
    /// Nobody wants it any more, but the plugin may not know that yet.
    GivenUp,
}

impl Connections {
    fn all(&self) -> MutexGuard<'_, Option<HashMap<String, Known>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin(&self) {
        *self.all() = Some(HashMap::new());
    }

    /// Takes something to where it belongs. The error is for a message that nobody can make sense of.
    pub fn tell(
        &self,
        process: Option<&Process>,
        id: &str,
        what: OfConnection,
    ) -> Result<(), String> {
        let connection = {
            let mut all = self.all();
            let Some(all) = all.as_mut() else {
                return Ok(());
            };
            match (all.get(id), &what) {
                (Some(Known::Open(connection)), _) => {
                    let connection = Arc::clone(connection);
                    if matches!(what, OfConnection::Closed(_)) {
                        all.remove(id);
                    }
                    connection
                }
                (_, OfConnection::Unreadable(error)) => return Err(error.clone()),
                (Some(Known::GivenUp), OfConnection::Connected { .. }) => {
                    close(process, id);
                    return Ok(());
                }
                (Some(Known::GivenUp), OfConnection::Closed(_) | OfConnection::Refused(_)) => {
                    all.remove(id);
                    return Ok(());
                }
                _ => return Ok(()),
            }
        };
        match connection.hear(what) {
            Next::GoOn => {}
            Next::Forget => {
                self.replace(id, None);
                close(process, id);
            }
            Next::GiveUp => {
                self.replace(id, Some(Known::GivenUp));
                close(process, id);
            }
        }
        Ok(())
    }

    fn replace(&self, id: &str, with: Option<Known>) {
        if let Some(all) = self.all().as_mut() {
            all.remove(id);
            all.extend(with.map(|known| (id.to_owned(), known)));
        }
    }

    /// The plugin is about to be stopped.
    pub fn retire(&self, process: &Process, why: &str) {
        for (id, known) in self.all().take().into_iter().flatten() {
            if let Known::Open(connection) = known {
                connection.retire(why);
                close(Some(process), &id);
            }
        }
    }

    /// The plugin has ended.
    pub fn end(&self, why: &str) {
        for (_, known) in self.all().take().into_iter().flatten() {
            if let Known::Open(connection) = known {
                connection.fail(why);
            }
        }
    }
}

fn close(process: Option<&Process>, id: &str) {
    let connection_id = id.into();
    let close = ToPlugin::ToProvider(Box::new(ToProvider::Close { connection_id }));
    // One that has ended needs no goodbye.
    let _ = process.map(|process| process.tell(close));
}

/// What is to be done with a connection after it heard something.
enum Next {
    GoOn,
    /// It failed.
    Forget,
    /// It never opened.
    GiveUp,
}

enum Phase {
    Connecting(Done<()>),
    Open,
    Over,
}

/// Something that waits until the provider has taken it.
struct Sent {
    /// The conversation that it opens.
    opens: Option<String>,
    taken: Done<()>,
}

/// A question that waits for its answer.
struct Request {
    session: Option<String>,
    /// The end of the conversation is an answer too.
    closes: bool,
    opens: bool,
    answer: Done<Said>,
}

struct State {
    phase: Phase,
    can: Vec<Can>,
    sent: HashMap<String, Sent>,
    requests: HashMap<String, Request>,
    /// What the provider can do in each conversation that it knows. There is nothing until it has said so.
    known: HashMap<String, Vec<Can>>,
    /// Who hears of each conversation. Helpers are heard by the conversation that they belong to.
    talks: HashMap<String, Arc<Talk>>,
    /// What came from helpers of conversations that are still opening.
    held: HashMap<String, Vec<Said>>,
    /// The opening conversation that such a helper belongs to.
    held_for: HashMap<String, String>,
}

pub(crate) struct Connection {
    id: String,
    way: Way,
    state: Mutex<State>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(to, "Connection({})", self.id)
    }
}

impl Connection {
    /// Connects to a provider. If the caller stops waiting, the connection is given up.
    pub async fn open(
        way: &Way,
        provider: &str,
        launch: Option<Program>,
    ) -> Result<Arc<Self>, String> {
        let (connected, is_connected) = oneshot::channel();
        let connection = Arc::new(Self {
            id: Uuid::new_v4().to_string(),
            way: way.clone(),
            state: Mutex::new(State {
                phase: Phase::Connecting(connected),
                can: vec![],
                sent: HashMap::new(),
                requests: HashMap::new(),
                known: HashMap::new(),
                talks: HashMap::new(),
                held: HashMap::new(),
                held_for: HashMap::new(),
            }),
        });
        let gone = || NoAnswer::Ended(way.plugin.clone()).to_string();
        match way.connections.all().as_mut() {
            Some(all) => all.insert(connection.id.clone(), Known::Open(Arc::clone(&connection))),
            None => return Err(gone()),
        };
        let mut attempt = Attempt(Some(&connection));
        connection.tell(ToProvider::Connect {
            provider_id: provider.into(),
            connection_id: connection.id.clone(),
            request: Box::new(Connect {
                launch,
                client_info: Client {
                    name: "paseo",
                    title: "Paseo",
                    version: way.version.clone(),
                },
                versions: [VERSION],
                capabilities: Can::ALL.into(),
            }),
        })?;
        let answer = tokio::time::timeout(LIMIT, is_connected).await;
        let plugin = &way.plugin;
        let slow = |_| format!("Plugin provider connection timed out: {plugin}.{provider}");
        answer.map_err(slow)?.map_err(|_| gone())??;
        attempt.0 = None;
        drop(attempt);
        Ok(connection)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, message: ToProvider) -> Result<(), String> {
        let process = Weak::upgrade(&self.way.process);
        let process =
            process.ok_or_else(|| NoAnswer::Ended(self.way.plugin.clone()).to_string())?;
        let told = process.tell(ToPlugin::ToProvider(Box::new(message)));
        told.map(|_| ()).map_err(|error| error.to_string())
    }

    /// Everything that the provider can do.
    pub fn can(&self) -> Vec<Can> {
        self.state().can.clone()
    }

    pub fn does(&self, what: Can) -> bool {
        self.state().can.contains(&what)
    }

    pub fn is_over(&self) -> bool {
        matches!(self.state().phase, Phase::Over)
    }

    /// Closes it in good order. `why` is for whoever still waits for it to open.
    fn retire(&self, why: &str) {
        let (is_open, talks) = {
            let state = self.state();
            let is_open = matches!(state.phase, Phase::Open);
            (is_open, state.talks.values().cloned().collect::<Vec<_>>())
        };
        for talk in talks {
            talk.is_cut_off();
        }
        self.end(if is_open { "Provider closed" } else { why });
    }

    /// Nobody uses it any more.
    pub fn leave(&self) {
        {
            let mut state = self.state();
            if matches!(state.phase, Phase::Over) {
                return;
            }
            state.phase = Phase::Over;
        }
        self.way.connections.replace(&self.id, Some(Known::GivenUp));
        close(self.way.process.upgrade().as_deref(), &self.id);
    }

    /// Returns once the provider has taken it.
    pub async fn send(&self, input: Input) -> Result<(), String> {
        let acceptance_id = Uuid::new_v4().to_string();
        let (taken, is_taken) = oneshot::channel();
        {
            let mut state = self.state();
            if matches!(state.phase, Phase::Over) {
                return Err("Provider connection is closed".into());
            }
            let can = match input.session() {
                Some(id) => {
                    let known = state.known.get(id);
                    known.ok_or_else(|| format!("Unknown provider session: {id}"))?
                }
                None => &state.can,
            };
            require(can, &input)?;
            let opens = match &input {
                Input::Open { session_id, .. } => Some(session_id.clone()),
                _ => None,
            };
            state
                .sent
                .insert(acceptance_id.clone(), Sent { opens, taken });
        }
        let told = self.tell(ToProvider::Send {
            connection_id: self.id.clone(),
            acceptance_id: acceptance_id.clone(),
            input: Box::new(input),
        });
        if let Err(error) = told {
            self.state().sent.remove(&acceptance_id);
            return Err(error);
        }
        is_taken.await.unwrap_or_else(|_| Err(OVER.into()))
    }

    /// Asks the provider something. If the caller stops waiting, the provider is told to stop working on it.
    pub async fn ask(&self, input: impl FnOnce(String) -> Input) -> Result<Said, String> {
        let id = Uuid::new_v4().to_string();
        let input = input(id.clone());
        let (answer, answered) = oneshot::channel();
        let request = Request {
            session: input.session().map(str::to_owned),
            closes: matches!(input, Input::Close { .. }),
            opens: false,
            answer,
        };
        self.state().requests.insert(id.clone(), request);
        let mut asks = Asks {
            connection: self,
            request: Some(id),
        };
        let taken = self.send(input).await;
        let answer = match taken {
            Ok(()) => answered.await.unwrap_or_else(|_| Err(OVER.into())),
            Err(error) => Err(error),
        };
        if let Some(id) = asks.request.take() {
            self.state().requests.remove(&id);
        }
        answer
    }

    /// Opens a conversation. `talk` hears everything about it from the start.
    pub async fn open_talk(
        &self,
        talk: &Arc<Talk>,
        input: impl FnOnce(String) -> Input,
    ) -> Result<(), String> {
        let id = Uuid::new_v4().to_string();
        let session = talk.id.clone();
        let input = input(id.clone());
        require(&self.can(), &input)?;
        let (answer, answered) = oneshot::channel();
        {
            let mut state = self.state();
            state.talks.insert(session.clone(), Arc::clone(talk));
            state.held.insert(session.clone(), vec![]);
            let request = Request {
                session: Some(session.clone()),
                closes: false,
                opens: true,
                answer,
            };
            state.requests.insert(id.clone(), request);
        }
        let mut opens = Opens {
            connection: self,
            open: Some((id, session)),
        };
        self.send(input).await?;
        answered.await.unwrap_or_else(|_| Err(OVER.into()))?;
        opens.open = None;
        Ok(())
    }

    /// Nobody wants to hear of this conversation any more.
    pub fn forget(&self, session: &str) {
        self.state().talks.remove(session);
    }

    fn hear(&self, what: OfConnection) -> Next {
        match what {
            OfConnection::Connected { version, can } => {
                let mut state = self.state();
                if !matches!(state.phase, Phase::Connecting(_)) {
                    return Next::GoOn;
                }
                if version == VERSION as f64 {
                    state.can = Can::known(&can);
                    let before = std::mem::replace(&mut state.phase, Phase::Open);
                    if let Phase::Connecting(connected) = before {
                        let _ = connected.send(Ok(()));
                    }
                    return Next::GoOn;
                }
                drop(state);
                let what = match version.fract() == 0.0 && version >= 1.0 {
                    true => "an unoffered",
                    false => "invalid",
                };
                self.fail(&format!(
                    "Plugin provider selected {what} version: {version}"
                ));
                Next::GiveUp
            }
            OfConnection::Refused(error) => {
                if !matches!(self.state().phase, Phase::Connecting(_)) {
                    return Next::GoOn;
                }
                self.fail(&error);
                Next::GiveUp
            }
            OfConnection::Accepted(id) => {
                let mut state = self.state();
                if let Some(sent) = state.sent.remove(&id) {
                    if let Some(session) = sent.opens {
                        state.known.entry(session).or_default();
                    }
                    let _ = sent.taken.send(Ok(()));
                }
                Next::GoOn
            }
            OfConnection::Rejected(id, error) => {
                if let Some(sent) = self.state().sent.remove(&id) {
                    let _ = sent.taken.send(Err(error));
                }
                Next::GoOn
            }
            OfConnection::Said(said) => match self.check(*said) {
                Ok(said) => {
                    self.take(said);
                    Next::GoOn
                }
                Err(error) => {
                    self.fail(&error);
                    Next::Forget
                }
            },
            OfConnection::Closed(Some(error)) => {
                self.fail(&error);
                Next::GoOn
            }
            OfConnection::Closed(None) => {
                self.end(OVER);
                Next::GoOn
            }
            OfConnection::Unreadable(error) => {
                self.fail(&error);
                Next::Forget
            }
        }
    }

    /// Whether the provider may say this.
    fn check(&self, said: Said) -> Result<Said, String> {
        if let Said::Item { item, .. } = &said
            && item.get("type").is_some_and(|kind| kind == "plugin")
        {
            let (plugin, other) = (&self.way.plugin, item["pluginId"].as_str());
            let other = other.unwrap_or_default();
            if other != plugin.as_str() {
                return Err(format!(
                    "Provider plugin {plugin} cannot emit timeline items for {other}"
                ));
            }
        }
        if let Said::Opened(opened) = &said {
            let mut state = self.state();
            let can = Can::known(&opened.capabilities);
            if let Some(other) = can.iter().find(|can| !state.can.contains(can)) {
                let other = other.name();
                return Err(format!(
                    "Provider session selected an unoffered capability: {other}"
                ));
            }
            if let Some(parent) = &opened.parent_session_id {
                let parent = state.known.get(parent);
                if !parent.is_some_and(|can| can.contains(&Can::Helpers)) {
                    return Err(
                        "Provider parent session did not negotiate session.subsession".into(),
                    );
                }
            }
            state.known.insert(opened.session_id.clone(), can);
        }
        Ok(said)
    }

    /// Takes what the provider said to who waits for it.
    fn take(&self, said: Said) {
        let mut mail = Mail::default();
        self.state().sort(said, &mut mail);
        for (talk, said) in mail.heard {
            talk.hear(said);
        }
        for (request, answer) in mail.answers {
            let _ = request.send(answer);
        }
    }

    /// Tells everybody that nothing more comes, and why.
    fn fail(&self, error: &str) {
        let known: Vec<_> = {
            let state = self.state();
            match state.phase {
                Phase::Over => return,
                _ => state.known.keys().cloned().collect(),
            }
        };
        for session_id in known {
            let error = error.to_owned().into();
            self.take(Said::Broke { session_id, error });
        }
        self.end(error);
    }

    fn end(&self, why: &str) {
        let mut state = self.state();
        let before = std::mem::replace(&mut state.phase, Phase::Over);
        if let Phase::Connecting(connected) = before {
            let _ = connected.send(Err(why.into()));
        }
        for (_, sent) in state.sent.drain() {
            let _ = sent.taken.send(Err(why.into()));
        }
        for (_, request) in state.requests.drain() {
            let _ = request.answer.send(Err(why.into()));
        }
    }
}

/// Refuses what the provider cannot do.
pub(crate) fn require(can: &[Can], input: &Input) -> Result<(), String> {
    match input.needs().into_iter().find(|need| !can.contains(need)) {
        Some(need) => Err(format!("Provider does not support {}", need.name())),
        None => Ok(()),
    }
}

impl State {
    fn sort(&mut self, said: Said, mail: &mut Mail) {
        let said = match said {
            Said::NotDone { request_id, error } => {
                if let Some(request) = self.requests.remove(&request_id) {
                    if let Some(session) = request.session.filter(|_| request.opens) {
                        self.release(&session);
                    }
                    mail.answers.push((request.answer, Err(error.message)));
                }
                return;
            }
            Said::IsIdle {
                ref request_id,
                ref session_id,
                ..
            } => {
                if let Some(request) = self.requests.remove(request_id) {
                    let is_its = request.session.as_ref() == Some(session_id);
                    let other = "Runtime safety response belongs to another session";
                    let answer = if is_its { Ok(said) } else { Err(other.into()) };
                    mail.answers.push((request.answer, answer));
                }
                return;
            }
            Said::Done { ref request_id }
            | Said::Catalog { ref request_id, .. }
            | Said::Sessions { ref request_id, .. } => {
                if let Some(request) = self.requests.remove(request_id) {
                    mail.answers.push((request.answer, Ok(said)));
                }
                return;
            }
            said => said,
        };
        let Some(session) = said.session().map(str::to_owned) else {
            return;
        };
        if self.hold(&session, &said) {
            if let Some(held) = self.held_for.get(&session) {
                let held = held.clone();
                self.held.entry(held).or_default().push(said);
            }
            return;
        }
        if let Said::Opened(opened) = &said
            && !self.talks.contains_key(&session)
        {
            let parent = opened.parent_session_id.as_ref();
            let Some(root) = parent.and_then(|parent| self.talks.get(parent)) else {
                return;
            };
            let root = Arc::clone(root);
            self.talks.insert(session.clone(), root);
        }
        let Some(talk) = self.talks.get(&session).cloned() else {
            self.forget_closed(&said, &session);
            return;
        };
        let opening = match &said {
            Said::Ready {
                request_id: Some(id),
                ..
            } if self.requests.get(id).is_some_and(|request| request.opens) => {
                self.requests.remove(id)
            }
            _ => None,
        };
        match &said {
            Said::Broke { error, .. } => self.refuse(&session, &error.message, None, mail),
            Said::Closed { error, .. } => {
                let error = match error {
                    Some(error) => error.message.clone(),
                    None => format!("Provider session {session} closed"),
                };
                self.refuse(&session, &error, Some(&said), mail);
            }
            _ => {}
        }
        self.forget_closed(&said, &session);
        mail.heard.push((talk, said));
        if let Some(opening) = opening {
            // What its helpers said comes after everything of its own.
            for said in self.release(&session) {
                self.sort(said, mail);
            }
            let session_id = session;
            let ready = Said::Ready {
                request_id: None,
                session_id,
            };
            mail.answers.push((opening.answer, Ok(ready)));
        }
    }

    /// Whether this has to wait until the conversation that it belongs to is open.
    fn hold(&mut self, session: &str, said: &Said) -> bool {
        if let Said::Opened(OpenedSession {
            parent_session_id: Some(parent),
            ..
        }) = said
        {
            let opening = match self.held_for.get(parent) {
                Some(opening) => Some(opening.clone()),
                None => self.held.contains_key(parent).then(|| parent.clone()),
            };
            if let Some(opening) = opening {
                self.held_for.insert(session.into(), opening);
            }
        }
        self.held_for.contains_key(session)
    }

    /// Lets go of what was held for a conversation that is not opening any more.
    fn release(&mut self, opening: &str) -> Vec<Said> {
        self.held_for.retain(|_, held| held != opening);
        self.held.remove(opening).unwrap_or_default()
    }

    fn forget_closed(&mut self, said: &Said, session: &str) {
        if matches!(said, Said::Closed { .. }) {
            self.known.remove(session);
            self.talks.remove(session);
        }
    }

    /// Nothing that waits for this conversation gets an answer. If it closed, that was the answer for some.
    fn refuse(&mut self, session: &str, error: &str, closed: Option<&Said>, mail: &mut Mail) {
        let is_its = |request: &Request| request.session.as_deref() == Some(session);
        let its = self.requests.iter().filter(|(_, request)| is_its(request));
        let its: HashSet<_> = its.map(|(id, _)| id.clone()).collect();
        for id in its {
            let Some(request) = self.requests.remove(&id) else {
                continue;
            };
            if request.opens {
                self.release(session);
            }
            let answer = match closed.filter(|_| request.closes) {
                Some(said) => Ok(said.clone()),
                None => Err(error.into()),
            };
            mail.answers.push((request.answer, answer));
        }
    }
}

/// Gives the connection up if this is dropped before it is open.
struct Attempt<'a>(Option<&'a Arc<Connection>>);

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if let Some(connection) = self.0 {
            connection.leave();
        }
    }
}

/// Tells the provider to stop working on a request if this is dropped before the answer came.
struct Asks<'a> {
    connection: &'a Connection,
    request: Option<String>,
}

impl Drop for Asks<'_> {
    fn drop(&mut self) {
        let Some(request_id) = self.request.take() else {
            return;
        };
        let mut state = self.connection.state();
        let was_open = state.requests.remove(&request_id).is_some();
        let can = state.can.contains(&Can::Cancel) && matches!(state.phase, Phase::Open);
        drop(state);
        if was_open && can {
            let _ = self.connection.tell(ToProvider::Send {
                connection_id: self.connection.id.clone(),
                acceptance_id: Uuid::new_v4().to_string(),
                input: Box::new(Input::Cancel { request_id }),
            });
        }
    }
}

/// Forgets a conversation if this is dropped before it is open.
struct Opens<'a> {
    connection: &'a Connection,
    /// The request and the conversation.
    open: Option<(String, String)>,
}

impl Drop for Opens<'_> {
    fn drop(&mut self) {
        if let Some((request, session)) = self.open.take() {
            let mut state = self.connection.state();
            state.requests.remove(&request);
            state.release(&session);
            state.talks.remove(&session);
        }
    }
}
