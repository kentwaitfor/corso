//! Watches agents on other daemons for agents of this one that follow them.
//!
//! The other daemon sends its news without the agent's last words, so this asks for the agent
//! again when something ended. News that comes meanwhile waits, to keep the order.

use std::collections::VecDeque;
use std::sync::Weak;
use std::time::Duration;

use corso_agents::followers::{LONGEST_RETRY, Lookout, RETRY, Show};
use corso_core::agents::following::{FarEvent, FarView, First, How, Shown};
use corso_core::agents::{Status, parent_and_server};
use corso_protocol::{AgentSnapshotPayload, AgentStatus};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout_at};

use super::Daemon;
use super::describe_agent::same_form;
use super::far::{PATIENCE, Setback, Visit, answer};

/// How long the other daemon looks whether a new turn begins, after an agent seems to rest. The
/// answer can take [`SLOW`] longer.
const MOMENT: Duration = Duration::from_millis(100);
const SLOW: Duration = Duration::from_secs(5);

/// Looks at agents on other hosts for this daemon.
pub struct RemoteLookout(pub Weak<Daemon>);

impl Lookout for RemoteLookout {
    fn watch(&self, server: String, agent: String, show: Show) -> BoxFuture<'static, ()> {
        let daemon = self.0.clone();
        async move {
            let mut wait = RETRY;
            loop {
                let Some(here) = daemon.upgrade() else { return };
                let there = Visit::begin(&here, &server).await;
                drop(here);
                let setback = match there {
                    Err(setback) => setback,
                    Ok(there) => {
                        let mut look = Look::new(there, &server, &agent, &show);
                        let setback = look.go_on().await;
                        if look.has_shown {
                            wait = RETRY;
                        }
                        setback
                    }
                };
                let Some(here) = daemon.upgrade() else { return };
                let known = here.hosts.directory().map(|directory| {
                    let mut hosts = directory.hosts.iter();
                    hosts.any(|host| host.server_id.as_ref() == Some(&server))
                });
                drop(here);
                if matches!(known, Ok(false)) {
                    return show(FarEvent::Removed);
                }
                show(FarEvent::Away);
                tracing::debug!(error = setback.text, "a followed agent cannot be seen");
                sleep(wait).await;
                wait = LONGEST_RETRY.min(wait * 2);
            }
        }
        .boxed()
    }
}

/// One look at an agent, until the line breaks.
struct Look<'a> {
    there: Visit,
    server: &'a str,
    agent: &'a str,
    show: &'a Show,
    has_shown: bool,
    last: Option<FarView>,
    jobs: VecDeque<Job>,
    reads: Option<Reading>,
}

enum Job {
    Show(FarEvent),
    Read(Why),
}

/// Why the agent is asked for again.
enum Why {
    Began,
    Shown(Shown),
    Answered(String),
}

struct Reading {
    /// The request that it waits for.
    id: String,
    until: Instant,
    why: Why,
    /// The agent is there and rests, but it may begin again.
    rests: bool,
}

impl<'a> Look<'a> {
    fn new(there: Visit, server: &'a str, agent: &'a str, show: &'a Show) -> Self {
        Self {
            there,
            server,
            agent,
            show,
            has_shown: false,
            last: None,
            jobs: VecDeque::new(),
            reads: None,
        }
    }

    async fn go_on(&mut self) -> Setback {
        let Err(setback) = self.try_to_go_on().await;
        setback
    }

    async fn try_to_go_on(&mut self) -> Result<std::convert::Infallible, Setback> {
        let timeline = self.there.request(json!({
            "type": "agent.timeline.set_subscription.request",
            "agentIds": [self.agent],
        }))?;
        let mut agents = json!({ "type": "fetch_agents_request", "subscribe": {} });
        if self.there.offers("backgroundWorkspaces") {
            agents["includeBackground"] = true.into();
        }
        let agents = self.there.request(agents)?;
        let until = Instant::now() + PATIENCE;
        let mut opens = vec![timeline.clone(), agents];
        // It ends when the agent rests or has a question.
        let mut first = None;
        loop {
            self.work()?;
            let until = match (&opens[..], &self.reads) {
                ([], None) => None,
                ([], Some(reads)) => Some(reads.until),
                (_, None) => Some(until),
                (_, Some(reads)) => Some(until.min(reads.until)),
            };
            let mut message = match until {
                None => self.there.hear().await?,
                Some(until) => match timeout_at(until, self.there.hear()).await {
                    Ok(message) => message?,
                    Err(_) => return Err(Setback::new("The other daemon does not answer")),
                },
            };
            let id = message["payload"]["requestId"].as_str();
            let id = id.unwrap_or_default().to_owned();
            if let Some(index) = opens.iter().position(|open| *open == id) {
                opens.remove(index);
                // Without the list of agents the rest still works.
                if id == timeline {
                    let error = answer(&mut message)?["error"].take();
                    if let Some(error) = error.as_str() {
                        return Err(Setback::new(error));
                    }
                }
                if opens.is_empty() {
                    self.jobs.push_back(Job::Read(Why::Began));
                }
            } else if self.reads.as_ref().is_some_and(|reads| reads.id == id) {
                let answer = answer(&mut message)?;
                if let Some(Why::Began) = self.read(answer)? {
                    let request = json!({
                        "type": "wait_for_finish_request", "agentId": self.agent,
                    });
                    first = Some(self.there.request(request)?);
                }
            } else if first.as_ref() == Some(&id) {
                first = None;
                let begun = self.first(answer(&mut message)?)?;
                self.shows(begun);
            } else {
                self.hears(&mut message)?;
            }
        }
    }

