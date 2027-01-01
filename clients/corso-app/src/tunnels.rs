//! Web pages and the daemons: they come through the computers of others, and agents use them.

use corso_client::connection::State;
use corso_hosts::Connection;
use corso_network::Event;
use corso_protocol::{
    BrowserAutomationExecuteRequest, BrowserAutomationExecuteResponse,
    BrowserAutomationExecuteResponsePayload, BrowserAutomationExecuteResponseType,
    BrowserHostRegisterRequest, SessionInboundMessage, SessionOutboundMessage,
};
use corso_screens::{Hear, LeadsPages, LetsAgentsBrowse, PageLead};
use corso_settings_view::ink_of;
use gpui::{App, Task};

use crate::Kept;
use crate::daemon::Shared;

/// The feature of a daemon that lets pages through.
const TUNNEL: &str = "networkTunnel";

impl LeadsPages for Shared {
    fn page_lead(&self, cx: &App) -> PageLead {
        let kept = cx.try_global::<Kept>();
        let known = kept.and_then(|kept| kept.hosts.read(cx).find(&self.host.0));
        let status = self.client.status();
        // Before it is reached, only a way to this computer says that it is here.
        let is_near = match status.state {
            State::Connected => {
                let address = self.client.address();
                address.is_local() && address.relayed_to().is_none()
            }
            _ => known.is_some_and(|known| known.connections().iter().any(is_near)),
        };
        let ink = known.and_then(|known| ink_of(known.appearance().color()));
        PageLead {
            is_near,
            is_open: status.server.is_some_and(|server| server.can(TUNNEL)),
            ink,
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn offer_tunnels(&self, cx: &mut App) {
        gates::offer(self.host.clone(), self.client.network_tunnels(), cx);
    }

    /// Only the apps for desktops show web pages.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn offer_tunnels(&self, _: &mut App) {}
}

impl LetsAgentsBrowse for Shared {
    fn let_agents_browse(
        &self,
        lender: BrowserHostRegisterRequest,
        mut hear: Hear<BrowserAutomationExecuteRequest>,
        cx: &mut App,
    ) -> Task<()> {
        let mut asked = self.client.subscribe(lender);
        cx.spawn(async move |cx| {
            // A daemon that knows nothing of this refuses, and then nothing comes.
            while let Some(Ok(event)) = asked.next().await {
                if let Event::Update(message) = event
                    && let SessionOutboundMessage::BrowserAutomationExecuteRequest(asked) =
                        &*message
                {
                    let asked = (**asked).clone();
                    cx.update(|cx| hear(asked, cx));
                }
            }
        })
    }

    fn answer_agent(&self, payload: BrowserAutomationExecuteResponsePayload) {
        let answer = BrowserAutomationExecuteResponse {
            r#type: BrowserAutomationExecuteResponseType::default(),
            payload,
        };
        let answer = SessionInboundMessage::BrowserAutomationExecuteResponse(Box::new(answer));
        self.client.tell_now(answer);
    }
}

fn is_near(connection: &Connection) -> bool {
    match connection {
        Connection::Tcp(direct) => direct.endpoint.is_loopback(),
        Connection::Socket(_) => true,
        Connection::Relay(_) | Connection::Ssh(_) => false,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod gates {
    //! The ports of this computer that lead to other ones. All windows use the same.

    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use corso_browser::{Gate, GateState, HostName};
    use corso_browser_proxy::owner::SameUser;
    use corso_browser_proxy::tunnel::{Limits, Way, Wire};
    use corso_browser_proxy::{Proxy, Status};
    use corso_browser_view::Gates;
    use corso_network::{NetworkTunnel, NetworkTunnels, Turn};
    use corso_screens::follow_gate;
    use corso_workspaces::HostId;
    use gpui::{App, Global, Task};

    /// The connections of all windows to one daemon, by their numbers. Any of them can open a tunnel.
    #[derive(Clone, Default)]
    struct Connections(Arc<Mutex<BTreeMap<usize, NetworkTunnels>>>);

    impl Connections {
        fn all(&self) -> MutexGuard<'_, BTreeMap<usize, NetworkTunnels>> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl Way for Connections {
        async fn open(&self) -> Result<Wire, String> {
            let own = {
                let all = self.all();
                let online = all.values().find(|own| own.is_online());
                online.cloned().ok_or("Host is not connected")?
            };
            let NetworkTunnel { ready, to, from } = own.open().await?;
            let limit = |bytes| u32::try_from(bytes).map_err(|_| "Invalid tunnel_ready message");
            let limits = Limits {
                largest_frame: limit(ready.max_frame_payload_bytes)?,
                window: limit(ready.initial_stream_window_bytes)?,
                whole_window: limit(ready.initial_connection_window_bytes)?,
            };
            Ok(Wire { limits, to, from })
        }
    }

    #[derive(Default)]
    struct Door {
        connections: Connections,
        /// It is there from the first page that needs it on.
        proxy: Option<Rc<Proxy>>,
        /// Starts it, and then tells how it goes with it.
        follow: Option<Task<()>>,
    }

    #[derive(Default)]
    struct Doors {
        all: BTreeMap<HostId, Door>,
        /// How many connections there were.
        count: usize,
    }

    impl Global for Doors {}

    /// What the tabs ask for a way to a daemon.
    pub(crate) struct Opener;

    fn id(host: &HostName) -> HostId {
        HostId(host.as_str().to_owned())
    }

    /// Lets pages use the connection of a window for as long as it lasts.
    pub(crate) fn offer(host: HostId, mut own: NetworkTunnels, cx: &mut App) {
        let doors = cx.default_global::<Doors>();
        doors.count += 1;
        let number = doors.count;
        let connections = doors.all.entry(host.clone()).or_default();
        let connections = connections.connections.clone();
        connections.all().insert(number, own.clone());
        cx.spawn(async move |cx| {
            while let Some(turn) = own.turn().await {
                cx.update(|cx| replace(&host, turn, cx));
            }
            connections.all().remove(&number);
        })
        .detach();
    }

    /// The tunnel leads nowhere any more, even if it does not know yet.
    fn replace(host: &HostId, turn: Turn, cx: &mut App) {
        let proxy = proxy(host, cx);
        let proxy = proxy.filter(|proxy| *proxy.status().borrow() != Status::Idle);
        let Some(proxy) = proxy else { return };
        proxy.reset();
        match turn {
            Turn::Back => connect(proxy, cx),
            // The next page that needs one opens it.
            Turn::Moved => {}
        }
    }

    fn proxy(host: &HostId, cx: &App) -> Option<Rc<Proxy>> {
        let doors = cx.try_global::<Doors>()?;
        doors.all.get(host)?.proxy.clone()
    }

    fn connect(proxy: Rc<Proxy>, cx: &App) {
        cx.spawn(async move |_| {
            // The status says it, too.
            let _ = proxy.connect().await;
        })
        .detach();
    }

    impl Gates for Opener {
        fn open(&self, host: &HostName, cx: &mut App) {
            let host = id(host);
            if let Some(proxy) = proxy(&host, cx) {
                return connect(proxy, cx);
            }
            let doors = &mut cx.default_global::<Doors>().all;
            let door = doors.entry(host.clone()).or_default();
            if door.follow.is_some() {
                return;
            }
            let (connections, own) = (door.connections.clone(), host.clone());
            let follow = cx.spawn(async move |cx| {
                let proxy = match Proxy::start(connections, SameUser).await {
                    Ok(proxy) => Rc::new(proxy),
                    Err(why) => {
                        let state = GateState::Failed(why.to_string());
                        return cx.update(|cx| {
                            let doors = &mut cx.default_global::<Doors>().all;
                            if let Some(door) = doors.get_mut(&own) {
                                door.follow = None;
                            }
                            follow_gate(&own, Gate { port: None, state }, cx);
                        });
                    }
                };
                let (port, mut status) = (Some(proxy.port()), proxy.status());
                cx.update(|cx| {
                    if let Some(door) = cx.default_global::<Doors>().all.get_mut(&own) {
                        door.proxy = Some(proxy.clone());
                        connect(proxy, cx);
                    }
                });
                loop {
                    let state = state(&status.borrow_and_update());
                    cx.update(|cx| follow_gate(&own, Gate { port, state }, cx));
                    if status.changed().await.is_err() {
                        break;
                    }
                }
            });
            if let Some(door) = cx.default_global::<Doors>().all.get_mut(&host) {
                door.follow = Some(follow);
            }
        }

        fn open_anew(&self, host: &HostName, cx: &mut App) {
            if let Some(proxy) = proxy(&id(host), cx) {
                proxy.reset();
            }
            self.open(host, cx);
        }

        fn close(&self, host: &HostName, cx: &mut App) {
            cx.default_global::<Doors>().all.remove(&id(host));
        }
    }

    fn state(status: &Status) -> GateState {
        match status {
            Status::Idle | Status::Connecting => GateState::Connecting,
            Status::Up => GateState::Up,
            Status::Lost => GateState::Lost,
            Status::Failed(why) => GateState::Failed(why.clone()),
        }
    }
}
