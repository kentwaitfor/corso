//! WebSocket connections: the first message, then requests and their answers.

pub mod agent_commands;
pub mod agent_door;
pub mod agent_hooks;
mod agent_making;
mod agent_requests;
mod archives;
mod browsers;
mod change_requests;
mod clearing;
mod config_requests;
mod creations;
mod describe;
mod describe_agent;
mod describe_client;
mod diagnostics;
mod downloads;
mod far;
mod far_tools;
pub mod far_watch;
mod file_requests;
mod frames;
mod given_tools;
mod guard;
mod handshake;
pub mod host_lines;
pub mod host_looks;
mod host_requests;
mod hosts;
mod import_requests;
pub mod journal;
mod keeping_requests;
mod label_requests;
mod lanes;
pub mod lifecycle;
mod lists;
pub mod load;
pub mod machine_door;
pub mod machines;
mod marks;
pub mod merge_archives;
mod more_addresses;
mod naming;
mod network_tunnels;
mod new_worktrees;
mod order;
mod outbox;
mod pairing;
mod parcels;
mod password_requests;
pub mod phones;
mod pieces;
mod plugin_calls;
pub mod plugin_changes;
mod plugin_door;
mod plugin_frames;
pub mod plugin_hooks;
mod program_requests;
mod project_requests;
mod projectless;
mod provider_requests;
mod provider_tools;
pub mod pushes;
pub mod pushing;
mod queue_requests;
mod receiving;
mod recoveries;
mod relay;
pub mod relay_socket;
mod requests;
mod retiring;
mod rights;
mod rows;
pub mod schedule_runs;
mod schedule_tools;
mod screens;
pub mod script_requests;
mod server_info;
mod sessions;
pub mod settings;
mod setup_requests;
pub mod skill_folders;
mod skill_requests;
pub mod skills;
mod subagent_requests;
mod subscription_id;
pub mod terminal_reports;
mod terminal_streams;
mod terminal_tools;
mod timeline_requests;
mod tool_requests;
mod voice;
pub mod watching;
pub mod web_app;
mod wire;
mod wording;
mod workspace_requests;
mod workspace_tools;
mod worktree_archives;
mod written;

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Extension, Router};
use corso_core::access::Refusal;
use corso_core::hosts::source_through;
use corso_protocol::{
    ClientFrame, DaemonFrame, DaemonPermission as Permission, DecodeError, SessionInboundMessage,
    WSHelloMessage, WSHelloMessageCapabilities, WSPongMessage, WSTunnelHelloMessage, decode,
    encode,
};
use futures_util::future::BoxFuture;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::{mpsc, watch};

use self::outbox::{Outbox, Outgoing};
use self::parcels::Parcels;
use self::plugin_changes::Changes;
use self::provider_requests::{Form, Old, Rows, SubagentForm};
use self::receiving::Receiving;
use self::rights::Rights;
use self::wire::{Incoming, Malformed, Wire};
use crate::agent_hooks::AgentHooks;
use crate::lifecycle::{Stopping, TerminalFate, begun};
use crate::machines::{KnownMachines, Stay};
use crate::pushes::Pushes;
use crate::skills::Skills;
pub use config_requests::follow_projects;
pub use creations::Creations;
use creations::Makers;
pub use downloads::Downloads;

/// The turns of workspaces that are put away or brought back.
pub type Lanes = lanes::Lanes<workspace_requests::Put>;

use corso_agents::Agents;
use corso_agents::catalogs::Known;
use corso_agents::followers::Followers;
use corso_agents::installations::Installations;
use corso_agents::schedules::Schedules;
use corso_browser_tools::Broker;
use corso_code_hosts::CodeHosts;
use corso_code_hosts::watches::Watches;
use corso_config::Settings;
use corso_config::passwords::{Cut, Passwords};
use corso_events::EventBus;
use corso_git::live_diffs::LiveDiffs;
use corso_plugins::service::Plugins;
use corso_plugins::sessions::{PluginId, is_plugins};
use corso_providers::agent_keys::AgentKeys;
use corso_system::log_values::Shared;
use corso_terminal_host::terminals::Terminals;
use corso_tunnels::Tunnels;
use corso_workspaces::Directory;
use corso_workspaces::icons::Icons;
use corso_workspaces::scripts::Scripts;
pub use guard::Peer;
use host_requests::Ways;
pub use hosts::ConnectedHosts;
pub use lists::Lists;
use more_addresses::Ended;
pub use more_addresses::MoreAddresses;
use network_tunnels::TunnelTickets;
pub use pairing::Pairing;
pub use plugin_door::PluginDoor;
pub use relay::Relay;
pub use screens::Screens;
use serde::Serialize;
pub use server_info::PASEO_VERSION;
pub use server_info::ServerIdentity;
pub use sessions::Sessions;
use sessions::{Farewell, Pending, Proof, SERVER, Visit};
pub use web_app::WebApp;

