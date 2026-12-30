//! A conversation with a provider of a plugin, together with those of its helpers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use corso_core::agents::subagents::{self, Description, Status};
use corso_core::agents::{
    Answer, Block, Capabilities, Change, Command, CommandKind, Config, Mode, Outcome, Prompt,
    Request, Saved, Session,
};
use corso_core::timeline::{Cut, Item};
use corso_providers::{
    Changed, Event, Extent, Handle, NotRewound, NowSet, Past, ProviderError, Rewound, Row, What,
};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::Runtime;
use super::connection::{Connection, OVER, require};
use super::settings;
use super::wire::{
    Can, Changes, Delivery, Input, OneCommand, OnePrompt, OpenedSession, Said, Settings, Taken,
    Token, TurnState, Words, Wrong,
};

/// How long a provider has to say whether it is idle.
const IDLE_LIMIT: Duration = Duration::from_secs(10);

/// A message on its way to the provider.
struct Given {
    /// Of the daemon.
    turn: String,
    taken: oneshot::Sender<Result<Taken, String>>,
    /// Whether it begins a turn. What happens meanwhile waits until the provider has said which one.
    begins: bool,
}

/// The messages of the user in a prompt.
struct Names {
    ids: Vec<String>,
    needs_name: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    User,
    Assistant,
    Reasoning,
}

/// The texts so far, by the ids of their items. A provider sends each text as a whole again and again.
type Texts = HashMap<String, (Kind, String)>;

struct Helper {
    texts: Texts,
    /// How its latest turn ended.
    outcome: Option<Status>,
    /// The daemon has to close it. Others go with their parents.
    needs_close: bool,
}

#[derive(Default)]
struct State {
    /// `None` once nothing more comes.
    out: Option<mpsc::UnboundedSender<Event>>,
    is_ready: bool,
    past: Past,
    can: Vec<Can>,
    saved: Option<Token>,
    set: Settings,
    commands: Vec<OneCommand>,
    given: HashMap<String, Given>,
    names: HashMap<String, Names>,
    /// The daemon's names for the provider's turns.
    turns: HashMap<String, String>,
    active: HashSet<String>,
    /// The provider's name for the turn that runs.
    current: Option<String>,
    /// What happened since the provider got the message that begins the next turn.
    staged: Vec<Event>,
    texts: Texts,
    /// What the provider needs to go back to a message, by the message.
    tokens: HashMap<String, Value>,
    helpers: HashMap<String, Helper>,
    asked: Vec<Request>,
    answers: HashMap<String, Answer>,
    /// The options that the daemon knows of.
    known: Map<String, Value>,
    /// The daemon changes options now, and hears of them in another way.
    changes_options: bool,
    /// What came since the daemon began to close the conversation.
    closing: Option<Vec<Event>>,
    is_over: bool,
    closed_by_provider: bool,
    failure: Option<String>,
    /// Why it could not be closed.
    not_closed: Option<String>,
}

type Closing = Shared<BoxFuture<'static, Result<(), String>>>;

pub(crate) struct Talk {
    pub id: String,
    provider: String,
    connection: Arc<Connection>,
    state: Mutex<State>,
    /// The attempt to close it that runs, or the one that did.
    closing: Mutex<Option<Closing>>,
}

