//! Tells the person what the daemons report, and goes to it after a click.

use std::num::NonZeroUsize;

use corso_client::connection::State;
use corso_client::directory::Shown;
use corso_notifications::{Destination, Listed, PluginOpens, Sight, Teller, waiting};
use corso_protocol::SessionOutboundMessage as Message;
use corso_workspaces::{AgentId, AgentKey, ByHost, HostId, WorkspaceKey};
use gpui::{App, Context, Task, Window};

use super::{Daemons, LinkId};
use crate::say;

/// What the hosts told so far. It stays over new connections to them.
#[derive(Default)]
pub(super) struct Noticed {
    tellers: ByHost<Teller>,
    /// How many workspaces of each host wait for the person.
    waiting: ByHost<Waiting>,
}

struct Waiting {
    link: LinkId,
    number: usize,
    _follow: Task<()>,
}

pub(super) const fn may_tell(message: &Message) -> bool {
    matches!(
        message,
        Message::AgentAttentionRequired(_)
            | Message::TerminalAttentionRequired(_)
            | Message::PluginNotification(_)
    )
}

/// As the list of workspaces, which leaves out those in the background.
fn count(shown: &Shown) -> usize {
    let workspaces = shown.workspaces.iter().map(|workspace| Listed {
        what: workspace.status,
        is_in_background: workspace.background == Some(true),
    });
    waiting(workspaces, false).map_or(0, Into::into)
}

impl Daemons {
    /// Follows how many workspaces of each host wait, if there is an icon to show it on.
    pub(super) fn follow_waiting(&mut self, cx: &mut Context<Self>) {
        if self.notices.is_none() {
            return;
        }
        let shown = self.shown.iter().flat_map(|shown| shown.hosts.iter());
        let links: Vec<_> = shown.map(|(host, own)| (host.clone(), own.link)).collect();
        let is_gone = |host: &HostId| links.iter().all(|(own, _)| own != host);
        let gone = self.noticed.waiting.iter().map(|(host, _)| host.clone());
        for host in gone.filter(is_gone).collect::<Vec<_>>() {
            self.noticed.waiting.remove(&host);
            self.noticed.tellers.remove(&host);
        }
        for (host, id) in links {
            let before = self.noticed.waiting.at(&host);
            if before.is_some_and(|before| before.link == id) {
                continue;
            }
            let Some(link) = self.links.get(&id) else {
                continue;
            };
            let mut directory = link.client.directory();
            let number = count(&directory.shown());
            let of = host.clone();
            let follow = cx.spawn(async move |daemons, cx| {
                while let Some(shown) = directory.changed().await {
                    let told = daemons.update(cx, |daemons, cx| {
                        if let Some(waiting) = daemons.noticed.waiting.at_mut(&of) {
                            waiting.number = count(&shown);
                        }
                        daemons.show_waiting(cx);
                    });
                    if told.is_err() {
                        break;
                    }
                }
            });
            let waiting = Waiting {
                link: id,
                number,
                _follow: follow,
            };
            self.noticed.waiting.insert(host, waiting);
        }
        self.show_waiting(cx);
    }

    /// Puts the number of all hosts on the app's icon.
    fn show_waiting(&self, cx: &mut Context<Self>) {
        let all = self.noticed.waiting.iter().map(|(_, own)| own.number).sum();
        if let Some(notices) = &self.notices {
            notices.update(cx, |notices, _| {
                notices.count(NonZeroUsize::new(all));
            });
        }
    }

    fn host_of(&self, id: LinkId, cx: &App) -> Option<HostId> {
        let host = self.hosts.read(cx).at(&self.links.get(&id)?.connection)?;
        Some(HostId(host.server_id().as_str().into()))
    }

    /// Whether this window is connected to the host.
    fn hears(&self, host: &HostId, cx: &App) -> bool {
        self.links.iter().any(|(id, link)| {
            link.client.status().state == State::Connected
                && self.host_of(*id, cx).as_ref() == Some(host)
        })
    }

    /// The agent of this host that is in front in the window.
    fn seen_agent(&self, host: &HostId, cx: &App) -> Option<String> {
        let agent = self.shown.as_ref()?.screens.read(cx).agent_in_front()?;
        (agent.host() == host).then(|| agent.id().to_string())
    }

    /// Whether it is the way to the host that the window uses. There may be others for a moment.
    fn uses(&self, id: LinkId, host: &HostId) -> bool {
        let shown = self.shown.as_ref();
        shown.is_some_and(|shown| shown.hosts.at(host).is_some_and(|own| own.link == id))
    }