    fn shows(&mut self, event: FarEvent) {
        self.has_shown = true;
        (self.show)(event);
    }

    /// Does the next jobs, until one has to wait for an answer.
    fn work(&mut self) -> Result<(), Setback> {
        while self.reads.is_none() {
            match self.jobs.pop_front() {
                None => break,
                Some(Job::Show(event)) => self.shows(event),
                Some(Job::Read(why)) => {
                    let request = json!({ "type": "fetch_agent_request", "agentId": self.agent });
                    self.reads = Some(Reading {
                        id: self.there.request(request)?,
                        until: Instant::now() + PATIENCE,
                        why,
                        rests: false,
                    });
                }
            }
        }
        Ok(())
    }

    /// Goes on with what is read. Returns why it was read once that is done.
    fn read(&mut self, mut answer: Value) -> Result<Option<Why>, Setback> {
        let Some(reads) = self.reads.take() else {
            return Ok(None);
        };
        let (view, words) = if reads.rests {
            if answer["status"] == "timeout" {
                // The agent works again, and what ended is not known.
                if let Why::Answered(id) = &reads.why {
                    self.shows(FarEvent::Answered(id.clone()));
                }
                return Ok(Some(reads.why));
            }
            self.outcome(&mut answer)?
        } else {
            if let Some(error) = answer["error"].as_str().filter(|error| !error.is_empty()) {
                return Err(Setback::new(error));
            }
            let view = self.view(answer["agent"].take())?;
            let rests = view.as_ref().is_some_and(|view| {
                let working = matches!(view.status, Status::Running | Status::Initializing);
                !view.is_archived && (!working || !view.requests.is_empty())
            });
            if rests {
                let request = json!({
                    "type": "wait_for_finish_request",
                    "agentId": self.agent,
                    "timeoutMs": MOMENT.as_millis(),
                });
                self.reads = Some(Reading {
                    id: self.there.request(request)?,
                    until: Instant::now() + MOMENT + SLOW,
                    rests,
                    ..reads
                });
                return Ok(None);
            }
            (view, None)
        };
        self.last.clone_from(&view);
        let shown = |what| FarEvent::Shown {
            view: view.map(Box::new),
            answer: words,
            what,
        };
        self.shows(match &reads.why {
            Why::Began => shown(Shown::State),
            Why::Shown(what) => shown(what.clone()),
            Why::Answered(id) => FarEvent::Answered(id.clone()),
        });
        Ok(Some(reads.why))
    }

    /// The agent after the wait for its end, and its last words.
    fn outcome(&self, answer: &mut Value) -> Result<(Option<FarView>, Option<String>), Setback> {
        let view = self.view(answer["final"].take())?;
        let error = answer["error"].as_str().filter(|error| !error.is_empty());
        if let (None, Some(error)) = (&view, error)
            && error != format!("Agent not found: {}", self.agent)
        {
            return Err(Setback::new(error));
        }
        let words = answer["lastMessage"].as_str().map(str::to_owned);
        Ok((view, words))
    }

    fn first(&self, mut found: Value) -> Result<FarEvent, Setback> {
        let (view, answer) = self.outcome(&mut found)?;
        let how = match found["status"].as_str() {
            Some("permission") => First::Asks,
            Some("error") => First::Failed(found["error"].as_str().map(str::to_owned)),
            _ => First::Rests,
        };
        Ok(FarEvent::First {
            view: view.map(Box::new),
            answer,
            how,
        })
    }

