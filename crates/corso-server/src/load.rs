//! How much the daemon has to do for its clients: which requests take long, and every half minute
//! what came and went. The names and the numbers are Paseo's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use corso_protocol::{
    AgentStreamEventPayload, AgentTimelineItemPayload as Item, DaemonFrame,
    SessionInboundMessage as Request, SessionOutboundMessage as Answer,
};
use corso_system::log_values::Json;
use corso_system::machine;
use serde::Serialize;
use serde_json::{Value, json};

use super::Daemon;
use super::sessions::{SERVER, Session};
use crate::lifecycle::begun;

/// A request that takes this long is in the log.
const SLOW: Duration = Duration::from_millis(500);
/// How often the log says how much there was.
const WINDOW: Duration = Duration::from_secs(30);

/// So many kinds are in each list, the most frequent first.
const FEW: usize = 12;
const MANY: usize = 20;
const SLOWEST: usize = 15;

/// What happened to connections.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counters {
    pub connected_awaiting_hello: u64,
    pub hello_resumed: u64,
    pub hello_new: u64,
    pub pending_disconnected: u64,
    pub session_disconnected_waiting_reconnect: u64,
    pub session_socket_disconnected_attached: u64,
    pub session_cleanup: u64,
    pub validation_failed: u64,
    pub binary_before_hello_rejected: u64,
    pub pending_message_rejected_before_hello: u64,
    pub unexpected_hello_on_active_connection: u64,
    pub relay_external_socket_attached: u64,
    pub origin_rejected: u64,
    pub host_rejected: u64,
}

#[derive(Debug, Default)]
struct Counts(HashMap<String, u64>);

impl Counts {
    fn add(&mut self, what: &str) {
        match self.0.get_mut(what) {
            Some(count) => *count += 1,
            None => {
                self.0.insert(what.into(), 1);
            }
        }
    }

    fn top(self, most: usize) -> Vec<(String, u64)> {
        let mut all: Vec<_> = self.0.into_iter().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(most);
        all
    }
}

/// What came and went since the log last said it.
#[derive(Debug, Default)]
struct Window {
    counters: Counters,
    came: Counts,
    requests: Counts,
    went: Counts,
    answers: Counts,
    news: Counts,
    news_of: Counts,
    bytes: Counts,
    /// How many bytes waited for a client each time that another message joined them.
    waiting: Vec<usize>,
    took: HashMap<&'static str, Vec<Duration>>,
    /// The most requests of one client at the same time.
    peak: usize,
}

impl Window {
    fn written(self) -> Value {
        json!({
            "counters": self.counters,
            "inboundMessageTypesTop": self.came.top(FEW),
            "inboundSessionRequestTypesTop": self.requests.top(MANY),
            "outboundMessageTypesTop": self.went.top(FEW),
            "outboundSessionMessageTypesTop": self.answers.top(MANY),
            "outboundAgentStreamTypesTop": self.news.top(MANY),
            "outboundAgentStreamAgentsTop": self.news_of.top(MANY),
            "outboundBinaryFrameTypesTop": self.bytes.top(FEW),
            "bufferedAmount": waiting(self.waiting),
            "latency": latency(self.took),
        })
    }
}

fn waiting(mut sizes: Vec<usize>) -> Value {
    sizes.sort_unstable();
    let high = (sizes.len() * 95).div_ceil(100).saturating_sub(1);
    let at = |index: usize| sizes.get(index).copied().unwrap_or_default();
    json!({ "p95": at(high), "max": at(sizes.len().saturating_sub(1)) })
}

fn latency(took: HashMap<&'static str, Vec<Duration>>) -> Vec<Value> {
    let mut all: Vec<_> = took
        .into_iter()
        .map(|(kind, mut times)| {
            times.sort_unstable();
            (times.iter().sum::<Duration>(), kind, times)
        })
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    all.truncate(SLOWEST);
    let written = all.into_iter().map(|(total, kind, times)| {
        json!({
            "type": kind,
            "count": times.len(),
            "minMs": rounded(times[0]),
            "maxMs": rounded(times[times.len() - 1]),
            "p50Ms": rounded(times[times.len() / 2]),
            "totalMs": rounded(total),
        })
    });
    written.collect()
}

fn rounded(time: Duration) -> u64 {
    (time.as_secs_f64() * 1000.0).round() as u64
}

/// Shared by all connections.
#[derive(Debug, Clone, Default)]
pub struct Load(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    window: Window,
    /// The requests that the daemon works on.
    active: Vec<Active>,
    /// The number of the next request.
    next: u64,
}