impl Talk {
    /// It hears nothing until it is opened over the connection.
    pub fn new(
        provider: &str,
        connection: &Arc<Connection>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Event>) {
        let (out, events) = mpsc::unbounded_channel();
        let state = State {
            out: Some(out),
            ..State::default()
        };
        let talk = Arc::new(Self {
            id: Uuid::new_v4().to_string(),
            provider: provider.into(),
            connection: Arc::clone(connection),
            state: Mutex::new(state),
            closing: Mutex::default(),
        });
        (talk, events)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How the conversation is now that it is open. `config` is what it was opened with.
    pub fn session(&self, config: &Config) -> Session {
        let mut state = self.state();
        let (settings, options, _) = settings::read(&state.set);
        let settled = settings::differences(
            &options,
            config.provider_options.as_ref().unwrap_or(&Map::new()),
        );
        state.known = options;
        let saved = state.saved.as_ref().map(saved).unwrap_or_default();
        Session {
            id: saved.id,
            metadata: saved.metadata,
            model: state.set.model.clone(),
            mode: state.set.mode.clone(),
            thinking: state.set.thinking_option.clone(),
            modes: modes(&state.set),
            capabilities: capabilities(&state.can, state.saved.is_some()),
            settings,
            settled,
            ..Session::default()
        }
    }

    /// The provider said something about this conversation or one of its helpers.
    pub fn hear(&self, said: Said) {
        let mut state = self.state();
        match said.session() {
            Some(id) if id != self.id => {
                let id = id.to_owned();
                state.hear_helper(&self.id, id, said);
            }
            _ => state.hear(&self.provider, said),
        }
    }

    /// The connection closes, because nobody needs the provider any more. That is a failure only for a turn. An agent
    /// without one opens its next conversation with its next message.
    pub fn is_cut_off(&self) {
        let mut state = self.state();
        if state.is_over {
            return;
        }
        let works = !state.active.is_empty() || !state.given.is_empty();
        if works {
            state.failure = Some(OVER.into());
        }
        state.end(works.then(|| OVER.to_owned().into()));
    }

    /// Whether the conversation can still be used. The error is for whoever wants to.
    fn check(&self) -> Result<(), String> {
        let state = self.state();
        if state.is_over {
            return Err(self.stale(None));
        }
        match &state.not_closed {
            Some(error) => Err(self.stale(Some(error))),
            None => Ok(()),
        }
    }

    /// Why nobody can use it any more.
    fn stale(&self, not_closed: Option<&str>) -> String {
        let id = &self.id;
        match not_closed {
            Some(error) => {
                format!("Provider session {id} is stale after close failed: {error}")
            }
            None => format!("Provider session {id} is stale after its plugin reloaded"),
        }
    }

    async fn give(&self, turn: &str, prompt: &Prompt, delivery: Delivery) -> Result<Taken, String> {
        let client_message_id = prompt.ids.first().cloned();
        let client_message_id = client_message_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let (taken, is_taken) = oneshot::channel();
        let input = {
            let state = self.state();
            let form = prompt
                .form
                .clone()
                .filter(|_| state.can.contains(&Can::Form));
            let input = Input::Prompt {
                session_id: self.id.clone(),
                prompt: Box::new(OnePrompt {
                    client_message_id: client_message_id.clone(),
                    delivery,
                    input: words(prompt, &state.commands, delivery),
                    clear_pending_permissions: delivery == Delivery::Steer
                        && prompt.answers_requests,
                    output_schema: form,
                }),
            };
            require(&state.can, &input)?;
            input
        };
        self.check()?;
        {
            let mut state = self.state();
            let given = Given {
                turn: turn.into(),
                taken,
                begins: delivery == Delivery::Auto,
            };
            state.given.insert(client_message_id.clone(), given);
            let names = Names {
                ids: prompt.ids.clone(),
                needs_name: prompt.needs_name,
            };
            state.names.insert(client_message_id.clone(), names);
        }
        let waits = Waits {
            talk: self,
            message: client_message_id,
        };
        let answer = match self.connection.send(input).await {
            Ok(()) => is_taken.await.unwrap_or_else(|_| Err(String::new())),
            Err(error) => Err(error),
        };
        drop(waits);
        answer.map_err(|error| {
            let state = self.state();
            match &state.failure {
                Some(failure) => failure.clone(),
                None if state.is_over => self.stale(None),
                None => error,
            }
        })
    }

    async fn configure(&self, changes: Changes) -> Result<(), String> {
        self.check()?;
        let session_id = self.id.clone();
        let input = |request_id| Input::Configure {
            request_id,
            session_id,
            changes,
        };
        self.asks(input).await
    }

    async fn asks(&self, input: impl FnOnce(String) -> Input) -> Result<(), String> {
        self.connection.ask(input).await.map(|_| ())
    }

    async fn set_options(&self, options: &Map<String, Value>) -> Result<Vec<Change>, String> {
        if options.is_empty() {
            return Ok(vec![]);
        }
        let (before, is_old) = {
            let mut state = self.state();
            state.changes_options = true;
            let (_, before, is_old) = settings::read(&state.set);
            (before, is_old)
        };
        let done = self
            .configure(Changes {
                provider_options: Some(options.clone()),
                settings: is_old.then(|| options.clone()),
                ..Changes::default()
            })
            .await;
        let mut state = self.state();
        state.changes_options = false;
        if let Err(error) = done {
            // It may have changed some of them before it refused the rest.
            state.report_options();
            return Err(error);
        }
        let (_, now, _) = settings::read(&state.set);
        let mut wanted = before.clone();
        wanted.extend(options.clone());
        let others = settings::changes(&now, &wanted, &before);
        state.known = now;
        Ok(match others.is_empty() {
            true => vec![],
            false => vec![Change::Options(others)],
        })
    }

    /// Closes it, and its helpers after it. Everybody who comes meanwhile waits for the same attempt, and it goes on
    /// if nobody does. If it fails, it can be tried again.
    pub async fn close(self: &Arc<Self>) -> Result<(), String> {
        let attempt = {
            let mut closing = self.closing();
            let attempt = closing.get_or_insert_with(|| {
                let talk = Arc::clone(self);
                let work = tokio::spawn(async move {
                    let done = talk.close_now().await;
                    if done.is_err() {
                        *talk.closing() = None;
                    }
                    done
                });
                let done = async { work.await.unwrap_or_else(|error| Err(error.to_string())) };
                done.boxed().shared()
            });
            attempt.clone()
        };
        attempt.await
    }

    fn closing(&self) -> MutexGuard<'_, Option<Closing>> {
        self.closing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn close_now(&self) -> Result<(), String> {
        self.state().closing = Some(vec![]);
        let done = self.close_all().await;
        let mut state = self.state();
        let held = state.closing.take().unwrap_or_default();
        match &done {
            Ok(()) => {
                state.is_over = true;
                state.not_closed = None;
                state.out = None;
            }
            Err(error) => {
                state.not_closed = Some(error.clone());
                for event in held {
                    state.pass(event);
                }
            }
        }
        done
    }

    async fn close_all(&self) -> Result<(), String> {
        if !self.state().closed_by_provider {
            self.close_one(&self.id).await?;
        }
        let helpers: Vec<_> = {
            let state = self.state();
            let helpers = state.helpers.iter();
            helpers
                .map(|(id, helper)| (id.clone(), helper.needs_close))
                .collect()
        };
        for (id, needs_close) in helpers {
            if needs_close {
                self.close_one(&id).await?;
            }
            self.connection.forget(&id);
            self.state().helpers.remove(&id);
        }
        Ok(())
    }

    async fn close_one(&self, id: &str) -> Result<(), String> {
        let session_id = id.to_owned();
        let close = |request_id| Input::Close {
            request_id,
            session_id,
        };
        let done = self.asks(close).await;
        if done.is_ok() || self.connection.is_over() {
            self.connection.forget(id);
            return Ok(());
        }
        done
    }
}

/// Lets go of what happened meanwhile once it is known what became of a message.
struct Waits<'a> {
    talk: &'a Talk,
    message: String,
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        let mut state = self.talk.state();
        if state.given.remove(&self.message).is_some() {
            state.unstage(false);
        }
    }
}