    pub(super) fn tell(
        &mut self,
        id: LinkId,
        message: &Message,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(notices), Some(host)) = (self.notices.clone(), self.host_of(id, cx)) else {
            return;
        };
        if !self.uses(id, &host) {
            return;
        }
        let own = cx.entity_id();
        let others = self.windows.all();
        // Every window hears it, and the oldest one tells it for all.
        let teller = others
            .iter()
            .find(|(_, one)| one.entity_id() == own || one.read(cx).hears(&host, cx));
        if teller.is_some_and(|(_, one)| one.entity_id() != own) {
            return;
        }
        let seen = if window.is_window_active() {
            Some(self.seen_agent(&host, cx))
        } else {
            let in_front = cx.active_window();
            let front = others
                .iter()
                .find(|(at, one)| Some(*at) == in_front && one.entity_id() != own);
            front.map(|(_, one)| one.read(cx).seen_agent(&host, cx))
        };
        let sight = seen
            .as_ref()
            .map_or(Sight::Elsewhere, |agent| Sight::App(agent.as_deref()));
        let wanted = &self.choices.read(cx).settings().notifications;
        let tellers = &mut self.noticed.tellers;
        if tellers.at(&host).is_none() {
            tellers.insert(host.clone(), Teller::new(host.0.clone()));
        }
        let Some(teller) = tellers.at_mut(&host) else {
            return;
        };
        let notice = match message {
            Message::AgentAttentionRequired(said) => teller.agent(&said.payload, sight, wanted),
            Message::TerminalAttentionRequired(said) => teller.terminal(&said.payload, wanted),
            Message::PluginNotification(said) => teller.plugin(&said.payload, wanted),
            _ => None,
        };
        if let Some(notice) = notice {
            // As in Paseo, nobody hears that there was no permission for it.
            let _ = notices.update(cx, |notices, _| notices.tell(notice));
        }
    }

    /// Opens what was clicked while the app was starting.
    pub(super) fn open_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(notices) = self.notices.clone() else {
            return;
        };
        for opens in notices.update(cx, |notices, _| notices.can_open()) {
            self.open_notified(opens, window, cx);
        }
    }

    /// Goes to what a notice is about.
    pub(crate) fn open_notified(
        &mut self,
        opens: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = &self.shown else {
            say("The host of a notice is not in the list any more.");
            return;
        };
        shown.screens.update(cx, |screens, cx| match opens {
            Destination::Agent { host, agent } => {
                let agent = AgentKey::new(HostId(host), AgentId::new(&*agent));
                screens.open_notified_agent(agent, window, cx);
            }
            Destination::Terminal {
                host,
                workspace: id,
                terminal,
            } => {
                let host = HostId(host);
                let workspace = WorkspaceKey { host, id };
                screens.open_notified_workspace(workspace, Some(&terminal), window, cx);
            }
            Destination::Host { host } => screens.open_notified_host(&HostId(host), window, cx),
            // The app does not run a plugin's own part yet, and without it this is what Paseo does.
            Destination::Plugin(plugin) => {
                let host = HostId(plugin.host);
                match plugin.opens {
                    Some(PluginOpens::Agent(agent)) => {
                        let agent = AgentKey::new(host, AgentId::new(&*agent));
                        screens.open_notified_agent(agent, window, cx);
                    }
                    Some(PluginOpens::Workspace(id)) => {
                        let workspace = WorkspaceKey { host, id };
                        screens.open_notified_workspace(workspace, None, window, cx);
                    }
                    Some(PluginOpens::Screen { .. }) | None => {
                        screens.open_notified_host(&host, window, cx);
                    }
                }
            }
        });
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests {
    use std::time::{Duration, Instant};

    use corso_hosts::{Connection, Direct, Endpoint, Reached, ServerId};
    use corso_system_notifications::Event;
    use futures_util::{SinkExt, StreamExt};
    use gpui::{AppContext as _, TestAppContext};
    use serde_json::{Value, from_value, json};
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    use super::*;
    use crate::notices::tests::desk;
    use crate::windows::tests::{open, start};

    fn found(id: &str, port: u16) -> Reached {
        Reached {
            server_id: ServerId::new(id).unwrap(),
            label: None,
            connection: Connection::Tcp(Direct {
                endpoint: Endpoint::read(&format!("127.0.0.1:{port}")).unwrap(),
                use_tls: false,
            }),
            password: None,
        }
    }

    fn failed(second: u32) -> Message {
        let payload = json!({
            "agentId": "a", "reason": "error", "shouldNotify": true,
            "timestamp": format!("2026-01-01T00:00:0{second}.000Z"),
            "notification": {
                "title": "Agent failed", "body": "No answer.",
                "data": {
                    "serverId": "one", "workspaceId": "w", "agentId": "a", "reason": "error",
                },
            },
        });
        message("agent_attention_required", payload)
    }

    fn message(kind: &str, payload: Value) -> Message {
        from_value(json!({ "type": kind, "payload": payload })).expect("a message")
    }

    #[test]
    fn what_the_daemons_tell_becomes_notices_and_one_number() {
        // The connections run on it. Nobody listens at these ports.
        let network = tokio::runtime::Runtime::new().unwrap();
        let _guard = network.enter();
        let mut app = TestAppContext::single();
        let mut kept = start(&mut app);
        let (_, tell, seen) = desk(&mut kept, &mut app);
        seen.borrow_mut().is_granted = true;
        let (window, daemons) = open(&kept, &mut app);
        kept.hosts.update(&mut app, |hosts, cx| {
            hosts.change(
                |hosts, now| {
                    hosts.keep(found("one", 1), now);
                    hosts.keep(found("two", 2), now);
                },
                cx,
            );
        });
        app.run_until_parked();
        let mut with = |act: &dyn Fn(&mut Daemons, &mut Window, &mut Context<Daemons>)| {
            app.update_window(window, |_, window, cx| {
                daemons
                    .update(cx, |daemons, cx| act(daemons, window, cx))
                    .unwrap();
            })
            .unwrap();
            app.run_until_parked();
        };

        with(&|daemons, window, cx| {
            let one = *daemons.links.keys().next().unwrap();
            for second in [1, 1, 2] {
                daemons.tell(one, &failed(second), window, cx);
            }
        });
        let shown = seen.borrow().shown.clone();
        let titles = shown.iter().map(|(_, notice)| &*notice.title);
        assert_eq!(titles.collect::<Vec<_>>(), ["Agent failed"; 2]);

        with(&|daemons, _, cx| {
            for (_, waiting) in daemons.noticed.waiting.iter_mut() {
                waiting.number = 2;
            }
            daemons.show_waiting(cx);
            daemons.choices.update(cx, |choices, cx| {
                choices.change(|settings| settings.notifications.are_on = false, cx);
            });
        });
        assert_eq!(seen.borrow().numbers.last(), Some(&NonZeroUsize::new(4)));
        with(&|daemons, window, cx| {
            let one = *daemons.links.keys().next().unwrap();
            daemons.tell(one, &failed(3), window, cx);
        });
        assert_eq!(seen.borrow().shown.len(), 2, "they are off");

        // The host that goes takes its part of the number with it.
        let gone = ServerId::new("two").unwrap();
        with(&|daemons, window, cx| {
            let gone = corso_settings_view::HostChange::Remove(gone.clone());
            daemons.change(gone, window, cx);
        });
        assert_eq!(seen.borrow().numbers.last(), Some(&NonZeroUsize::new(2)));

        // A daemon that was never there can't say where the agent works. The workspace of a terminal
        // is known.
        let front = |app: &mut TestAppContext| {
            let screens = daemons.read_with(app, |daemons, _| {
                daemons.shown.as_ref().map(|shown| shown.screens.clone())
            });
            let screens = screens.unwrap().expect("there is a host");
            screens.read_with(app, |screens, _| screens.host_to_see().cloned())
        };
        let window_of =
            |app: &mut TestAppContext,
             act: &dyn Fn(&mut Daemons, &mut Window, &mut Context<Daemons>)| {
                app.update_window(window, |_, window, cx| {
                    daemons
                        .update(cx, |daemons, cx| act(daemons, window, cx))
                        .unwrap();
                })
                .unwrap();
                app.run_until_parked();
            };
        tell.send(Event::Clicked(shown[0].0)).unwrap();
        app.run_until_parked();
        assert_eq!(front(&mut app), None);
        window_of(&mut app, &|daemons, window, cx| {
            let terminal = Destination::Terminal {
                host: "one".into(),
                workspace: "w".into(),
                terminal: "t".into(),
            };
            daemons.open_notified(terminal, window, cx);
        });
        assert_eq!(front(&mut app), Some(HostId("one".into())));
    }

    #[test]
    fn a_plugins_notice_opens_what_it_names() {
        let network = tokio::runtime::Runtime::new().unwrap();
        let _guard = network.enter();
        let mut app = TestAppContext::single();
        let kept = start(&mut app);
        let (window, daemons) = open(&kept, &mut app);
        kept.hosts.update(&mut app, |hosts, cx| {
            let both = |hosts: &mut corso_hosts::Registry, now: &str| {
                hosts.keep(found("one", 1), now);
                hosts.keep(found("two", 2), now);
            };
            hosts.change(both, cx);
        });
        app.run_until_parked();
        let mut opens = |host: &str, opens: Value| {
            let carried = json!({
                "kind": "plugin", "serverId": host, "pluginId": "p", "notificationId": "n",
                "open": opens,
            });
            let to = Destination::read(&carried).expect("a plugin's notice");
            assert!(matches!(to, Destination::Plugin(_)), "{to:?}");
            app.update_window(window, |_, window, cx| {
                let opened = daemons.update(cx, |daemons, cx| {
                    daemons.open_notified(to, window, cx);
                    daemons.shown.as_ref().map(|shown| shown.screens.clone())
                });
                let screens = opened.unwrap().expect("there is a host").read(cx);
                screens.host_to_see().map(|host| host.0.clone())
            })
            .unwrap()
        };
        let workspace = json!({ "type": "workspace", "workspaceId": "w" });
        assert_eq!(opens("two", workspace.clone()).as_deref(), Some("two"));
        assert_eq!(opens("one", workspace).as_deref(), Some("one"));
        // Nothing is known of its workspaces, so this is a page of the host.
        assert_eq!(opens("two", Value::Null), None);
    }

    #[test]
    fn a_click_before_there_is_a_host_opens_later() {
        let network = tokio::runtime::Runtime::new().unwrap();
        let _guard = network.enter();
        let mut app = TestAppContext::single();
        let mut kept = start(&mut app);
        let (notices, tell, seen) = desk(&mut kept, &mut app);
        seen.borrow_mut().is_granted = true;
        let (_, daemons) = open(&kept, &mut app);
        let notice =
            Teller::new("one").terminal(&from_value(terminal()).unwrap(), &Default::default());
        let _ = notices.update(&mut app, |all, _| all.tell(notice.expect("a notice")));
        let id = seen.borrow().shown[0].0;
        tell.send(Event::Clicked(id)).unwrap();
        app.run_until_parked();
        let is_shown = |daemons: &Daemons, _: &App| daemons.shown.is_some();
        assert!(!daemons.read_with(&app, is_shown).unwrap());
        kept.hosts.update(&mut app, |hosts, cx| {
            hosts.change(|hosts, now| hosts.keep(found("one", 1), now), cx);
        });
        app.run_until_parked();
        let host = daemons.read_with(&app, |daemons, cx| {
            let shown = daemons.shown.as_ref().expect("there is a host");
            shown.screens.read(cx).host_to_see().cloned()
        });
        assert_eq!(host.unwrap(), Some(HostId("one".into())));
    }

    fn terminal() -> Value {
        json!({
            "terminalId": "t", "workspaceId": "w", "cwd": "/w", "reason": "needs_input",
            "shouldNotify": true, "title": "Terminal needs input", "body": "Go on?",
        })
    }

    /// A made-up daemon that says the same to each of two clients, after both are there.
    async fn talk(listener: TcpListener) {
        let mut sockets = Vec::new();
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            socket.next().await.unwrap().unwrap();
            let info = json!({ "status": "server_info", "serverId": "one", "features": {} });
            sockets.push((socket, info));
        }
        for (kind, own) in [
            ("status", None),
            ("terminal_attention_required", Some(terminal())),
        ] {
            for (socket, info) in &mut sockets {
                let payload = own.as_ref().unwrap_or(info);
                let message = json!({ "type": kind, "payload": payload });
                let sent = json!({ "type": "session", "message": message }).to_string();
                socket.send(sent.into()).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        // Keeps the connections.
        std::future::pending().await
    }

    #[test]
    fn two_windows_tell_it_once() {
        let network = tokio::runtime::Runtime::new().unwrap();
        let _guard = network.enter();
        let listener = network.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        network.spawn(talk(listener));

        let mut app = TestAppContext::single();
        app.executor().allow_parking();
        let mut kept = start(&mut app);
        let (_, _tell, seen) = desk(&mut kept, &mut app);
        seen.borrow_mut().is_granted = true;
        let windows = [(); 2].map(|()| open(&kept, &mut app));
        kept.hosts.update(&mut app, |hosts, cx| {
            hosts.change(|hosts, now| hosts.keep(found("one", port), now), cx);
        });
        let start = Instant::now();
        while seen.borrow().shown.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(20), "nothing came");
            app.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        // The second one had as much time as the first.
        std::thread::sleep(Duration::from_millis(300));
        app.run_until_parked();
        assert_eq!(seen.borrow().shown.len(), 1);
        for (_, daemons) in windows {
            let hears = daemons.read_with(&app, |one, cx| one.hears(&HostId("one".into()), cx));
            assert!(hears.unwrap(), "both windows are connected");
        }
    }
}