const HELLO_LIMIT: Duration = Duration::from_secs(15);
/// How long the daemon's stop waits for the answers to requests that it already works on.
const LAST_ANSWERS: Duration = Duration::from_secs(3);

/// Clients send something every 10 seconds. One that is silent for this long is gone, even if the
/// network has not noticed.
const SILENCE_LIMIT: Duration = Duration::from_secs(45);
/// How long a silent client gets on top. Its messages can wait while a large answer goes out.
const LAST_CHANCE: Duration = Duration::from_secs(5);

/// Everything a connection can reach.
type MakeProviders = Box<dyn Fn(&Settings) -> anyhow::Result<Known> + Send + Sync>;

pub struct Daemon {
    /// The folder with everything that the daemon keeps.
    pub home: PathBuf,
    pub identity: ServerIdentity,
    pub passwords: Passwords,
    /// The secrets of the agents that have an open conversation.
    pub agent_keys: Arc<AgentKeys>,
    /// What clients can see and change.
    pub settings: Arc<Settings>,
    /// Makes the providers that the settings ask for.
    pub providers: MakeProviders,
    pub workspaces: Directory,
    pub agents: Arc<Agents>,
    pub followers: Followers,
    pub icons: Icons,
    pub installations: Arc<Installations>,
    pub code_hosts: Arc<CodeHosts>,
    pub watches: Arc<Watches>,
    pub schedules: Arc<Schedules>,
    pub creations: Creations,
    pub diffs: Arc<LiveDiffs>,
    pub lists: Lists,
    pub terminals: Terminals,
    pub agent_hooks: AgentHooks,
    pub skills: Skills,
    pub scripts: Scripts,
    pub tunnels: Arc<Tunnels>,
    pub plugins: Arc<Plugins>,
    /// Lets the plugins change what is about to be made.
    pub changes: Arc<Changes>,
    pub tunnel_tickets: TunnelTickets,
    /// The apps that let agents use web pages.
    pub browsers: Arc<Broker>,
    pub updates: Arc<EventBus>,
    pub screens: Screens,
    pub pushes: Pushes,
    pub downloads: Downloads,
    pub lanes: Lanes,
    pub sessions: Sessions,
    /// Daemons on other machines that this one uses.
    pub hosts: Arc<ConnectedHosts>,
    /// Those that use this one.
    pub machines: Arc<KnownMachines>,
    /// The address that clients reach.
    pub listen: String,
    pub more_addresses: MoreAddresses,
    /// Whether clients are let in. They are not while the plugins start.
    pub is_open: AtomicBool,
    pub stopping: Stopping,
    pub pairing: Pairing,
    pub relay: Relay,
    pub web_app: WebApp,
}

impl Daemon {
    fn makers(&self) -> Makers<'_> {
        Makers {
            agents: &self.agents,
            workspaces: &self.workspaces,
            scripts: &self.scripts,
            tunnels: &self.tunnels,
            hosts: &self.code_hosts,
        }
    }
}

pub fn routes(daemon: Arc<Daemon>) -> Router {
    Router::new()
        .route("/ws", any(open))
        .route("/api/health", get(server_info::health))
        .route("/api/status", get(server_info::http_status))
        .route("/api/files/download", get(downloads::download))
        .route(agent_door::PATH, agent_door::route())
        .route(machine_door::PATH, any(machine_door::open))
        .route(
            terminal_reports::PATH,
            terminal_reports::route().fallback(web_app::serve),
        )
        .fallback(web_app::serve)
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&daemon),
            guard::check,
        ))
        .with_state(daemon)
}