impl State {
    /// Whether what happens has to wait until the provider has said which turn it belongs to.
    fn waits(&self) -> bool {
        self.given.values().any(|given| given.begins)
    }

    /// Something happened in a turn of the provider, or in none.
    fn emit(&mut self, turn: Option<String>, what: What) {
        let turn = turn.unwrap_or_default();
        let event = Event { turn, what };
        match self.waits() {
            true => self.staged.push(event),
            false => self.pass(event),
        }
    }

    fn pass(&mut self, mut event: Event) {
        if let Some(held) = &mut self.closing {
            held.push(event);
            return;
        }
        if let Some(turn) = self.turns.get(&event.turn) {
            if event.what == What::Began {
                // The daemon knows, because it began with a message of its own.
                return;
            }
            event.turn.clone_from(turn);
        }
        if let Some(out) = &self.out {
            let _ = out.send(event);
        }
    }

    /// `failed` if whoever gave the message hears of a failure already.
    fn unstage(&mut self, failed: bool) {
        for event in std::mem::take(&mut self.staged) {
            if !failed || !matches!(event.what, What::Ended(Outcome::Failed { .. })) {
                self.pass(event);
            }
        }
    }

    fn hear(&mut self, provider: &str, said: Said) {
        match said {
            Said::Opened(opened) => {
                self.can = Can::known(&opened.capabilities);
                self.saved = opened.persistence;
            }
            Said::Ready { .. } => self.is_ready = true,
            Said::Saved { persistence, .. } => {
                if self.is_ready {
                    self.emit(None, What::Remembered(saved(&persistence)));
                }
                self.saved = Some(persistence);
            }
            Said::Took {
                client_message_id,
                result,
                ..
            } => self.took(&client_message_id, result),
            Said::Turn {
                turn_id,
                state,
                error,
                metrics,
                ..
            } => {
                let outcome = match state {
                    TurnState::Started => {
                        self.active.insert(turn_id.clone());
                        self.current = Some(turn_id.clone());
                        if self.is_ready {
                            self.emit(Some(turn_id), What::Began);
                        }
                        return;
                    }
                    TurnState::Completed => Outcome::Completed {
                        usage: None,
                        metrics,
                    },
                    TurnState::Canceled => Outcome::Canceled {
                        reason: match error {
                            Some(error) => error.message,
                            None => "Canceled by provider".into(),
                        },
                    },
                    TurnState::Failed => failed(error),
                };
                self.active.remove(&turn_id);
                if self.current.as_ref() == Some(&turn_id) {
                    self.current = None;
                }
                if self.is_ready {
                    self.emit(Some(turn_id), What::Ended(outcome));
                } else if let Outcome::Completed { metrics, .. } = outcome
                    && !metrics.is_empty()
                    && let Some(last) = self.past.rows.last_mut()
                {
                    last.metrics = metrics;
                }
            }
            Said::Used { turn_id, usage, .. } => self.emit(turn_id, What::Used(usage.into())),
            Said::Measured { metrics, .. } => self.emit(None, What::Measured(metrics)),
            Said::Set { config, .. } => {
                self.set = *config;
                if self.is_ready {
                    self.report_set();
                }
            }
            Said::Commands { commands, .. } => self.commands = commands,
            Said::Asks { mut request, .. } => {
                request.insert("provider".into(), provider.into());
                match serde_json::from_value::<Request>(Value::Object(request)) {
                    Ok(request) => {
                        self.asked.retain(|asked| asked.id != request.id);
                        self.asked.push(request.clone());
                        if self.is_ready {
                            self.emit(self.current.clone(), What::Asked(Box::new(request)));
                        }
                    }
                    Err(error) => {
                        tracing::warn!(provider, %error, "a request of a plugin is not readable");
                    }
                }
            }
            Said::Resolved { permission_id, .. } => {
                self.asked.retain(|asked| asked.id != permission_id);
                let answer = self.answers.remove(&permission_id);
                let answer = answer.unwrap_or_else(|| Answer::too_late("Resolved by provider"));
                if self.is_ready {
                    let request = permission_id;
                    let what = What::Answered { request, answer };
                    self.emit(self.current.clone(), what);
                }
            }
            Said::Notice { notice, .. } => {
                if notice.dismissed == Some(true) {
                    return;
                }
                let parts = [Some(notice.title), notice.description];
                let parts = parts.into_iter().flatten().filter(|part| !part.is_empty());
                let item = Map::from_iter([
                    ("type".into(), "notification".into()),
                    ("level".into(), notice.severity.into()),
                    (
                        "message".into(),
                        parts.collect::<Vec<_>>().join("\n").into(),
                    ),
                ]);
                // Also before it is ready, because these are not a part of the history.
                self.emit(self.current.clone(), What::Item(Item::Other(item)));
            }
            Said::Item {
                item, timestamp, ..
            } => self.show(item, timestamp),
            Said::Broke { error, .. } => {
                if !self.is_over {
                    self.failure = Some(error.message.clone());
                    self.end(Some(error));
                }
            }
            Said::Closed { error, .. } => {
                self.closed_by_provider = true;
                if !self.is_over {
                    self.end(error);
                }
            }
            Said::IsIdle { .. }
            | Said::Catalog { .. }
            | Said::Sessions { .. }
            | Said::Done { .. }
            | Said::NotDone { .. } => {}
        }
    }