    fn view(&self, agent: Value) -> Result<Option<FarView>, Setback> {
        let agent: Option<AgentSnapshotPayload> =
            serde_json::from_value(agent).map_err(|error| Setback::new(error.to_string()))?;
        Ok(agent.map(|agent| view_of(&agent, self.server)))
    }

    /// Handles something that the other daemon says by itself.
    fn hears(&mut self, message: &mut Value) -> Result<(), Setback> {
        let kind = message["type"].take();
        let payload = &mut message["payload"];
        match kind.as_str() {
            Some("agent_update") if payload["kind"] == "remove" => {
                if payload["agentId"] == self.agent {
                    self.last = None;
                    self.jobs.push_back(Job::Show(FarEvent::Shown {
                        view: None,
                        answer: None,
                        what: Shown::State,
                    }));
                }
            }
            Some("agent_update") if payload["agent"]["id"] == self.agent => {
                let Some(view) = self.view(payload["agent"].take())? else {
                    return Ok(());
                };
                let last = self.last.replace(view.clone());
                let last = last.as_ref();
                let moved = last.is_some_and(|last| last.parent != view.parent);
                let waited =
                    last.is_some_and(|last| last.status == Status::Idle && last.waits_there > 0);
                if view.is_archived || moved || view.status == Status::Error || view.is_active() {
                    self.jobs.push_back(Job::Show(FarEvent::Shown {
                        view: Some(Box::new(view)),
                        answer: None,
                        what: Shown::State,
                    }));
                } else if waited {
                    self.jobs.push_back(Job::Read(Why::Shown(Shown::State)));
                }
            }
            Some("agent_stream") if payload["agentId"] == self.agent => {
                match happened(&mut payload["event"]) {
                    // What an agent does with its tools has to be known before it ends.
                    Some(Job::Show(event @ FarEvent::Tool { .. })) => self.shows(event),
                    Some(job) => self.jobs.push_back(job),
                    None => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn happened(event: &mut Value) -> Option<Job> {
    let text = |event: &Value, name: &str| event[name].as_str().map(str::to_owned);
    let ended = |how| {
        Job::Read(Why::Shown(Shown::Ended {
            how,
            turn: text(event, "turnId"),
            next_turn: event["nextTurnPending"] == true,
        }))
    };
    Some(match event["type"].as_str()? {
        "timeline" => {
            let item = &event["item"];
            if item["type"] != "tool_call" || !item["agentMessage"].is_null() {
                return None;
            }
            Job::Show(FarEvent::Tool {
                call: text(item, "callId")?,
                name: text(item, "name")?,
                running: item["status"] == "running",
            })
        }
        "turn_started" => Job::Show(FarEvent::Started),
        "turn_completed" => ended(How::Completed),
        "turn_canceled" => ended(How::Canceled),
        "turn_failed" => ended(How::Failed(text(event, "error").unwrap_or_default())),
        "permission_requested" => {
            let request = serde_json::from_value(event["request"].take());
            let request = request.inspect_err(|error| {
                tracing::warn!(%error, "a question on another daemon cannot be read");
            });
            Job::Read(Why::Shown(Shown::Asked(Box::new(request.ok()?))))
        }
        "permission_resolved" => Job::Read(Why::Answered(text(event, "requestId")?)),
        _ => return None,
    })
}

/// `server` is the daemon that shows the agent.
pub fn view_of(agent: &AgentSnapshotPayload, server: &str) -> FarView {
    let count = |count: Option<i64>| count.and_then(|count| usize::try_from(count).ok());
    let waits_for = count(agent.waiting_on);
    let labels = agent.labels.as_ref();
    let label = |name: &str| labels?.get(name).map(String::as_str);
    let parent = parent_and_server(label, server);
    FarView {
        title: agent.title.clone(),
        status: match agent.status {
            AgentStatus::Initializing => Status::Initializing,
            AgentStatus::Idle => Status::Idle,
            AgentStatus::Running => Status::Running,
            AgentStatus::Error => Status::Error,
            AgentStatus::Closed => Status::Closed,
        },
        is_archived: agent.archived_at.iter().flatten().any(|at| !at.is_empty()),
        error: agent.last_error.clone(),
        requests: agent
            .pending_permissions
            .iter()
            .filter_map(|request| same_form(request).ok())
            .collect(),
        updated_at: agent.updated_at.clone(),
        waits_for,
        waits_there: count(agent.local_waiting_on).or(waits_for).unwrap_or(0),
        parent: parent.map(|(agent, server)| (agent.into(), server.into())),
    }
}
