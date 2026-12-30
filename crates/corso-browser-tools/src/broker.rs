//! Knows the apps that show web pages, and which of them has which page.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use corso_protocol::{
    BrowserAutomationCommand as Command, BrowserAutomationError,
    BrowserAutomationErrorCode as Code, BrowserAutomationExecuteRequest as Request,
    BrowserAutomationExecuteResponsePayload as Response, BrowserAutomationResult as Outcome,
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::answers::{Answer, Done, Fault, Target};
use crate::commands::{CommandName, known};

/// How long an app has for a command that does not say it.
const LIMIT: Duration = Duration::from_secs(15);

/// An app that offers its web pages.
pub struct Browser {
    /// The name of its subscription. Only answers that come under it count.
    pub subscription: String,
    pub kind: String,
    pub label: Option<String>,
    /// Stays the same when one window connects again.
    pub instance: Option<String>,
    pub commands: HashSet<CommandName>,
    /// Takes what the app shall do.
    pub requests: mpsc::UnboundedSender<Request>,
}

/// The agent that uses a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caller {
    pub agent: Option<String>,
    pub cwd: Option<String>,
    pub workspace: Option<String>,
}

pub struct Task {
    pub caller: Caller,
    pub command: Command,
    /// Where a new tab shall open.
    pub host: Option<String>,
    pub limit: Option<Duration>,
}

#[derive(Default)]
pub struct Broker(Mutex<State>);

#[derive(Default)]
struct State {
    /// In the order in which they came.
    hosts: Vec<Host>,
    /// How many ever came.
    count: u64,
    waiting: HashMap<String, Waiting>,
    /// The ids of the apps by tab, also of apps that are gone.
    places: HashMap<String, String>,
    /// The ids by window. An app cannot choose its id, or it could pose as another one.
    names: HashMap<String, String>,
}

#[derive(Clone)]
struct Host {
    browser: Arc<Browser>,
    target: Arc<Target>,
    number: u64,
}

/// A command that an app has not answered yet.
struct Waiting {
    host: Host,
    /// Whether the answer shows where its tabs are. If several apps are asked at once, only all their
    /// answers together do.
    shows_places: bool,
    answer: oneshot::Sender<Answer>,
}

/// The app can be used until this is dropped.
pub struct Registration {
    broker: Arc<Broker>,
    number: u64,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.broker.state().leave(|host| host.number == self.number);
    }
}

impl Broker {
    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing here stops half way, so the lists are whole after a panic.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// If the same window is here already, the new connection takes its place.
    pub fn register(self: &Arc<Self>, browser: Browser) -> Registration {
        let mut state = self.state();
        let id = match &browser.instance {
            Some(instance) => {
                let names = state.names.entry(instance.clone());
                names.or_insert_with(new_id).clone()
            }
            None => new_id(),
        };
        state.leave(|host| host.target.browser_host_id == id);
        state.count += 1;
        let number = state.count;
        let label = browser.label.as_deref().map(str::trim);
        let label = label.filter(|label| !label.is_empty()).map(str::to_owned);
        let target = Target {
            browser_host_id: id,
            label: label.unwrap_or_else(|| format!("{} · Connection {number}", browser.kind)),
            can_open_tabs: browser.commands.contains(&CommandName::NewTab),
        };
        state.hosts.push(Host {
            browser: Arc::new(browser),
            target: Arc::new(target),
            number,
        });
        drop(state);
        Registration {
            broker: Arc::clone(self),
            number,
        }
    }

    pub fn hosts(&self) -> Vec<Arc<Target>> {
        self.state().targets(|_| true)
    }