    /// Nothing more comes.
    fn end(&mut self, error: Option<Wrong>) {
        self.is_over = true;
        // Whoever gave a message that the provider had no time for can give it again. Until then this must not look like
        // the end of the turn.
        let can_repeat = self.waits() && self.failure.is_none();
        let given = std::mem::take(&mut self.given);
        let hears = given.values().any(|given| given.begins);
        for (_, given) in given {
            // The reason is known from the rest of the state.
            let _ = given.taken.send(Err(String::new()));
        }
        self.unstage(hears);
        if let Some(error) = error
            && !hears
            && self.is_ready
        {
            self.emit(self.current.clone(), What::Ended(failed(Some(error))));
        }
        if !can_repeat && self.closing.is_none() {
            self.out = None;
        }
    }

    fn took(&mut self, message: &str, result: Taken) {
        if let Taken::Turn { turn_id } = &result {
            self.active.insert(turn_id.clone());
        }
        let Some(given) = self.given.remove(message) else {
            return;
        };
        let (Taken::Turn { turn_id } | Taken::Steer { turn_id }) = &result else {
            let is_failed = matches!(result, Taken::Failed { .. });
            self.unstage(is_failed);
            if given.begins && !is_failed {
                let outcome = Outcome::Completed {
                    usage: None,
                    metrics: vec![],
                };
                self.pass(Event {
                    turn: given.turn,
                    what: What::Ended(outcome),
                });
            }
            let _ = given.taken.send(Ok(result));
            return;
        };
        if given.begins {
            self.turns.insert(turn_id.clone(), given.turn);
            self.unstage(false);
        }
        let _ = given.taken.send(Ok(result));
    }