#[derive(Debug, Clone)]
struct Active {
    number: u64,
    session: String,
    /// The most requests at the same time since this one began, of its client and of all.
    peak: usize,
    peak_of_all: usize,
}

/// A request that the daemon works on. It is done when this is dropped.
pub struct Working {
    load: Load,
    session: Arc<Session>,
    kind: &'static str,
    /// The plugin and what was asked of it. All such requests have the same kind.
    plugin: Option<(String, String)>,
    since: Instant,
    number: u64,
    at_start: usize,
    all_at_start: usize,
}

impl Load {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Every change is a single step, so the numbers are whole after a panic.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn count(&self, count: impl FnOnce(&mut Counters)) {
        count(&mut self.lock().window.counters);
    }

    /// A message came. `kind` is what it says of itself.
    pub fn came(&self, kind: &str) {
        self.lock().window.came.add(kind);
    }

    /// A message goes out to a client for whom so many bytes `wait`.
    pub fn goes(&self, frame: &DaemonFrame, wait: usize) {
        let window = &mut self.lock().window;
        window.waiting.push(wait);
        let DaemonFrame::Session(session) = frame else {
            window.went.add(frame.tag());
            return;
        };
        window.went.add("session_message");
        window.answers.add(session.message.tag());
        if let Answer::AgentStream(news) = &session.message {
            let news = &news.payload;
            window.news_of.add(&news.agent_id);
            match &news.event {
                AgentStreamEventPayload::Timeline(it) => window.news.add(item(&it.item)),
                event => window.news.add(event.tag()),
            }
        }
    }

    /// The same for bytes, such as what a terminal shows.
    pub fn bytes_go(&self, wait: usize) {
        let window = &mut self.lock().window;
        window.waiting.push(wait);
        window.bytes.add("binary");
    }

    pub fn begin(&self, session: &Arc<Session>, request: &Request) -> Working {
        let kind = request.tag();
        let mut state = self.lock();
        state.window.requests.add(kind);
        let of_client = |one: &&Active| one.session == session.id;
        let at_start = state.active.iter().filter(of_client).count() + 1;
        let all_at_start = state.active.len() + 1;
        for one in &mut state.active {
            if one.session == session.id {
                one.peak = one.peak.max(at_start);
            }
            one.peak_of_all = one.peak_of_all.max(all_at_start);
        }
        state.window.peak = state.window.peak.max(at_start);
        let number = state.next;
        state.next += 1;
        state.active.push(Active {
            number,
            session: session.id.clone(),
            peak: at_start,
            peak_of_all: all_at_start,
        });
        Working {
            load: self.clone(),
            session: Arc::clone(session),
            kind,
            since: Instant::now(),
            plugin: match request {
                Request::PluginRpcInvokeRequest(it) => {
                    Some((it.plugin_id.clone(), it.method.clone()))
                }
                Request::PluginRpcSubscribeRequest(it) => {
                    Some((it.plugin_id.clone(), it.method.clone()))
                }
                _ => None,
            },
            number,
            at_start,
            all_at_start,
        }
    }

    /// What there was, and how many requests go on. It begins anew.
    fn take(&self) -> (Window, usize) {
        let mut state = self.lock();
        (std::mem::take(&mut state.window), state.active.len())
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        let took = self.since.elapsed();
        let mut state = self.load.lock();
        state.window.took.entry(self.kind).or_default().push(took);
        let place = state.active.iter().position(|it| it.number == self.number);
        let Some(done) = place.map(|place| state.active.swap_remove(place)) else {
            return;
        };
        drop(state);
        if took >= SLOW {
            tracing::warn!(
                module = SERVER,
                shared = ?self.session.mark,
                requestType = self.kind,
                pluginId = self.plugin.as_ref().map(|(plugin, _)| &**plugin),
                method = self.plugin.as_ref().map(|(_, method)| &**method),
                durationMs = rounded(took),
                inflightRequests = done.peak,
                inflightAtStart = self.at_start,
                daemonInflightRequests = done.peak_of_all,
                daemonInflightAtStart = self.all_at_start,
                "ws_slow_request"
            );
        }
    }
}

fn item(item: &Item) -> &'static str {
    match item {
        Item::UserMessage(_) => "timeline:user_message",
        Item::AssistantMessage(_) => "timeline:assistant_message",
        Item::Reasoning(_) => "timeline:reasoning",
        Item::Option(_) => "timeline:tool_call",
        Item::Todo(_) => "timeline:todo",
        Item::Error(_) => "timeline:error",
        Item::Notification(_) => "timeline:notification",
        Item::Compaction(_) => "timeline:compaction",
        Item::Plugin(_) => "timeline:plugin",
        Item::ProviderSwitch(_) => "timeline:provider_switch",
    }
}