    pub async fn execute(&self, task: Task) -> Answer {
        let limit = task.limit.unwrap_or(LIMIT);
        let request = Request {
            r#type: Default::default(),
            subscription_id: None,
            request_id: format!("browser_{}", Uuid::new_v4()),
            agent_id: task.caller.agent,
            cwd: task.caller.cwd,
            workspace_id: task.caller.workspace,
            command: task.command,
        };
        if let Command::ListTabs(_) = &request.command {
            return self.list_tabs(request, limit).await;
        }
        let host = self
            .state()
            .host_for(&request.command, task.host.as_deref());
        let host = host.and_then(|host| host.check(&request.command).map(|()| host));
        match host {
            Ok(host) => self.send(&host, request, true, limit).await,
            Err(fault) => fault.into(),
        }
    }

    /// Asks every app.
    async fn list_tabs(&self, request: Request, limit: Duration) -> Answer {
        let hosts = self.state().hosts.clone();
        if hosts.is_empty() {
            return nobody().into();
        }
        let refused = hosts
            .iter()
            .find_map(|host| host.check(&request.command).err());
        if let Some(fault) = refused {
            return fault.into();
        }
        if let [host] = &*hosts {
            return self.send(host, request, true, limit).await;
        }
        // All are asked before the first answer is awaited.
        let asked: Vec<_> = hosts
            .iter()
            .map(|host| {
                let mut request = request.clone();
                request.request_id += &format!(":{}", host.browser.subscription);
                self.send(host, request, false, limit)
            })
            .collect();
        let mut answers = vec![];
        for asked in asked {
            answers.push(asked.await);
        }
        let failed = |answer: &Answer| matches!(answer, Answer::Failed { .. });
        if let Some(at) = answers.iter().position(failed) {
            return answers.swap_remove(at);
        }
        let mut state = self.state();
        let mut all = vec![];
        for (host, answer) in hosts.iter().zip(answers) {
            let Answer::Done { result, .. } = answer else {
                continue;
            };
            if state.hosts.iter().any(|one| one.number == host.number) {
                state.learn(host, &result);
            }
            if let Done::Tabs(tabs) = result {
                all.extend(tabs);
            }
        }
        Answer::Done {
            result: Done::Tabs(all),
            dialogs: None,
        }
    }

    /// Sends at once, and returns what waits for the answer.
    fn send(
        &self,
        host: &Host,
        request: Request,
        shows_places: bool,
        limit: Duration,
    ) -> impl Future<Output = Answer> + '_ {
        let id = request.request_id.clone();
        let (sender, answer) = oneshot::channel();
        let mut state = self.state();
        let is_here = state.hosts.iter().any(|one| one.number == host.number);
        if is_here && host.browser.requests.send(request).is_ok() {
            let waiting = Waiting {
                host: host.clone(),
                shows_places,
                answer: sender,
            };
            state.waiting.insert(id.clone(), waiting);
        }
        drop(state);
        let ends = tokio::time::Instant::now() + limit;
        async move {
            match tokio::time::timeout_at(ends, answer).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => left().into(),
                Err(_) => {
                    self.state().waiting.remove(&id);
                    let message = format!(
                        "The browser host did not respond within {}ms. Try again or check the browser host.",
                        limit.as_millis()
                    );
                    Fault::passing(Code::BrowserTimeout, message).into()
                }
            }
        }
    }

    /// Takes the answer of an app that has these subscriptions. Answers to questions that nobody asked it
    /// are ignored.
    pub fn receive(&self, response: Response, subscriptions: &[String]) {
        let id = match &response {
            Response::Ok(done) => &done.request_id,
            Response::Error(failed) => &failed.request_id,
        };
        let mut state = self.state();
        let is_theirs =
            |waiting: &Waiting| subscriptions.contains(&waiting.host.browser.subscription);
        if !state.waiting.get(id).is_some_and(is_theirs) {
            return;
        }
        let Some(waiting) = state.waiting.remove(id) else {
            return;
        };
        let answer = match response {
            Response::Ok(done) => {
                let result = located(done.result, &waiting.host.target);
                if waiting.shows_places {
                    state.learn(&waiting.host, &result);
                }
                Answer::Done {
                    result,
                    dialogs: done.dialogs,
                }
            }
            Response::Error(failed) => {
                let BrowserAutomationError {
                    code,
                    message,
                    retryable,
                } = failed.error;
                Answer::Failed {
                    fault: Fault {
                        retryable: retryable == Some(true),
                        ..Fault::new(code, message)
                    },
                    dialogs: failed.dialogs,
                }
            }
        };
        // Whoever asked may have left.
        let _ = waiting.answer.send(answer);
    }
}