    fn report_options(&mut self) {
        let (_, now, _) = settings::read(&self.set);
        let changes = settings::changes(&now, &self.known, &self.known);
        self.known = now;
        if !changes.is_empty() {
            self.emit(None, What::Options(changes));
        }
    }

    fn report_set(&mut self) {
        let (settings, now, _) = settings::read(&self.set);
        let mut options = Map::new();
        if !self.changes_options {
            options = settings::changes(&now, &self.known, &self.known);
            self.known = now;
        }
        let set = NowSet {
            model: self.set.model.clone(),
            mode: self.set.mode.clone(),
            modes: modes(&self.set),
            thinking: self.set.thinking_option.clone(),
            settings,
            options,
        };
        self.emit(None, What::Set(Box::new(set)));
    }

    fn show(&mut self, item: Map<String, Value>, at: Option<String>) {
        let id = text(&item, "id").unwrap_or_default();
        if let Some(token) = item.get("revertToken") {
            self.tokens.insert(id.clone(), token.clone());
            let kinds = ["user_message", "assistant_message"];
            if kinds.contains(&item["type"].as_str().unwrap_or_default()) {
                let message = text(&item, "messageId").unwrap_or(id);
                self.tokens.insert(message, token.clone());
            }
        }
        let Some(item) = shown(item, &mut self.texts) else {
            return;
        };
        if !self.is_ready {
            self.past.rows.push(Row::new(item, at));
            return;
        }
        let what = match item {
            Item::UserMessage {
                text,
                message_id: Some(name),
                client_message_id: Some(client),
                images,
            } => match self.names.get(&client) {
                Some(names) => What::Named {
                    messages: match names.needs_name {
                        true => vec![],
                        false => names.ids.clone(),
                    },
                    name,
                    text,
                },
                // Somebody else gave it that name, and it counts more than the provider's.
                None => What::Item(Item::UserMessage {
                    text,
                    message_id: Some(client.clone()),
                    client_message_id: Some(client),
                    images,
                }),
            },
            item => What::Item(item),
        };
        self.emit(self.current.clone(), what);
    }

    /// Something about a helper.
    fn tell(&mut self, change: subagents::Change) {
        match self.is_ready {
            true => self.emit(None, What::Subagent(change)),
            false => self.past.subagents.push(change),
        }
    }