async fn open(
    State(daemon): State<Arc<Daemon>>,
    Extension(peer): Extension<Peer>,
    address: Option<Extension<ConnectInfo<SocketAddr>>>,
    ended: Option<Extension<Ended>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let stopping = daemon.stopping.follow();
    if stopping.borrow().is_some() || !daemon.is_open.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    // The password can change from here on.
    let cut = CutOff::new(&daemon, peer);
    let protocol = guard::bearer_protocol(&headers).map(str::to_owned);
    let password = guard::bearer(&headers).or_else(|| {
        let protocol = protocol.as_ref()?.strip_prefix(guard::BEARER_PROTOCOL)?;
        Some(protocol.to_owned())
    });
    let agent = headers.get(header::USER_AGENT);
    let address = address.map(|address| address.0.0.ip());
    let origin = Origin {
        peer,
        plugin: None,
        address,
        mark: marks::direct(address, &headers),
        over_relay: false,
        via: None,
        user_agent: agent.and_then(|agent| Some(agent.to_str().ok()?.to_owned())),
    };
    let has_keys = host_lines::has_keys(&headers);
    let mut response = upgrade
        .protocols(protocol)
        .max_message_size(wire::LARGEST)
        .max_frame_size(wire::LARGEST)
        .on_upgrade(move |socket| async move {
            let serve = async {
                match has_keys {
                    true => welcome_daemon(&daemon, socket, origin, cut, stopping).await,
                    false => welcome(&daemon, socket, origin, password, cut, stopping).await,
                }
            };
            let over = async {
                match ended {
                    Some(Extension(ended)) => ended.over().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                // An error here means the client is gone, which is an ordinary end.
                served = serve => if let Err(error) = served {
                    tracing::debug!(%error, "connection lost");
                },
                () = over => {}
            }
        });
    if has_keys {
        let (name, value) = host_lines::KEYS;
        let headers = response.headers_mut();
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// Where a connection comes from.
struct Origin {
    peer: Peer,
    plugin: Option<PluginId>,
    /// `None` if it did not come over a network, or over a relay that does not tell.
    address: Option<IpAddr>,
    over_relay: bool,
    user_agent: Option<String>,
    via: Option<Via>,
    /// What the log says in each line about the connection.
    mark: Shared,
}

/// The connection of another daemon that brings a client.
struct Via {
    session: String,
    /// The client has no other rights than these.
    most: Rights,
    /// Tells when that connection has to end.
    cut: CutOff,
    end: hosts::End,
}

/// Takes another daemon, which shows its key before anything else.
async fn welcome_daemon(
    daemon: &Arc<Daemon>,
    mut socket: WebSocket,
    origin: Origin,
    mut cut: CutOff,
    stopping: watch::Receiver<Option<TerminalFate>>,
) -> Result<(), axum::Error> {
    let greeting = async {
        let answered = hosts::keyed::answer(&mut socket, &daemon.machines.keys).await?;
        let Some((shown, channel)) = answered else {
            return Ok(None);
        };
        let is_owner = origin.peer == Peer::Owner;
        let admitted = daemon.machines.admit(shown, &daemon.passwords, is_owner);
        Ok::<_, axum::Error>(Some((admitted.await, channel)))
    };
    let greeted = tokio::select! {
        goodbye = cut.comes(None) => Err(goodbye),
        greeted = tokio::time::timeout(HELLO_LIMIT, greeting) => {
            greeted.map_err(|_| Goodbye::HELLO_TIMEOUT)
        }
    };
    let (admitted, channel) = match greeted {
        Err(goodbye) => return close(socket, goodbye).await,
        Ok(greeted) => match greeted? {
            None => return close(socket, Goodbye::INVALID_HELLO).await,
            Some(greeted) => greeted,
        },
    };
    let socket = hosts::keyed::decide(socket, channel, admitted.as_ref().map(drop)).await?;
    match admitted {
        Ok(stay) => {
            cut.machine = Some(stay);
            serve(daemon, socket, origin, Some(Proof::Key), cut, stopping).await
        }
        Err(refused) => {
            let address = origin.address.map(tracing::field::display);
            tracing::warn!(address, "Rejected another daemon: {refused}");
            end(socket, None).await
        }
    }
}

/// Checks a password that came before the first message.
async fn welcome(
    daemon: &Arc<Daemon>,
    socket: WebSocket,
    origin: Origin,
    password: Option<String>,
    cut: CutOff,
    stopping: watch::Receiver<Option<TerminalFate>>,
) -> Result<(), axum::Error> {
    let mut proof = (origin.peer == Peer::Owner).then_some(Proof::OwnerSocket);
    if let Some(password) = password.filter(|_| proof.is_none() && daemon.passwords.is_set()) {
        if let Err(refusal) = daemon.passwords.check(password).await {
            let address = origin.address.map(tracing::field::display);
            match refusal {
                Refusal::Throttled => tracing::warn!(
                    address,
                    "Throttled WebSocket connection due to password verification load"
                ),
                _ => tracing::warn!(
                    address,
                    "Rejected WebSocket connection with invalid daemon password"
                ),
            }
            return close(socket, handshake::goodbye(refusal)).await;
        }
        proof = Some(Proof::Header);
    }
    serve(daemon, socket, origin, proof, cut, stopping).await
}

/// Ends a connection that came in without the password that counts now.
#[derive(Debug, Clone)]
struct CutOff {
    passwords: Option<watch::Receiver<Option<Cut>>>,
    /// For a daemon on another machine, which can be taken away.
    machine: Option<Stay>,
}

impl CutOff {
    /// Nobody has to know the password on the user's own socket.
    fn new(daemon: &Daemon, peer: Peer) -> Self {
        Self {
            passwords: (peer != Peer::Owner).then(|| daemon.passwords.cuts()),
            machine: None,
        }
    }

    /// For a client whose connection depends on another one.
    fn never() -> Self {
        Self {
            passwords: None,
            machine: None,
        }
    }

    /// Returns when the connection has to end. `session` is `None` before the client is known.
    async fn comes(&mut self, session: Option<&str>) -> Goodbye {
        let Self { passwords, machine } = self;
        let removed = async {
            match machine {
                Some(machine) => machine.is_over().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            goodbye = Self::other_password(passwords, session) => goodbye,
            () = removed => Goodbye::REMOVED,
        }
    }

    async fn other_password(
        cuts: &mut Option<watch::Receiver<Option<Cut>>>,
        session: Option<&str>,
    ) -> Goodbye {
        while let Some(cuts) = cuts
            && cuts.changed().await.is_ok()
        {
            let cut = cuts.borrow_and_update().clone();
            if let Some(cut) =
                cut.filter(|cut| cut.except.is_none() || cut.except.as_deref() != session)
            {
                return handshake::goodbye(match cut.had_one {
                    true => Refusal::IncorrectPassword,
                    false => Refusal::PasswordRequired,
                });
            }
        }
        std::future::pending().await
    }
}

/// Why the daemon ends a connection.
#[derive(Debug, PartialEq, Eq)]
struct Goodbye {
    code: u16,
    reason: &'static str,
}

impl Goodbye {
    fn farewell(&self) -> Farewell {
        Farewell::new(self.code, self.reason)
    }

    const MALFORMED: Self = Self {
        code: 1002,
        reason: "Invalid frame transport",
    };
    const HELLO_TIMEOUT: Self = Self {
        code: 4001,
        reason: "Hello timeout",
    };
    const INVALID_HELLO: Self = Self {
        code: 4002,
        reason: "Invalid hello",
    };
    const WRONG_PLUGIN: Self = Self {
        code: 4002,
        reason: "Invalid plugin clientId",
    };
    const TOO_EARLY: Self = Self {
        code: 4002,
        reason: "Session message before hello",
    };
    const WRONG_ROUTE: Self = Self {
        code: 1008,
        reason: "Invalid host routing frame",
    };
    const REMOVED: Self = Self {
        code: 4401,
        reason: "Access removed",
    };
    const SECOND_HELLO: Self = Self {
        code: 4002,
        reason: "Unexpected hello",
    };
}

/// How long the daemon waits for the client's next message.
struct Silence {
    until: tokio::time::Instant,
    /// The time was up once already.
    noticed: bool,
}

impl Default for Silence {
    fn default() -> Self {
        Self {
            until: tokio::time::Instant::now() + SILENCE_LIMIT,
            noticed: false,
        }
    }
}

/// A connection to a client, however it came.
trait Socket: Stream<Item = Result<Message, axum::Error>> + SendTo + Send + 'static {}
impl<S: Stream<Item = Result<Message, axum::Error>> + SendTo + Send + 'static> Socket for S {}

trait SendTo: Sink<Message, Error = axum::Error> + Unpin {}
impl<S: Sink<Message, Error = axum::Error> + Unpin> SendTo for S {}

/// What a client wants with a connection.
enum Greeting {
    Hello(Box<WSHelloMessage>),
    /// To open connections from here, with a ticket that it got before.
    Tunnel(Box<WSTunnelHelloMessage>),
}

async fn serve(
    daemon: &Arc<Daemon>,
    mut socket: impl Socket,
    origin: Origin,
    proof: Option<Proof>,
    mut cut: CutOff,
    stopping: watch::Receiver<Option<TerminalFate>>,
) -> Result<(), axum::Error> {
    let mut pending = daemon.sessions.await_hello(&origin.mark);
    let welcome = tokio::select! {
        goodbye = cut.comes(None) => Ok(Err(goodbye)),
        welcome = tokio::time::timeout(
            HELLO_LIMIT,
            first_message(&mut socket, &mut pending)
        ) => welcome,
    };
    let refuse = async |socket, mut pending: Pending, goodbye: Goodbye| {
        pending.refuse(goodbye.farewell());
        close(socket, goodbye).await
    };
    let greeting = match welcome {
        Err(_) => {
            tracing::warn!(
                module = SERVER,
                shared = ?origin.mark,
                timeoutMs = HELLO_LIMIT.as_secs() * 1000,
                "Closing connection due to missing hello"
            );
            return refuse(socket, pending, Goodbye::HELLO_TIMEOUT).await;
        }
        Ok(Err(goodbye)) => return refuse(socket, pending, goodbye).await,
        Ok(Ok(None)) => return Ok(()),
        Ok(Ok(Some(greeting))) => greeting,
    };
    let hello = match greeting {
        Greeting::Hello(hello) => hello,
        Greeting::Tunnel(hello) => {
            let guest = network_tunnels::Guest {
                origin,
                pending,
                machine: cut.machine,
                stopping,
            };
            return network_tunnels::serve(daemon, socket, &hello.ticket, guest).await;
        }
    };
    if let Err(refusal) = handshake::check(&hello, &daemon.passwords, proof.is_some()).await {
        if refusal == Refusal::IncompatibleProtocol {
            let version = hello.protocol_version;
            tracing::warn!(version, "Rejected hello due to protocol version mismatch");
        }
        if let Some(notice) = handshake::notice(&hello, refusal) {
            send(&mut socket, &DaemonFrame::HelloRejected(Box::new(notice))).await?;
        }
        return refuse(socket, pending, handshake::goodbye(refusal)).await;
    }
    if hello.client_id.trim().is_empty() {
        tracing::warn!("Rejected hello with empty clientId");
        return refuse(socket, pending, Goodbye::INVALID_HELLO).await;
    }
    let client = hello.client_id.trim().to_owned();
    let may_have_it = match &origin.plugin {
        Some(plugin) => client == plugin.client(),
        None => !is_plugins(&client),
    };
    if !may_have_it {
        tracing::warn!(clientId = client, "Rejected reserved plugin clientId");
        return refuse(socket, pending, Goodbye::WRONG_PLUGIN).await;
    }
    let mut rights = Rights::owner();
    if let Some(asked) = &hello.session_permissions {
        rights = rights.limited_to(asked);
    }
    if let Some(via) = &origin.via {
        rights = rights.limited_to(via.most.list());
    }
    let routed = hello.routed == Some(true);
    let source = hello.producer.filter(|_| routed);
    let source = source.map(|by| source_through(&by.server_id, &by.source_id));
    let visit = Visit {
        source: match &origin.plugin {
            Some(plugin) => plugin.client(),
            None => source.unwrap_or_else(|| sessions::OWNER.into()),
        },
        routed,
        via: origin.via.as_ref().map(|via| via.session.clone()),
        host_link: hello.host_link == Some(true),
        rights,
        kind: hello.client_type,
        info: hello.client_info,
        app_version: hello.app_version,
        proof: proof.unwrap_or(match daemon.passwords.is_set() {
            true => Proof::Hello,
            false => Proof::None,
        }),
        user_agent: origin.user_agent,
        address: origin.address,
        over_relay: origin.over_relay,
        mark: origin.mark,
        cut: match &origin.via {
            Some(via) => via.cut.clone(),
            None => cut.clone(),
        },
    };
    pending.becomes_known();
    let session = daemon.sessions.join(client, origin.peer, visit);
    let mut arrivals = session.arrivals();
    // Everybody hears who the daemon is.
    send(&mut socket, &server_info::message(daemon, &session, None)).await?;

    let able = hello.capabilities.as_ref();
    let says =
        |known: fn(&WSHelloMessageCapabilities) -> Option<bool>| able.and_then(known) == Some(true);
    // What the protocol's own list does not name yet.
    let names_it = |name: &str| {
        let value = able.and_then(|able| able.extra.get(name));
        value == Some(&serde_json::Value::Bool(true))
    };
    let is_old = !names_it("owned_subscriptions");
    let old = is_old.then(|| Old {
        asks_for_events: says(|able| able.explicit_event_subscriptions),
        asks_for_conversations: says(|able| able.selective_agent_timeline),
        knows_projects: says(|able| able.project_updates),
        knows_subagents: says(|able| able.provider_subagents),
    });
    let form = Form {
        old,
        compact: says(|able| able.compact_provider_snapshots),
        references: says(|able| able.provider_snapshot_references),
        warnings: says(|able| able.workspace_archive_warnings),
        background: says(|able| able.background_agents),
        projectless: says(|able| able.projectless_workspaces),
        replays: names_it("terminal_chunked_replay"),
        setups: names_it("workspace_setup_observation"),
        blocked_setups: names_it("workspace_setup_blocked"),
        plugin_bytes: names_it("plugin_binary_payloads"),
        rewinds: says(|able| able.timeline_rewind_operations),
        replacements: says(|able| able.timeline_replacement_invalidation),
        steers: names_it("agent_active_turn_behaviors"),
        subagents: SubagentForm {
            conversations: names_it("projected_subagent_timeline"),
            archive: names_it("provider_subagent_archive"),
        },
        rows: Rows {
            notifications: says(|able| able.timeline_notifications),
            plugins: says(|able| able.plugin_timeline_items),
            provider_switches: says(|able| able.timeline_provider_switches),
        },
    };
    let (outbox, mut inbox) = Outbox::new(&daemon.updates, Arc::clone(&session), form);
    if let Some(browser) = able.and_then(|able| able.browser_host.as_ref())
        && outbox.form.old.is_some()
    {
        browsers::register_old(daemon, browser, &outbox);
    }
    let ways = Ways::new(&outbox);
    let _screen = daemon.screens.open(&outbox);
    let mut receiving = Receiving::default();
    // Has a receiver for each request that is being answered.
    let works = watch::Sender::new(());
    let mut wire = Wire::new(able);
    if origin.over_relay {
        wire = wire.over_relay();
    }
    let mut incoming = Incoming::new(wire);
    let (mut out, mut from) = socket.split();
    let goodbye = {
        // Reading goes on while a slow client takes a large message.
        let stops = stopping.clone();
        let stop = async {
            begun(stopping).await;
            // Clients still hear how their requests ended.
            let _ = tokio::time::timeout(LAST_ANSWERS, works.closed()).await;
        };
        let mut writing = pin!(write(
            daemon,
            &outbox,
            &mut inbox.queue,
            &mut out,
            wire,
            stop
        ));
        let mut can_write = true;
        let mut silence = Silence::default();
        loop {
            tokio::select! {
                message = from.next() => {
                    let Some(message) = message else { return Ok(()) };
                    let message = message?;
                    if let Message::Close(frame) = &message {
                        session.ends(Some(Farewell::of_client(frame.as_ref())));
                    }
                    silence = Silence::default();
                    if stops.borrow().is_some() {
                        continue;
                    }
                    let text = match incoming.take(message).await {
                        Err(Malformed) => break Some(Goodbye::MALFORMED),
                        // Only files and what the user types into terminals come this way.
                        Ok(Some(Message::Binary(bytes))) if bytes.first() == Some(&hosts::MARK) => {
                            match ways.take_bytes(&bytes).await {
                                Ok(()) => continue,
                                Err(goodbye) => break Some(goodbye),
                            }
                        }
                        Ok(Some(Message::Binary(bytes))) => {
                            if let Some(call) = plugin_frames::call(&bytes) {
                                plugin_calls::take(daemon, call, &outbox, &works);
                                continue;
                            }
                            if !outbox.session.rights().has(Permission::WorkspaceWrite) {
                                continue;
                            }
                            match terminal_streams::read(&bytes) {
                                Some((slot, typed)) => requests::typed(daemon, slot, typed, &outbox),
                                None => receiving.take(&bytes).await,
                            }
                            continue;
                        }
                        Ok(Some(Message::Text(text))) => text.as_str().to_owned(),
                        Ok(_) => continue,
                    };
                    if let Err(goodbye) = read(daemon, text, &outbox, &ways, &mut receiving, &works).await {
                        break Some(goodbye);
                    }
                }
                written = &mut writing, if can_write => match written {
                    Ok(()) => break None,
                    // The client is gone, but what it sent before still counts.
                    Err(error) => {
                        tracing::debug!(%error, "cannot write to a client");
                        can_write = false;
                    }
                },
                // The daemon sees for itself whether a plugin still runs.
                () = tokio::time::sleep_until(silence.until), if origin.plugin.is_none() => {
                    if silence.noticed {
                        tracing::warn!(client = &*outbox.session.client, "a silent client is cut off");
                        return Ok(());
                    }
                    silence = Silence { until: silence.until + LAST_CHANCE, noticed: true };
                }
                goodbye = cut.comes(Some(&outbox.session.id)) => break Some(goodbye),
                Ok(()) = arrivals.changed() => {
                    outbox.revoke_plugins();
                    ways.revoke().await;
                }
                // It would get a goodbye only after everything that it did not take.
                () = inbox.behind.notified() => {
                    tracing::warn!(client = &*outbox.session.client, "a slow client is cut off");
                    if let Some(via) = &origin.via {
                        via.end.is_full().await;
                    }
                    return Ok(());
                }
            }
        }
    };
    let socket = out.reunite(from).map_err(axum::Error::new)?;
    match goodbye {
        Some(goodbye) => {
            session.ends(Some(goodbye.farewell()));
            close(socket, goodbye).await
        }
        None => {
            session.ends(None);
            end(socket, None).await
        }
    }
}

/// Sends what waits for the client, until `stop`.
async fn write(
    daemon: &Daemon,
    outbox: &Outbox,
    queue: &mut mpsc::UnboundedReceiver<Outgoing>,
    out: &mut impl SendTo,
    wire: Wire,
    stop: impl Future<Output = ()>,
) -> Result<(), axum::Error> {
    let (parcels, departures) = outbox.parcels();
    // A client that takes nothing does not keep the daemon from getting its messages ready. So what
    // waits is counted in bytes.
    let ready = async {
        // Dropped at the end, so that nothing more can come.
        let parcels = parcels;
        let mut stop = pin!(stop);
        loop {
            tokio::select! {
                outgoing = queue.recv() => match outgoing {
                    Some(outgoing) => deliver(daemon, outbox, &parcels, wire, outgoing).await?,
                    // The connection holds a sender, so the queue stays open.
                    None => return Ok(()),
                },
                () = &mut stop => break,
            }
        }
        // The client may still wait for an answer, which can come after news.
        while let Ok(outgoing) = queue.try_recv() {
            deliver(daemon, outbox, &parcels, wire, outgoing).await?;
        }
        Ok(())
    };
    // In this order, so that a message goes out in the same turn in which it gets ready.
    let written = tokio::try_join!(biased; ready, departures.go(out));
    if written.is_err() {
        // Nobody takes what still comes.
        queue.close();
        while queue.try_recv().is_ok() {}
    }
    written.map(drop)
}

async fn deliver(
    daemon: &Daemon,
    outbox: &Outbox,
    out: &Parcels,
    wire: Wire,
    outgoing: Outgoing,
) -> Result<(), axum::Error> {
    match outgoing {
        Outgoing::Frame(mut frame) => {
            outbox.session.load.bytes_go(outbox.held());
            let frame = Message::Binary(frame.take().into());
            out.put(wire.pack(frame).await?, None);
        }
        Outgoing::Text(mut text) => {
            let text = Message::Text(text.take().into());
            out.put(wire.pack(text).await?, None);
        }
        Outgoing::Page(mut page) => out.put(wire.pack_page(page.take()).await?, None),
        // The request is done once this is gone.
        Outgoing::List(list, text, _working) => {
            if let Some(answer) = requests::list(daemon, *list, &text, outbox).await {
                tell(out, wire, outbox, answer).await?;
            }
        }
        Outgoing::Update(update) => {
            for frame in outbox.messages(&update, daemon).await {
                tell(out, wire, outbox, frame).await?;
            }
        }
        Outgoing::Passed(mut message, done) => {
            if let Some(message) = message.take() {
                out.put(wire.pack(message).await?, Some(done));
            }
        }
        Outgoing::Bytes(bytes, sent) => {
            let done = move || {
                let _ = sent.send(());
            };
            let bytes = Message::Binary(bytes.into());
            out.put(wire.pack(bytes).await?, Some(Box::new(done)));
        }
    }
    Ok(())
}

/// Takes one message from the client. Requests are answered at the same time as others, so a slow
/// one holds nothing up.
async fn read(
    daemon: &Arc<Daemon>,
    text: String,
    outbox: &Outbox,
    ways: &Ways,
    receiving: &mut Receiving,
    works: &watch::Sender<()>,
) -> Result<(), Goodbye> {
    let load = &outbox.session.load;
    let decoded = decode::<ClientFrame>(&text);
    if let Ok(decoded) = &decoded {
        load.came(decoded.message.tag());
    }
    let request = match decoded {
        Ok(decoded) => match decoded.message {
            ClientFrame::Ping(_) => {
                let pong = WSPongMessage {
                    r#type: Default::default(),
                };
                outbox.frame(DaemonFrame::Pong(Box::new(pong))).await;
                return Ok(());
            }
            ClientFrame::Hello(_) | ClientFrame::TunnelHello(_) => {
                load.count(|it| it.unexpected_hello_on_active_connection += 1);
                return Err(Goodbye::SECOND_HELLO);
            }
            ClientFrame::RecordingState(_) => return Ok(()),
            ClientFrame::Session(request) => request.message,
        },
        Err(error) => {
            load.count(|it| it.validation_failed += 1);
            outbox.frame(requests::refuse(&text, &error)).await;
            return Ok(());
        }
    };
    journal::came(&outbox.session, &request);
    if !outbox.session.rights().allow_request(&request) {
        if let Some(refusal) = requests::denied(&request) {
            outbox.frame(refusal).await;
        }
        return Ok(());
    }
    let Some(request) = ways.take(daemon, request, &text, outbox).await else {
        return Ok(());
    };
    journal::asked(&outbox.session, &request);
    if let SessionInboundMessage::FileUploadRequest(request) = request {
        receiving.begin(daemon.agents.uploads(), *request, outbox);
        return Ok(());
    }
    let working = load.begin(&outbox.session, &request);
    let stops_with_client = matches!(request, SessionInboundMessage::WaitForFinishRequest(_));
    if let Some((task, working)) =
        requests::subscribe(daemon, request, &text, outbox, working).await
    {
        let (daemon, outbox) = (Arc::clone(daemon), outbox.clone());
        // A client can wait for an agent for hours, so the daemon's stop does not wait for that.
        let counted = (!stops_with_client).then(|| works.subscribe());
        let mut work: BoxFuture<'static, ()> = Box::pin(async move {
            let answer = requests::answer(&daemon, task, &text, &outbox);
            if stops_with_client {
                tokio::select! { () = answer => {}, () = outbox.gone() => {} }
            } else {
                answer.await;
            }
            drop((counted, working));
        });
        // Requests begin in the order in which they came, up to the first point where they wait.
        // A client may answer an agent's question and wait for the agent, without a pause.
        //
        // The work goes on without the client, so that a lost connection leaves nothing half done.
        if futures_util::poll!(&mut work).is_pending() {
            tokio::spawn(work);
        }
    }
    Ok(())
}

/// Waits for the client's first message. `None` means it left without one.
async fn first_message(
    socket: &mut impl Socket,
    pending: &mut Pending,
) -> Result<Option<Greeting>, Goodbye> {
    while let Some(Ok(message)) = socket.next().await {
        if let Message::Close(frame) = &message {
            pending.ends(Farewell::of_client(frame.as_ref()));
        }
        let Ok(Some(message)) = Incoming::default().take(message).await else {
            return Err(Goodbye::MALFORMED);
        };
        if matches!(message, Message::Binary(_)) {
            pending.count(|it| it.binary_before_hello_rejected += 1);
            return Err(Goodbye::TOO_EARLY);
        }
        let Some(text) = text_of(message) else {
            continue;
        };
        return match decode::<ClientFrame>(&text) {
            Ok(decoded) => match decoded.message {
                ClientFrame::Hello(hello) => Ok(Some(Greeting::Hello(hello))),
                ClientFrame::TunnelHello(hello) => Ok(Some(Greeting::Tunnel(hello))),
                _ => {
                    pending.count(|it| it.pending_message_rejected_before_hello += 1);
                    Err(Goodbye::TOO_EARLY)
                }
            },
            Err(
                DecodeError::Syntax(_) | DecodeError::Invalid { .. } | DecodeError::Mismatch(_),
            ) => {
                pending.count(|it| it.validation_failed += 1);
                Err(Goodbye::INVALID_HELLO)
            }
        };
    }
    Ok(None)
}

fn text_of(message: Message) -> Option<String> {
    match message {
        Message::Text(text) => Some(text.as_str().to_owned()),
        _ => None,
    }
}

/// Sends a message, unless the client has no right to hear it.
async fn tell(
    out: &Parcels,
    wire: Wire,
    outbox: &Outbox,
    frame: DaemonFrame,
) -> Result<(), axum::Error> {
    let Some(frame) = outbox.fit(frame) else {
        return Ok(());
    };
    outbox.session.load.goes(&frame, outbox.held());
    let text = encode(&frame).map_err(axum::Error::new)?;
    out.put(wire.pack(Message::Text(text.into())).await?, None);
    Ok(())
}

async fn send(socket: &mut impl SendTo, message: &impl Serialize) -> Result<(), axum::Error> {
    let text = encode(message).map_err(axum::Error::new)?;
    socket.send(Message::Text(text.into())).await
}

async fn close(socket: impl Socket, goodbye: Goodbye) -> Result<(), axum::Error> {
    let Goodbye { code, reason } = goodbye;
    let reason = reason.into();
    end(socket, Some(CloseFrame { code, reason })).await
}

/// Ends the connection. An ordinary end has no frame.
async fn end(mut socket: impl Socket, frame: Option<CloseFrame>) -> Result<(), axum::Error> {
    // The client answers with a close of its own. Without this the last message can be cut off.
    // A client that does not read is not waited for.
    let farewell = tokio::time::timeout(Duration::from_secs(1), async {
        socket.send(Message::Close(frame)).await?;
        while let Some(Ok(_)) = socket.next().await {}
        Ok(())
    });
    farewell.await.unwrap_or(Ok(()))
}
