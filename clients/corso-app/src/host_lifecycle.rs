//! Restarts and updates a daemon, as Paseo's settings do. The daemon answers before it stops. It
//! is done once another process of it answers.

use std::time::Duration;

use corso_client::questions::Failure;
use corso_network::{Client, News};
use corso_protocol::{
    DaemonGetStatusRequest, DaemonGetStatusResponsePayload,
    DaemonUpdateProgressMessagePayloadPhase as WirePhase, DaemonUpdateRequestMessage,
    RestartServerRequestMessage, SessionOutboundMessage,
};
use corso_settings::host::Phase;
use corso_settings_view::Tell;
use gpui::{App, AsyncApp, Task};

use crate::daemon::why;

const BETWEEN_LOOKS: Duration = Duration::from_millis(250);
const PATIENCE: Duration = Duration::from_mins(10);

/// The process that answers for a daemon.
#[derive(Debug, Clone, PartialEq)]
struct Worker {
    pid: f64,
    server_id: String,
    version: Option<String>,
    /// What may still run of the terminals that it was to close.
    left: Vec<String>,
}

impl From<&DaemonGetStatusResponsePayload> for Worker {
    fn from(told: &DaemonGetStatusResponsePayload) -> Self {
        let left = told.terminal_cleanup_unconfirmed.iter().flatten();
        let left = left.map(|left| {
            let (pid, role) = (left.pid.0, &left.role);
            format!("pid {pid} ({role}): {} ({})", left.reason, left.detail)
        });
        Self {
            pid: told.pid.0,
            server_id: told.server_id.clone(),
            version: told.version.clone().flatten(),
            left: left.collect(),
        }
    }
}

/// Whether the connection is only gone for now.
const fn may_come_back(failure: &Failure) -> bool {
    matches!(failure, Failure::Lost { .. } | Failure::TimedOut(_))
}

async fn worker(client: &Client) -> Result<Worker, Failure> {
    let asked = DaemonGetStatusRequest {
        r#type: Default::default(),
        request_id: String::new(),
        include_providers: None,
        force_refresh: None,
    };
    let answer = client.ask(asked).await?;
    Ok(Worker::from(&answer.payload))
}

/// Waits for another process than `before`.
async fn next_worker(client: &Client, before: &Worker, cx: &AsyncApp) -> Result<Worker, String> {
    let clock = cx.background_executor();
    let ends = clock.now() + PATIENCE;
    while clock.now() < ends {
        match worker(client).await {
            Ok(now) if now.server_id != before.server_id => {
                return Err("Daemon identity changed".into());
            }
            Ok(now) if now.pid.to_bits() != before.pid.to_bits() => return Ok(now),
            Ok(_) => {}
            Err(failure) if may_come_back(&failure) => {}
            Err(failure) => return Err(why(failure)),
        }
        clock.timer(BETWEEN_LOOKS).await;
    }
    Err("Replacement worker could not be confirmed. Check daemon status and logs.".into())
}

pub(crate) fn restart(
    client: Client,
    closes_terminals: bool,
    cx: &App,
) -> Task<Result<(), String>> {
    cx.spawn(async move |cx| {
        let before = worker(&client).await.map_err(why)?;
        let asked = RestartServerRequestMessage {
            r#type: Default::default(),
            reason: Some(format!("settings_daemon_restart_{}", before.server_id)),
            request_id: String::new(),
            kill_terminals: closes_terminals.then_some(true),
        };
        let was_heard = match client.ask(asked).await {
            Ok(_) => true,
            Err(failure) if may_come_back(&failure) => false,
            Err(failure) => return Err(why(failure)),
        };
        let now = next_worker(&client, &before, cx).await;
        let now = now.map_err(|why| format!("Restart acknowledged: {was_heard}. Error: {why}"))?;
        if closes_terminals && !now.left.is_empty() {
            return Err(left_running(&now.left));
        }
        Ok(())
    })
}

fn left_running(left: &[String]) -> String {
    format!(
        "The daemon restarted, but closing its terminals was not confirmed; these processes may \
        still be running:\n{}\nStopping the daemon retries the cleanup.",
        left.join("\n")
    )
}