impl State {
    fn leave(&mut self, goes: impl Fn(&Host) -> bool) {
        self.hosts.retain(|host| !goes(host));
        // Without its sender, the command knows that the app is gone.
        self.waiting.retain(|_, waiting| !goes(&waiting.host));
    }

    fn targets(&self, fits: impl Fn(&Target) -> bool) -> Vec<Arc<Target>> {
        let all = self.hosts.iter().map(|host| &host.target);
        all.filter(|target| fits(target)).cloned().collect()
    }

    fn by_id(&self, id: &str) -> Option<Host> {
        let mut hosts = self.hosts.iter();
        hosts
            .find(|host| host.target.browser_host_id == id)
            .cloned()
    }

    fn host_for(&self, command: &Command, chosen: Option<&str>) -> Result<Host, Fault> {
        match tab_of(command) {
            Some(tab) => self.host_of_tab(tab),
            None => self.host_for_new_tab(chosen),
        }
    }

    fn host_for_new_tab(&self, chosen: Option<&str>) -> Result<Host, Fault> {
        if let Some(id) = chosen {
            return self.by_id(id).ok_or_else(|| {
                let message = "The selected browser host is not connected. Call browser_list_hosts to choose a connected host.";
                Fault::new(Code::BrowserNoHost, message)
            });
        }
        if self.hosts.is_empty() {
            return Err(nobody());
        }
        let mut able = self.hosts.iter().filter(|host| host.target.can_open_tabs);
        match (able.next(), able.next()) {
            (Some(only), None) => Ok(only.clone()),
            (None, _) => {
                let message = "None of the connected browser hosts support opening tabs.";
                Err(Fault::new(Code::BrowserUnsupported, message))
            }
            _ => Err(Fault::ambiguous(
                self.targets(|target| target.can_open_tabs),
            )),
        }
    }

    fn host_of_tab(&self, tab: &str) -> Result<Host, Fault> {
        if let Some(id) = self.places.get(tab) {
            return self.by_id(id).ok_or_else(|| {
                let message = format!("The app hosting browser tab {tab} disconnected.");
                Fault::passing(Code::BrowserNoHost, message)
            });
        }
        match &*self.hosts {
            [] => Err(nobody()),
            [only] => Ok(only.clone()),
            _ => Err(Fault::new(
                Code::BrowserTabNotFound,
                format!(
                    "Browser tab {tab} is not associated with a connected browser automation host. Call browser_list_tabs and use one of the returned browserId values."
                ),
            )),
        }
    }

    /// Keeps where tabs are.
    fn learn(&mut self, host: &Host, result: &Done) {
        let id = &host.target.browser_host_id;
        let mut is_at = |tab: &str| {
            self.places.insert(tab.to_owned(), id.clone());
        };
        match result {
            Done::Tabs(tabs) => tabs.iter().for_each(|(tab, _)| is_at(&tab.browser_id)),
            Done::NewTab(tab, _) => is_at(&tab.browser_id),
            Done::Other(Outcome::CloseTab(closed)) => {
                self.places.remove(&closed.browser_id);
            }
            Done::Other(other) => {
                if let Some(tab) = tab_in(other) {
                    is_at(tab);
                }
            }
        }
    }
}

impl Host {
    fn check(&self, command: &Command) -> Result<(), Fault> {
        let name = command.tag();
        if known(name).is_some_and(|name| self.browser.commands.contains(&name)) {
            return Ok(());
        }
        let kind = match self.browser.kind.trim() {
            "" => "browser host",
            kind => kind,
        };
        let message =
            format!("Browser automation command \"{name}\" is not supported by the {kind}.");
        Err(Fault::new(Code::BrowserUnsupported, message))
    }
}