/// Says every half minute how much there was, and once more when the daemon stops.
pub async fn report(daemon: Arc<Daemon>) {
    let mut since = Instant::now();
    let started = since;
    loop {
        let stopping = daemon.stopping.follow();
        let last = tokio::select! {
            () = tokio::time::sleep(WINDOW) => false,
            () = begun(stopping) => true,
        };
        let took = std::mem::replace(&mut since, Instant::now()).elapsed();
        say(&daemon, took, started.elapsed(), last).await;
        if last {
            return;
        }
    }
}

async fn say(daemon: &Daemon, window: Duration, up: Duration, last: bool) {
    if !tracing::enabled!(tracing::Level::INFO) {
        return;
    }
    let (counted, inflight) = daemon.sessions.load().take();
    let peak = counted.peak;
    let sessions = daemon.sessions.all();
    let connections: Vec<_> = sessions.iter().map(|session| session.seen().1).collect();
    let connected = connections.iter().filter(|count| **count > 0).count();
    let agents = daemon.agents.all(false).await;
    let mut lifecycles = Counts::default();
    for agent in &agents {
        let status = json!(super::describe_agent::status(agent.status()));
        lifecycles.add(status.as_str().unwrap_or_default());
    }
    let mut all = json!({
        "windowMs": rounded(window),
        "final": last,
        "sessions": {
            "activeConnections": connected,
            "externalSessionKeys": sessions.len(),
            "reconnectGraceSessions": sessions.len() - connected,
        },
        "sockets": {
            "activeSockets": connections.iter().sum::<usize>(),
            "pendingConnections": daemon.sessions.pending(),
        },
    });
    let rest = json!({
        "uptimeSeconds": (up.as_secs_f64() * 1000.0).round() / 1000.0,
        "memory": { "rss": machine::memory_used().await },
        "runtime": { "inflightRequests": inflight, "peakInflightRequests": peak },
        "agents": {
            "total": agents.len(),
            "byLifecycle": lifecycles.0,
            "withActiveForegroundTurn": agents.iter().filter(|agent| agent.turn().is_some()).count(),
        },
    });
    for part in [counted.written(), rest] {
        if let (Value::Object(all), Value::Object(part)) = (&mut all, part) {
            all.extend(part);
        }
    }
    // These are the fields themselves, and not one with all of them.
    tracing::info!(module = SERVER, shared = ?Json(&all), "ws_runtime_metrics");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: &str) -> Request {
        serde_json::from_value(json!({ "type": kind, "requestId": "r" })).unwrap()
    }

    #[test]
    fn knows_how_many_requests_there_were_at_the_same_time() {
        let load = Load::default();
        let (one, two) = (Session::of("one"), Session::of("two"));
        let first = load.begin(&one, &request("diagnostics.request"));
        let second = load.begin(&one, &request("diagnostics.request"));
        let other = load.begin(&two, &request("diagnostics.request"));
        assert_eq!((second.at_start, second.all_at_start), (2, 2));
        assert_eq!((other.at_start, other.all_at_start), (1, 3));
        let peaks = |working: &Working| {
            let state = load.lock();
            let one = state.active.iter().find(|it| it.number == working.number);
            one.map(|it| (it.peak, it.peak_of_all))
        };
        assert_eq!(peaks(&first), Some((2, 3)));
        assert_eq!(peaks(&other), Some((1, 3)));
        drop(second);
        let (window, active) = load.take();
        assert_eq!((active, window.peak), (2, 2));
        let written = window.written();
        assert_eq!(
            written["inboundSessionRequestTypesTop"],
            json!([["diagnostics.request", 3]])
        );
        assert_eq!(written["latency"][0]["count"], 1);
        drop((first, other));
        assert_eq!(load.take().1, 0);
    }

    #[test]
    fn measures_as_paseo_does() {
        assert_eq!(waiting(vec![]), json!({ "p95": 0, "max": 0 }));
        assert_eq!(
            waiting((1..=100).collect()),
            json!({ "p95": 95, "max": 100 })
        );
        let ms = |ms: &[u64]| ms.iter().map(|ms| Duration::from_millis(*ms)).collect();
        let times = HashMap::from([("fast", ms(&[1])), ("slow", ms(&[30, 10, 20, 40]))]);
        let slow = json!({ "type": "slow", "count": 4, "minMs": 10, "maxMs": 40, "p50Ms": 30, "totalMs": 100 });
        let fast =
            json!({ "type": "fast", "count": 1, "minMs": 1, "maxMs": 1, "p50Ms": 1, "totalMs": 1 });
        assert_eq!(latency(times), [slow, fast]);
    }
}