pub(crate) fn update(client: Client, tell: Tell, cx: &App) -> Task<Result<String, String>> {
    let mut news = client.follow();
    let follow = cx.spawn(async move |cx| {
        while let Some(news) = news.recv().await {
            let News::Message(message) = news else {
                continue;
            };
            if let SessionOutboundMessage::DaemonUpdateProgress(told) = &*message {
                let phase = match told.payload.phase {
                    WirePhase::Starting => Phase::Starting,
                    WirePhase::Downloading => Phase::Downloading,
                    WirePhase::Installing => Phase::Installing,
                    WirePhase::Complete => Phase::Complete,
                };
                cx.update(|cx| tell(phase, cx));
            }
        }
    });
    cx.spawn(async move |cx| {
        // It ends with this.
        let _follow = follow;
        let before = worker(&client).await.map_err(why)?;
        let asked = DaemonUpdateRequestMessage {
            r#type: Default::default(),
            request_id: String::new(),
        };
        let answer = client.ask(asked).await.map_err(why)?;
        let told = &answer.payload;
        if !told.success {
            let why = told.error.clone();
            return Err(why.unwrap_or_else(|| "Package installation failed".into()));
        }
        let now = next_worker(&client, &before, cx).await;
        let now = now.and_then(|now| match (&now.version, &told.new_version) {
            (Some(now), Some(installed)) if now == installed => Ok(now.clone()),
            (now, installed) => Err(format!(
                "Expected installed version {}; observed worker {}.",
                installed.as_deref().unwrap_or("unknown"),
                now.as_deref().unwrap_or("null"),
            )),
        });
        now.map_err(|why| {
            format!("Package installed; replacement worker version was not confirmed. Error: {why}")
        })
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use corso_client::hello::{ClientId, Introduction};
    use corso_hosts::Connection;
    use corso_protocol::WSClientType;
    use futures_util::{SinkExt, StreamExt};
    use gpui::TestAppContext;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio::runtime::Runtime;
    use tokio_tungstenite::accept_async;

    use super::*;

    /// What a made-up daemon does when it is to restart or update itself.
    #[derive(Clone, Copy, PartialEq)]
    enum Then {
        Answers,
        /// The connection is gone before the answer.
        IsLost,
        Refuses,
    }

    struct Host {
        /// What answers now, and after a restart.
        now: Value,
        next: Value,
        then: Then,
        /// The answer to an update, without the ID.
        updated: Value,
        /// Looks that still find the old process after the restart.
        lingers: usize,
        /// Whether it tells nothing about itself, now and after the restart.
        hides: [bool; 2],
        has_restarted: bool,
        /// The requests to restart or update.
        asked: Vec<Value>,
    }

    fn status(pid: u32, version: &str) -> Value {
        json!({
            "serverId": "daemon", "version": version, "pid": pid, "nodePath": "", "listen": null,
            "providers": [],
        })
    }

    impl Host {
        fn new(next: Value) -> Self {
            Self {
                now: status(10, "1.0.0"),
                next,
                then: Then::Answers,
                updated: json!({}),
                lingers: 0,
                hides: [false; 2],
                has_restarted: false,
                asked: Vec::new(),
            }
        }

        /// `None` if the connection is lost.
        fn answer(&mut self, asked: &Value) -> Option<Vec<Value>> {
            let id = &asked["requestId"];
            let with_id = |mut payload: Value| {
                payload["requestId"] = id.clone();
                payload
            };
            let kind = asked["type"].as_str().unwrap_or_default();
            let refusal = |why: &str| {
                let payload = json!({ "requestType": kind, "error": why, "code": "denied" });
                json!({ "type": "rpc_error", "payload": with_id(payload) })
            };
            let said = |kind: &str, payload| json!({ "type": kind, "payload": with_id(payload) });
            Some(match kind {
                "daemon.get_status.request" => {
                    if self.hides[usize::from(self.has_restarted)] {
                        return Some(vec![refusal("Connection policy denied by plugin")]);
                    }
                    let is_next = self.has_restarted && self.lingers == 0;
                    if self.has_restarted {
                        self.lingers = self.lingers.saturating_sub(1);
                    }
                    let now = if is_next { &self.next } else { &self.now };
                    vec![said("daemon.get_status.response", now.clone())]
                }
                "restart_server_request" | "daemon.update.request" => {
                    self.asked.push(asked.clone());
                    if self.then == Then::Refuses {
                        return Some(vec![refusal("Not now")]);
                    }
                    self.has_restarted = true;
                    if self.then == Then::IsLost {
                        return None;
                    }
                    if kind == "restart_server_request" {
                        vec![said("status", json!({ "status": "restart_requested" }))]
                    } else {
                        let phase = json!({ "phase": "downloading" });
                        vec![
                            said("daemon.update.progress", phase),
                            said("daemon.update.response", self.updated.clone()),
                        ]
                    }
                }
                _ => Vec::new(),
            })
        }
    }

    async fn serve(listener: TcpListener, host: Arc<Mutex<Host>>) {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            socket.next().await.unwrap().unwrap();
            let say = |message: Value| json!({ "type": "session", "message": message }).to_string();
            let info = json!({ "status": "server_info", "serverId": "daemon", "features": {} });
            let info = say(json!({ "type": "status", "payload": info }));
            socket.send(info.into()).await.unwrap();
            while let Some(Ok(said)) = socket.next().await {
                let said: Value = serde_json::from_slice(&said.into_data()).unwrap_or_default();
                let answers = host.lock().unwrap().answer(&said["message"]);
                let Some(answers) = answers else { break };
                for answer in answers {
                    socket.send(say(answer).into()).await.unwrap();
                }
            }
        }
    }

    /// What came of it, how much of the app's time that took, and what the daemon was asked.
    struct Outcome<T> {
        result: Result<T, String>,
        took: Duration,
        asked: Vec<Value>,
    }

    fn run<T: 'static>(
        host: Host,
        start: impl FnOnce(Client, &App) -> Task<Result<T, String>>,
    ) -> Outcome<T> {
        let network = Runtime::new().unwrap();
        let _guard = network.enter();
        let listener = network.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let host = Arc::new(Mutex::new(host));
        network.spawn(serve(listener, host.clone()));
        let introduction = Introduction::new(ClientId::new("test").unwrap(), WSClientType::Cli);
        let at = Connection::from_listen(&format!("127.0.0.1:{port}")).unwrap();
        let client = Client::start(crate::daemon::address(&at, None).unwrap(), introduction);
        network.block_on(client.connect()).unwrap();

        let app = TestAppContext::single();
        app.executor().allow_parking();
        let began = app.executor().now();
        let result = Rc::new(RefCell::new(None));
        let task = app.update(|cx| start(client, cx));
        let told = result.clone();
        let _task = app.spawn(async move |_| *told.borrow_mut() = Some(task.await));
        let real = Instant::now();
        loop {
            app.run_until_parked();
            if let Some(result) = result.take() {
                let took = app.executor().now() - began;
                let asked = std::mem::take(&mut host.lock().unwrap().asked);
                return Outcome {
                    result,
                    took,
                    asked,
                };
            }
            assert!(real.elapsed() < Duration::from_secs(50), "it never ends");
            // The answers come over a real connection. While one is awaited, the made-up time stands still, or else a
            // busy computer would make the app look slow.
            let is_waiting = app.dispatcher.advance_clock_to_next_timer();
            // A lost connection comes back in real time, so the app must not be through with its looks before.
            std::thread::sleep(if is_waiting {
                BETWEEN_LOOKS / 100
            } else {
                Duration::from_micros(500)
            });
        }
    }

    fn restarted(host: Host, closes_terminals: bool) -> Outcome<()> {
        run(host, |client, cx| restart(client, closes_terminals, cx))
    }

    fn updated(next: Value, updated: Value) -> (Result<String, String>, Vec<Phase>) {
        let host = Host {
            updated,
            ..Host::new(next)
        };
        let phases = Rc::new(RefCell::new(Vec::new()));
        let heard = phases.clone();
        let outcome = run(host, |client, cx| {
            let tell: Tell = Rc::new(move |phase, _| heard.borrow_mut().push(phase));
            update(client, tell, cx)
        });
        (outcome.result, phases.take())
    }

    #[test]
    fn a_restart_is_done_once_another_process_answers() {
        let host = Host {
            lingers: 3,
            ..Host::new(status(11, "1.0.0"))
        };
        let outcome = restarted(host, false);
        assert_eq!(outcome.result, Ok(()));
        assert_eq!(outcome.took, BETWEEN_LOOKS * 3);
        let [asked] = &outcome.asked[..] else {
            panic!("{:?}", outcome.asked)
        };
        assert_eq!(asked["reason"], "settings_daemon_restart_daemon");
        assert_eq!(asked.get("killTerminals"), None);
    }

    #[test]
    fn a_connection_that_is_lost_before_the_answer_does_not_matter() {
        let host = Host {
            then: Then::IsLost,
            ..Host::new(status(11, "1.0.0"))
        };
        assert_eq!(restarted(host, false).result, Ok(()));
    }

    #[test]
    fn terminals_that_may_still_run_matter_only_if_they_were_to_close() {
        let mut next = status(11, "1.0.0");
        next["terminalCleanupUnconfirmed"] = json!([]);
        let outcome = restarted(Host::new(next.clone()), true);
        assert_eq!(outcome.result, Ok(()));
        assert_eq!(outcome.asked[0]["killTerminals"], true);

        next["terminalCleanupUnconfirmed"] = json!([{
            "pid": 4242, "role": "terminal program", "reason": "still alive",
            "detail": "survived SIGKILL",
        }]);
        let why = restarted(Host::new(next.clone()), true).result.unwrap_err();
        let left = "\npid 4242 (terminal program): still alive (survived SIGKILL)\n";
        assert!(why.contains(left), "{why}");
        assert_eq!(restarted(Host::new(next), false).result, Ok(()));
    }

    #[test]
    fn another_daemon_that_answers_ends_it_at_once() {
        let mut other = status(10, "1.0.0");
        other["serverId"] = "other".into();
        let outcome = restarted(Host::new(other), false);
        let why = "Restart acknowledged: true. Error: Daemon identity changed";
        assert_eq!(outcome.result, Err(why.into()));
        assert!(outcome.took < PATIENCE / 10, "{:?}", outcome.took);
    }

    #[test]
    fn a_process_that_stays_is_given_up_after_ten_minutes() {
        let outcome = restarted(Host::new(status(10, "1.0.0")), false);
        let why = "Restart acknowledged: true. Error: Replacement worker could not be confirmed. \
            Check daemon status and logs.";
        assert_eq!(outcome.result, Err(why.into()));
        assert_eq!(outcome.took, PATIENCE);
    }

    #[test]
    fn who_may_not_see_the_status_restarts_nothing() {
        let host = Host {
            hides: [true, true],
            ..Host::new(status(11, "1.0.0"))
        };
        let outcome = restarted(host, false);
        let why = outcome.result.unwrap_err();
        assert!(why.contains("denied by plugin"), "{why}");
        assert_eq!(outcome.asked, [] as [Value; 0]);
    }

    #[test]
    fn a_refusal_is_told_and_nothing_is_waited_for() {
        let host = Host {
            then: Then::Refuses,
            ..Host::new(status(11, "1.0.0"))
        };
        let why = restarted(host, false).result.unwrap_err();
        assert!(
            why.contains("Not now") && !why.contains("acknowledged"),
            "{why}"
        );
        let host = Host {
            hides: [false, true],
            ..Host::new(status(11, "1.0.0"))
        };
        let why = restarted(host, false).result.unwrap_err();
        assert!(why.starts_with("Restart acknowledged: true."), "{why}");
        assert!(why.contains("denied by plugin"), "{why}");
    }

    #[test]
    fn an_update_is_done_once_the_new_version_answers() {
        let installed = json!({
            "success": true, "error": null, "previousVersion": "1.0.0", "newVersion": "2.0.0",
        });
        let (result, phases) = updated(status(11, "2.0.0"), installed.clone());
        assert_eq!(result.as_deref(), Ok("2.0.0"));
        assert_eq!(phases, [Phase::Downloading]);

        let (result, _) = updated(status(11, "1.0.0"), installed);
        let why = "Package installed; replacement worker version was not confirmed. Error: \
            Expected installed version 2.0.0; observed worker 1.0.0.";
        assert_eq!(result, Err(why.into()));

        let failed = json!({
            "success": false, "error": null, "previousVersion": "1.0.0", "newVersion": null,
        });
        let (result, _) = updated(status(11, "2.0.0"), failed);
        assert_eq!(result, Err("Package installation failed".into()));
    }
}