    fn hear_helper(&mut self, root: &str, id: String, said: Said) {
        if let Said::Opened(opened) = said {
            if !self.helpers.contains_key(&id) {
                self.add_helper(root, id, opened);
            }
            return;
        }
        let Some(helper) = self.helpers.get_mut(&id) else {
            return;
        };
        let status = match said {
            Said::Item {
                item, timestamp, ..
            } => {
                if let Some(item) = shown(item, &mut helper.texts) {
                    let at = timestamp;
                    self.tell(subagents::Change::Item { id, item, at });
                }
                return;
            }
            Said::Turn { state, .. } => {
                let status = match state {
                    TurnState::Started => Status::Running,
                    TurnState::Completed => Status::Completed,
                    TurnState::Failed => Status::Failed,
                    TurnState::Canceled => Status::Canceled,
                };
                helper.outcome = Some(status).filter(|status| *status != Status::Running);
                status
            }
            Said::Broke { .. } | Said::Closed { error: Some(_), .. } => {
                helper.needs_close &= matches!(said, Said::Broke { .. });
                Status::Failed
            }
            Said::Closed { .. } => {
                helper.needs_close = false;
                helper.outcome.unwrap_or(Status::Completed)
            }
            _ => return,
        };
        self.tell(subagents::Change::Described(Box::new(Description {
            id,
            status: Some(status),
            ..Description::default()
        })));
    }

    fn add_helper(&mut self, root: &str, id: String, opened: OpenedSession) {
        let helper = Helper {
            texts: HashMap::new(),
            outcome: None,
            needs_close: opened.restoration != "parent",
        };
        self.helpers.insert(id.clone(), helper);
        let parent = opened.parent_session_id.filter(|parent| parent != root);
        self.tell(subagents::Change::Described(Box::new(Description {
            id,
            parent_subagent_id: Some(parent),
            tool_call_id: Some(opened.tool_call_id),
            title: Some(opened.title),
            description: Some(opened.description),
            status: Some(Status::Running),
            cwd: Some(Some(opened.cwd)),
            ..Description::default()
        })));
    }
}

fn text(item: &Map<String, Value>, name: &str) -> Option<String> {
    item.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// An item as conversations have it. `None` if it says nothing new.
fn shown(mut item: Map<String, Value>, texts: &mut Texts) -> Option<Item> {
    let id = text(&item, "id").unwrap_or_default();
    item.remove("revertToken");
    let kind = match item.get("type").and_then(Value::as_str) {
        Some("user_message") => Kind::User,
        Some("assistant_message") => Kind::Assistant,
        Some("reasoning") => Kind::Reasoning,
        Some("plugin") => return Some(Item::Other(item)),
        _ => {
            item.remove("id");
            return serde_json::from_value(Value::Object(item)).ok();
        }
    };
    let whole = text(&item, "text").unwrap_or_default();
    let before = texts.insert(id.clone(), (kind, whole.clone()));
    let before = before.filter(|(known, _)| *known == kind);
    let message_id = Some(text(&item, "messageId").unwrap_or(id));
    if kind == Kind::User {
        let is_new = before.is_none_or(|(_, before)| before != whole);
        return is_new.then(|| Item::UserMessage {
            text: whole,
            message_id,
            client_message_id: text(&item, "clientMessageId"),
            images: vec![],
        });
    }
    let new = before.and_then(|(_, before)| whole.strip_prefix(&*before).map(str::to_owned));
    let text = new.unwrap_or(whole);
    if text.is_empty() {
        return None;
    }
    Some(match kind {
        Kind::Assistant => Item::AssistantMessage { text, message_id },
        _ => Item::Reasoning { text },
    })
}

fn failed(error: Option<Wrong>) -> Outcome {
    let error = error.unwrap_or_else(|| "Provider turn failed".to_owned().into());
    Outcome::Failed {
        error: error.message,
        code: error.code,
        details: error.diagnostic,
    }
}

fn saved(token: &Token) -> Saved {
    Saved {
        id: token.id(),
        native_handle: None,
        metadata: token.metadata(),
    }
}

fn modes(set: &Settings) -> Vec<Mode> {
    set.modes.iter().cloned().map(Mode::from).collect()
}

pub(crate) fn capabilities(can: &[Can], has_saved: bool) -> Capabilities {
    let does = |what| can.contains(&what);
    let can_reopen = has_saved && does(Can::Persist);
    Capabilities {
        streaming: true,
        saved_sessions: does(Can::Persist),
        session_list: does(Can::List),
        changing_modes: does(Can::Configure),
        mcp_servers: true,
        reasoning: true,
        tools: true,
        rewind_conversation: does(Can::RevertConversation) && can_reopen,
        rewind_files: does(Can::RevertFiles),
        rewind_both: does(Can::RevertBoth) && can_reopen,
        web_servers: None,
        added_instructions: Some(true),
    }
}

/// What the user typed, or the provider's own command that it is.
fn words(prompt: &Prompt, commands: &[OneCommand], delivery: Delivery) -> Words {
    if let [Block::Typed(text)] = &*prompt.blocks
        && delivery == Delivery::Auto
        && let Some(typed) = text.strip_prefix('/')
    {
        let (name, arguments) = typed.split_once(' ').unwrap_or((typed, ""));
        if commands.iter().any(|command| command.name == name) {
            return Words::Command {
                name: name.into(),
                arguments: arguments.into(),
            };
        }
    }
    let content = match prompt.plain() {
        Value::Array(content) => content,
        text => vec![json!({ "type": "text", "text": text })],
    };
    Words::Message { content }
}

/// A conversation that an agent has open.
pub(crate) struct Open {
    pub talk: Arc<Talk>,
    pub runtime: Arc<Runtime>,
}

impl Drop for Open {
    fn drop(&mut self) {
        let (is_closed, was_tried) = {
            let state = self.talk.state();
            (state.out.is_none(), state.not_closed.is_some())
        };
        // Nobody closed it in good order.
        if !is_closed
            && !was_tried
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let (talk, runs) = (Arc::clone(&self.talk), Arc::clone(&self.runtime));
            runtime.spawn(async move {
                let _ = talk.close().await;
                drop(runs);
            });
        }
    }
}

