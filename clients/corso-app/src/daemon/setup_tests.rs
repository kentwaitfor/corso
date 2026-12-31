//! The start of the app while the host that the setup is for tells nothing of its workspaces.

use std::thread;
use std::time::{Duration, Instant};

use corso_hosts::{Connection, Direct, Endpoint, Reached, ServerId};
use futures_util::{SinkExt, StreamExt};
use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::accept_async;

use super::SETUP_WAIT;
use crate::windows::tests::{open, start};

/// Lets the app in, and never answers what it wants to know. It says when somebody asks for the
/// workspaces, and is gone when it is told so.
async fn keep_quiet(
    listener: TcpListener,
    asked: mpsc::UnboundedSender<()>,
    mut leaves: watch::Receiver<bool>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    // Nobody gets in again.
    drop(listener);
    let mut socket = accept_async(stream).await.unwrap();
    socket.next().await.unwrap().unwrap();
    let info = json!({ "status": "server_info", "serverId": "one", "features": {} });
    let info = json!({ "type": "status", "payload": info });
    let info = json!({ "type": "session", "message": info });
    socket.send(info.to_string().into()).await.unwrap();
    loop {
        tokio::select! {
            said = socket.next() => {
                let Some(Ok(said)) = said else { return };
                let said: Value = serde_json::from_slice(&said.into_data()).unwrap_or_default();
                if said["message"]["type"] == "fetch_workspaces_request" {
                    let _ = asked.send(());
                }
            }
            _ = leaves.wait_for(|leaves| *leaves) => return,
        }
    }
}

struct Try {
    app: TestAppContext,
    window: AnyWindowHandle,
    leaves: watch::Sender<bool>,
    _network: Runtime,
}

impl Try {
    /// Until the daemon was asked for its workspaces.
    fn open() -> Self {
        let network = Runtime::new().unwrap();
        let _guard = network.enter();
        let listener = network.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (asked, mut was_asked) = mpsc::unbounded_channel();
        let (leaves, told) = watch::channel(false);
        network.spawn(keep_quiet(listener, asked, told));

        let mut app = TestAppContext::single();
        app.executor().allow_parking();
        let kept = start(&mut app);
        kept.hosts.update(&mut app, |hosts, cx| {
            let found = Reached {
                server_id: ServerId::new("one").unwrap(),
                label: None,
                connection: Connection::Tcp(Direct {
                    endpoint: Endpoint::read(&format!("127.0.0.1:{port}")).unwrap(),
                    use_tls: false,
                }),
                password: None,
            };
            hosts.change(|hosts, now| hosts.keep(found, now), cx);
        });
        let (window, _) = open(&kept, &mut app);
        drop(_guard);
        let mut own = Self {
            app,
            window,
            leaves,
            _network: network,
        };
        own.wait("a question for the workspaces", |_| {
            was_asked.try_recv().is_ok()
        });
        own
    }

    fn wait(&mut self, what: &str, mut is_so: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        loop {
            self.app.run_until_parked();
            if is_so(self) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn has(&mut self, name: &'static str) -> bool {
        let mut window = VisualTestContext::from_window(self.window, &self.app);
        window.run_until_parked();
        window.debug_bounds(name).is_some()
    }

    fn has_logo(&mut self) -> bool {
        self.has("startup-splash")
    }
}

#[test]
fn a_host_that_never_tells_its_workspaces_keeps_nobody_from_the_app() {
    let mut own = Try::open();
    assert!(own.has_logo());
    own.app.executor().advance_clock(SETUP_WAIT / 2);
    assert!(own.has_logo(), "it does not wait");
    own.app.executor().advance_clock(SETUP_WAIT);
    assert!(!own.has_logo(), "it waits for ever");
    assert!(!own.has("onboarding-modal"));
}

#[test]
fn a_host_that_drops_while_it_loads_keeps_nobody_from_the_app() {
    let mut own = Try::open();
    assert!(own.has_logo());
    own.leaves.send_replace(true);
    // Without the clock, so that it is not the end of the wait.
    own.wait("app", |own| !own.has_logo());
    assert!(!own.has("onboarding-modal"));
}