fn new_id() -> String {
    let mut id = String::new();
    for byte in rand::random::<[u8; 32]>() {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

fn nobody() -> Fault {
    let message = "No browser automation host is connected.";
    Fault::passing(Code::BrowserNoHost, message)
}

fn left() -> Fault {
    let message = "The browser automation host disconnected before responding.";
    Fault::passing(Code::BrowserNoHost, message)
}

/// Paseo reads a missing field as `false`.
fn located(result: Outcome, target: &Arc<Target>) -> Done {
    match result {
        Outcome::NewTab(tab) => Done::NewTab(tab, Arc::clone(target)),
        Outcome::ListTabs(list) => {
            let tabs = list.tabs.into_iter().map(|mut tab| {
                tab.is_active.get_or_insert(false);
                tab.is_loading.get_or_insert(false);
                (tab, Arc::clone(target))
            });
            Done::Tabs(tabs.collect())
        }
        other => Done::Other(other),
    }
}

/// The tab that a command is for. `None` if it is for none.
pub(crate) fn tab_of(command: &Command) -> Option<&str> {
    Some(match command {
        Command::ListTabs(_) | Command::NewTab(_) => return None,
        Command::Snapshot(it) => &it.args.browser_id,
        Command::Click(it) => &it.args.browser_id,
        Command::Fill(it) => &it.args.browser_id,
        Command::Wait(it) => &it.args.browser_id,
        Command::Type(it) => &it.args.browser_id,
        Command::Keypress(it) => &it.args.browser_id,
        Command::Navigate(it) => &it.args.browser_id,
        Command::Back(it) => &it.args.browser_id,
        Command::Forward(it) => &it.args.browser_id,
        Command::Reload(it) => &it.args.browser_id,
        Command::Screenshot(it) => &it.args.browser_id,
        Command::Upload(it) => &it.args.browser_id,
        Command::Select(it) => &it.args.browser_id,
        Command::Hover(it) => &it.args.browser_id,
        Command::Drag(it) => &it.args.browser_id,
        Command::Logs(it) => &it.args.browser_id,
        Command::Evaluate(it) => &it.args.browser_id,
        Command::Scroll(it) => &it.args.browser_id,
        Command::Resize(it) => &it.args.browser_id,
        Command::CloseTab(it) => &it.args.browser_id,
    })
}

/// The same for a result.
fn tab_in(result: &Outcome) -> Option<&str> {
    Some(match result {
        Outcome::ListTabs(_) => return None,
        Outcome::NewTab(it) => &it.browser_id,
        Outcome::Snapshot(it) => &it.browser_id,
        Outcome::Click(it) => &it.browser_id,
        Outcome::Fill(it) => &it.browser_id,
        Outcome::Wait(it) => &it.browser_id,
        Outcome::Type(it) => &it.browser_id,
        Outcome::Keypress(it) => &it.browser_id,
        Outcome::Navigate(it) => &it.browser_id,
        Outcome::Back(it) => &it.browser_id,
        Outcome::Forward(it) => &it.browser_id,
        Outcome::Reload(it) => &it.browser_id,
        Outcome::Screenshot(it) => &it.browser_id,
        Outcome::Upload(it) => &it.browser_id,
        Outcome::Select(it) => &it.browser_id,
        Outcome::Hover(it) => &it.browser_id,
        Outcome::Drag(it) => &it.browser_id,
        Outcome::Logs(it) => &it.browser_id,
        Outcome::Evaluate(it) => &it.browser_id,
        Outcome::Scroll(it) => &it.browser_id,
        Outcome::Resize(it) => &it.browser_id,
        Outcome::CloseTab(it) => &it.browser_id,
    })
}

#[cfg(test)]
mod tests;