impl Handle for Open {
    fn prompt<'a>(
        &'a self,
        turn: &'a str,
        prompt: &'a Prompt,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move {
            let taken = self.talk.give(turn, prompt, Delivery::Auto).await;
            match taken.map_err(ProviderError)? {
                Taken::Failed { error } => Err(ProviderError(error.message)),
                _ => Ok(()),
            }
        })
    }

    fn can_steer(&self) -> bool {
        self.talk.state().can.contains(&Can::Steer)
    }

    fn steer<'a>(
        &'a self,
        turn: &'a str,
        prompt: &'a Prompt,
    ) -> BoxFuture<'a, Result<bool, ProviderError>> {
        Box::pin(async move {
            let taken = self.talk.give(turn, prompt, Delivery::Steer).await;
            Ok(match taken.map_err(ProviderError)? {
                Taken::Steer { turn_id } => {
                    let state = self.talk.state();
                    state.turns.get(&turn_id).unwrap_or(&turn_id) == turn
                }
                _ => false,
            })
        })
    }

    fn interrupt<'a>(&'a self, _turn: &'a str) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async {
            let session_id = self.talk.id.clone();
            let input = |request_id| Input::Interrupt {
                request_id,
                session_id,
            };
            self.talk.asks(input).await.map_err(ProviderError)
        })
    }

    fn answer<'a>(
        &'a self,
        request: &'a str,
        answer: &'a Answer,
    ) -> BoxFuture<'a, Result<Option<Prompt>, ProviderError>> {
        Box::pin(async move {
            let talk = &self.talk;
            let id = request.to_owned();
            talk.state().answers.insert(id.clone(), answer.clone());
            let input = Input::Permission {
                session_id: talk.id.clone(),
                permission_id: id,
                response: answer.clone(),
            };
            let given = talk.connection.send(input).await;
            if given.is_err() {
                talk.state().answers.remove(request);
            }
            given.map(|()| None).map_err(ProviderError)
        })
    }

    fn change<'a>(&'a self, change: &'a Change) -> BoxFuture<'a, Result<Changed, ProviderError>> {
        Box::pin(async move {
            let talk = &self.talk;
            let mut besides = vec![];
            let mut changes = Changes::default();
            match change {
                Change::Mode(mode) => changes.mode = Some(mode.clone()),
                Change::Model(model) => changes.model = Some(model.clone()),
                Change::Thinking(level) => changes.thinking_option = Some(level.clone()),
                Change::Options(options) => {
                    besides = talk.set_options(options).await.map_err(ProviderError)?;
                }
            }
            if changes != Changes::default() {
                talk.configure(changes).await.map_err(ProviderError)?;
            }
            let state = talk.state();
            // The provider can choose something else than it was asked for.
            match change {
                Change::Model(model) if *model != state.set.model => {
                    besides.push(Change::Model(state.set.model.clone()));
                }
                Change::Mode(mode) => {
                    let now = state.set.mode.as_ref().filter(|now| *now != mode);
                    besides.extend(now.cloned().map(Change::Mode));
                }
                _ => {}
            }
            Ok(Changed {
                besides,
                settings: settings::read(&state.set).0,
                ..Changed::default()
            })
        })
    }

    fn commands(&self) -> BoxFuture<'_, Result<Option<Vec<Command>>, ProviderError>> {
        let commands = self.talk.state().commands.clone();
        let commands = commands.into_iter().map(|command| Command {
            name: command.name,
            description: command.description,
            argument_hint: command.argument_hint.unwrap_or_default(),
            kind: Some(match command.kind.as_deref() {
                Some("skill") => CommandKind::Skill,
                _ => CommandKind::Command,
            }),
        });
        let commands = commands.collect();
        Box::pin(async { Ok(Some(commands)) })
    }

    fn rewind<'a>(
        &'a self,
        message: &'a str,
        extent: Extent,
    ) -> BoxFuture<'a, Result<Rewound, NotRewound>> {
        Box::pin(async move {
            let talk = &self.talk;
            let cuts = extent != Extent::Files;
            let token = {
                let state = talk.state();
                if cuts && !(state.saved.is_some() && state.can.contains(&Can::Persist)) {
                    let error = "Plugin conversation rewind requires session persistence for history replay";
                    return Err(ProviderError(error.into()).into());
                }
                state.tokens.get(message).cloned()
            };
            let none = || format!("No provider revert token for message {message}");
            let token = token.ok_or_else(|| ProviderError(none()))?;
            let session_id = talk.id.clone();
            let revert = |request_id| Input::Revert {
                request_id,
                session_id,
                token,
                scope: extent.name(),
            };
            let reverted = talk.asks(revert).await;
            reverted.map_err(|error| NotRewound::Unsure(ProviderError(error)))?;
            if !cuts {
                return Ok(Rewound::default());
            }
            let asked = talk.state().asked.clone();
            for request in asked {
                let answer = Answer::too_late("Session replaced after rewind");
                // The conversation closes next, so this only tells the provider sooner.
                let _ = self.answer(&request.id, &answer).await;
            }
            let saved = talk.state().saved.as_ref().map(saved);
            Ok(Rewound {
                cut: Some(Cut::AtTarget),
                saved,
                reopens: true,
            })
        })
    }

    fn repeated(&self) -> Option<Past> {
        Some(std::mem::take(&mut self.talk.state().past))
    }

    fn waiting(&self) -> Vec<Request> {
        self.talk.state().asked.clone()
    }

    fn can_stop(&self) -> BoxFuture<'_, Result<bool, ProviderError>> {
        Box::pin(async {
            let talk = &self.talk;
            {
                let state = talk.state();
                if !state.can.contains(&Can::SayIfIdle) {
                    return Ok(true);
                }
                if state.is_over || !state.given.is_empty() || !state.active.is_empty() {
                    return Ok(false);
                }
            }
            let session_id = talk.id.clone();
            let ask = |request_id| Input::AskIfIdle {
                request_id,
                session_id,
            };
            let answer = tokio::time::timeout(IDLE_LIMIT, talk.connection.ask(ask)).await;
            let slow = |_| ProviderError("Runtime safety probe timed out".into());
            match answer.map_err(slow)?.map_err(ProviderError)? {
                Said::IsIdle { can_stop, .. } => Ok(can_stop),
                _ => Err(ProviderError("Invalid runtime safety response".into())),
            }
        })
    }

    fn is_over(&self) -> bool {
        self.talk.state().is_over
    }

    fn is_stale(&self) -> bool {
        let state = self.talk.state();
        state.failure.is_none() && (state.is_over || state.not_closed.is_some())
    }

    fn close(&self) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async { self.talk.close().await.map_err(ProviderError) })
    }
}
