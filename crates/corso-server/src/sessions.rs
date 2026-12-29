//! The clients that are connected, and what several connections of one client share.

use std::net::IpAddr;
use std::ops::Deref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::ws::CloseFrame;
use corso_events::{Event, EventBus};
use corso_plugins::sessions::PluginId;
use corso_protocol::{HelloClientInfo, WSClientType};
use corso_system::log_values::{Json, Shared};
use tokio::sync::watch;
use uuid::Uuid;

use super::CutOff;
use super::describe::Standings;
use super::guard::Peer;
use super::load::{Counters, Load};
use super::rights::Rights;

/// A client that lost its connection stays in the list for this long. It often comes back.
const PATIENCE: Duration = Duration::from_secs(90);
/// Clients that come and go at the same time are one piece of news.
const TOGETHER: Duration = Duration::from_millis(100);

/// The source of everybody who comes to this daemon directly.
pub const OWNER: &str = "owner";

/// How a client showed that it may come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// It came through the socket that only the user can open.
    OwnerSocket,
    /// The password was in a header.
    Header,
    /// The password was in the first message.
    Hello,
    /// It is a daemon that showed its key.
    Key,
    /// It is a plugin that the daemon started.
    Plugin,
    /// The daemon has no password.
    None,
}

/// What a connection says and shows about its client.
#[derive(Debug, Clone)]
pub struct Visit {
    pub rights: Rights,
    pub kind: WSClientType,
    pub info: Option<HelloClientInfo>,
    pub app_version: Option<String>,
    pub proof: Proof,
    pub user_agent: Option<String>,
    /// `None` if it did not come over a network.
    pub address: Option<IpAddr>,
    pub over_relay: bool,
    /// Who the client acts for. It is `owner`, or somebody of another daemon.
    pub source: String,
    /// It comes through another daemon.
    pub routed: bool,
    /// The session of that daemon, if this one passes the messages on itself.
    pub via: Option<String>,
    /// The client is a daemon that brings others.
    pub host_link: bool,
    /// What the log says about the connection.
    pub mark: Shared,
    /// Tells when the client may not be here any more.
    pub(super) cut: CutOff,
}

/// A client, however many connections it has.
#[derive(Debug)]
pub struct Session {
    pub id: String,
    /// The name that the client gave itself.
    pub client: String,
    pub since: String,
    peer: Peer,
    /// What the log says in each line about the client. It is from its first connection.
    pub mark: Shared,
    /// Counts what goes to it, together with everybody else's.
    pub load: Load,
    /// What it saw of the workspaces.
    pub standings: Standings,
    state: Mutex<State>,
    /// Told each time the client comes, because its rights can be others from then on.
    arrivals: watch::Sender<()>,
}

#[derive(Debug)]
struct State {
    visit: Visit,
    connections: usize,
    /// How often the client came. This tells whether it came back while somebody waited for it.
    visits: u64,
}

impl Session {
    fn new(client: String, peer: Peer, visit: Visit, load: Load) -> Self {
        let id = Uuid::new_v4().to_string();
        let mark = marked(&visit, &client, &id);
        Self {
            id,
            mark,
            client,
            since: format!("{:.3}", jiff::Timestamp::now()),
            peer,
            load,
            standings: Standings::default(),
            state: Mutex::new(State {
                visit,
                connections: 0,
                visits: 0,
            }),
            arrivals: watch::Sender::default(),
        }
    }

    /// Of the user, for tests.
    #[cfg(test)]
    pub fn of(client: &str) -> Arc<Self> {
        Self::with(client, Visit::of_owner())
    }

    #[cfg(test)]
    pub fn with(client: &str, visit: Visit) -> Arc<Self> {
        Arc::new(Self::new(
            client.into(),
            Peer::Network,
            visit,
            Load::default(),
        ))
    }

    pub fn peer(&self) -> Peer {
        self.peer
    }

    /// Whether it came through the socket that only the user can open.
    pub fn is_local(&self) -> bool {
        self.peer == Peer::Owner
    }

    pub fn is_plugin(&self) -> bool {
        self.peer == Peer::Plugin
    }

    /// The plugin whose connection it is.
    pub fn plugin(&self) -> Option<PluginId> {
        let plugin = self.is_plugin().then(|| PluginId::of_client(&self.client));
        plugin.flatten()
    }

    pub fn rights(&self) -> Rights {
        lock(&self.state).visit.rights.clone()
    }

    pub fn source(&self) -> String {
        lock(&self.state).visit.source.clone()
    }

    pub fn is_routed(&self) -> bool {
        lock(&self.state).visit.routed
    }

    /// Tells when it may not be here any more, also if it is gone already.
    pub(super) fn cut(&self) -> CutOff {
        lock(&self.state).visit.cut.clone()
    }

    /// Changes when the client comes again.
    pub fn arrivals(&self) -> watch::Receiver<()> {
        self.arrivals.subscribe()
    }

    /// What is known of the client, and how many connections it has now.
    pub fn seen(&self) -> (Visit, usize) {
        let state = lock(&self.state);
        (state.visit.clone(), state.connections)
    }

    /// The newest connection counts for all of them. It may leave out what is known already.
    fn arrive(&self, mut visit: Visit) {
        let mut state = lock(&self.state);
        let known = &state.visit;
        visit.info = visit.info.or_else(|| known.info.clone());
        let version = visit.app_version.filter(|version| !version.is_empty());
        visit.app_version = version.or_else(|| known.app_version.clone());
        visit.host_link |= known.host_link;
        state.visit = visit;
        state.connections += 1;
        state.visits += 1;
        drop(state);
        self.arrivals.send_replace(());
    }
}

/// The clients in the order in which they came.
#[derive(Clone)]
pub struct Sessions(Arc<Known>);

struct Known {
    all: Mutex<Vec<Arc<Session>>>,
    /// How many connections have not said who they are.
    pending: AtomicUsize,
    load: Load,
    updates: Arc<EventBus>,
    /// Whether news is on its way already.
    telling: Mutex<bool>,
}

/// One connection of a client. It ends when this is dropped.
pub struct Connection {
    session: Arc<Session>,
    sessions: Sessions,
    mark: Shared,
    farewell: Mutex<Option<Farewell>>,
}

/// How a connection ended, for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Farewell {
    pub code: u16,
    /// `None` if nobody gave one.
    pub reason: Option<String>,
}

impl Farewell {
    /// The numbers that stand for a connection that broke off, and for an end without a number.
    const LOST: u16 = 1006;
    const NO_CODE: u16 = 1005;

    pub fn new(code: u16, reason: &str) -> Self {
        Self {
            code,
            reason: (!reason.is_empty()).then(|| reason.to_owned()),
        }
    }

    pub fn of_client(frame: Option<&CloseFrame>) -> Self {
        frame.map_or(Self::new(Self::NO_CODE, ""), |frame| {
            Self::new(frame.code, &frame.reason)
        })
    }

    fn lost() -> Self {
        Self::new(Self::LOST, "")
    }
}

impl Connection {
    /// Notes how the connection ends. `None` if the daemon itself does.
    pub fn ends(&self, farewell: Option<Farewell>) {
        *lock(&self.farewell) = farewell;
    }
}

/// A connection whose client has not said who it is.
pub struct Pending {
    sessions: Sessions,
    mark: Shared,
    state: Waiting,
}

enum Waiting {
    /// It leaves like this, if it does.
    Open(Farewell),
    /// The daemon did not take it.
    Refused(Farewell),
    /// It is a client now.
    Known,
}

impl Pending {
    /// Notes how the client leaves.
    pub fn ends(&mut self, farewell: Farewell) {
        self.state = Waiting::Open(farewell);
    }

    /// The daemon ends it.
    pub fn refuse(&mut self, farewell: Farewell) {
        self.state = Waiting::Refused(farewell);
    }

    pub fn count(&self, count: impl FnOnce(&mut Counters)) {
        self.sessions.load().count(count);
    }

    pub fn becomes_known(mut self) {
        self.state = Waiting::Known;
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.sessions.0.pending.fetch_sub(1, Ordering::Relaxed);
        let shared = &self.mark;
        if matches!(self.state, Waiting::Open(_)) {
            let load = self.sessions.load();
            load.count(|it| it.pending_disconnected += 1);
        }
        match &self.state {
            Waiting::Open(Farewell { code, reason }) => tracing::info!(
                module = SERVER,
                ?shared,
                code,
                reason = ?Json(reason),
                "Pending client disconnected"
            ),
            Waiting::Refused(Farewell { code, reason }) => tracing::info!(
                module = SERVER,
                ?shared,
                code,
                reason = ?Json(reason),
                "Client socket closed without active session"
            ),
            Waiting::Known => {}
        }
    }
}

/// What the log calls the part of the daemon that takes connections, and the one that answers
/// a client. Paseo has these names too.
pub const SERVER: &str = "websocket-server";
pub const SESSION: &str = "session";

fn marked(visit: &Visit, client: &str, session: &str) -> Shared {
    let mark = visit.mark.clone().with("clientId", client);
    mark.with("sessionId", session)
}

impl Deref for Connection {
    type Target = Arc<Session>;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

impl Sessions {
    pub fn new(updates: Arc<EventBus>) -> Self {
        Self(Arc::new(Known {
            all: Mutex::default(),
            pending: AtomicUsize::default(),
            load: Load::default(),
            updates,
            telling: Mutex::default(),
        }))
    }

    pub fn load(&self) -> &Load {
        &self.0.load
    }

    /// How many connections have not said who they are.
    pub fn pending(&self) -> usize {
        self.0.pending.load(Ordering::Relaxed)
    }

    /// Notes a connection whose client still has to say who it is.
    pub fn await_hello(&self, mark: &Shared) -> Pending {
        let count = self.0.pending.fetch_add(1, Ordering::Relaxed) + 1;
        self.0.load.count(|it| it.connected_awaiting_hello += 1);
        tracing::info!(
            module = SERVER,
            shared = ?mark,
            totalPendingConnections = count,
            "Client connected; awaiting hello"
        );
        Pending {
            sessions: self.clone(),
            mark: mark.clone(),
            state: Waiting::Open(Farewell::lost()),
        }
    }

    /// Adds a connection to its client.
    pub fn join(&self, client: String, peer: Peer, visit: Visit) -> Connection {
        let visited = visit.clone();
        let (session, resumed, total) = {
            let mut all = lock(&self.0.all);
            // A plugin that comes again begins anew.
            let same = |session: &&Arc<Session>| {
                session.client == client && session.peer == peer && !session.is_plugin()
            };
            let known = all.iter().find(same).cloned();
            let resumed = known.is_some();
            let session = known.unwrap_or_else(|| {
                let session = Arc::new(Session::new(
                    client,
                    peer,
                    visit.clone(),
                    self.0.load.clone(),
                ));
                all.push(Arc::clone(&session));
                session
            });
            // The list stays locked until here, so that nobody takes the client off it meanwhile.
            session.arrive(visit);
            (session, resumed, connections(&all))
        };
        self.tell();
        self.0.load.count(|it| match resumed {
            true => it.hello_resumed += 1,
            false => it.hello_new += 1,
        });
        if !resumed {
            tracing::trace!(
                module = SESSION,
                shared = ?session.mark,
                "agent.session.lifecycle.created"
            );
        }
        let mark = marked(&visited, &session.client, &session.id);
        let mark = mark.with("appVersion", visited.app_version.as_deref());
        tracing::info!(
            module = SERVER,
            shared = ?mark,
            resumed,
            totalSessions = total,
            "Client connected via hello"
        );
        Connection {
            session,
            sessions: self.clone(),
            mark,
            farewell: Mutex::new(Some(Farewell::lost())),
        }
    }

    /// Notes that a client brings others.
    pub fn brings_others(&self, session: &Session) {
        lock(&session.state).visit.host_link = true;
        self.tell();
    }

    pub fn all(&self) -> Vec<Arc<Session>> {
        lock(&self.0.all).clone()
    }

    /// Takes everybody off the list who came over a network, except the client with the session `except`.
    /// Returns how many there were.
    pub fn cut_off(&self, except: Option<&str>) -> usize {
        let mut all = lock(&self.0.all);
        let stays = |session: &Arc<Session>| {
            session.is_local() || session.is_plugin() || Some(&*session.id) == except
        };
        let gone: Vec<_> = all.extract_if(.., |session| !stays(session)).collect();
        let left = connections(&all);
        drop(all);
        self.tell();
        for session in &gone {
            left_the_list(
                session,
                left,
                "Session evicted after daemon password change",
            );
        }
        gone.len()
    }

    /// Tells everybody soon that the list is not as before.
    fn tell(&self) {
        let mut telling = lock(&self.0.telling);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if std::mem::replace(&mut *telling, true) {
            return;
        }
        let known = Arc::clone(&self.0);
        runtime.spawn(async move {
            tokio::time::sleep(TOGETHER).await;
            *lock(&known.telling) = false;
            known.updates.publish(Event::Clients);
        });
    }

    /// Takes a client off the list, unless it came back since.
    fn forget(&self, gone: &Arc<Session>, visits: u64, why: &str) {
        let mut all = lock(&self.0.all);
        let before = all.len();
        all.retain(|session| {
            let state = lock(&session.state);
            !Arc::ptr_eq(session, gone) || state.connections > 0 || state.visits != visits
        });
        if all.len() < before {
            let left = connections(&all);
            drop(all);
            self.tell();
            left_the_list(gone, left, why);
        }
    }
}

/// How many connections these clients have.
fn connections(all: &[Arc<Session>]) -> usize {
    let each = all.iter().map(|session| lock(&session.state).connections);
    each.sum()
}

/// `total` are the connections of all others.
fn left_the_list(session: &Session, total: usize, why: &str) {
    session.load.count(|it| it.session_cleanup += 1);
    let shared = &session.mark;
    tracing::trace!(module = SERVER, ?shared, totalSessions = total, "{why}");
    tracing::trace!(module = SESSION, ?shared, "agent.session.lifecycle.cleanup");
}

impl Drop for Connection {
    fn drop(&mut self) {
        let (others, left) = {
            let mut state = lock(&self.session.state);
            state.connections -= 1;
            let last = state.connections == 0;
            (state.connections, last.then_some(state.visits))
        };
        self.sessions.tell();
        if let Some(visits) = left
            && self.session.is_plugin()
        {
            let why = "Plugin session disconnected";
            return self.sessions.forget(&self.session, visits, why);
        }
        // Nobody waits for a client that a new password took off the list.
        let listed = lock(&self.sessions.0.all)
            .iter()
            .any(|one| Arc::ptr_eq(one, &self.session));
        let farewell = lock(&self.farewell).take().filter(|_| listed);
        if let Some(Farewell { code, reason }) = farewell {
            let (shared, reason) = (&self.mark, Json(reason));
            self.sessions.load().count(|it| match others {
                0 => it.session_disconnected_waiting_reconnect += 1,
                _ => it.session_socket_disconnected_attached += 1,
            });
            match others {
                0 => tracing::info!(
                    module = SERVER,
                    ?shared,
                    code,
                    ?reason,
                    reconnectGraceMs = PATIENCE.as_secs() * 1000,
                    "Client disconnected; waiting for reconnect"
                ),
                others => tracing::info!(
                    module = SERVER,
                    ?shared,
                    remainingSockets = others,
                    code,
                    ?reason,
                    "Client socket disconnected; session remains attached"
                ),
            }
        }
        let (Some(visits), Ok(runtime)) = (left, tokio::runtime::Handle::try_current()) else {
            return;
        };
        let (sessions, session) = (self.sessions.clone(), Arc::clone(&self.session));
        runtime.spawn(async move {
            tokio::time::sleep(PATIENCE).await;
            sessions.forget(&session, visits, "Client disconnected (grace timeout)");
        });
    }
}

#[cfg(test)]
impl Visit {
    pub fn of_owner() -> Self {
        Self {
            rights: Rights::owner(),
            kind: WSClientType::Browser,
            info: None,
            app_version: None,
            proof: Proof::None,
            user_agent: None,
            address: None,
            over_relay: false,
            source: OWNER.into(),
            routed: false,
            via: None,
            host_link: false,
            mark: Shared::default(),
            cut: CutOff::never(),
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is a single step, so the value is whole after a panic.
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use corso_protocol::DaemonPermission as Permission;

    #[tokio::test]
    async fn connections_of_one_client_have_the_rights_of_the_newest() {
        let sessions = Sessions::new(Arc::default());
        let few = Rights::owner().limited_to(&[Permission::DaemonRead]);
        let join = |name: &str, peer, visit| sessions.join(name.into(), peer, visit);
        let mut named = Visit::of_owner();
        named.app_version = Some("1".into());
        let first = join("a", Peer::Network, named);
        let other = join("b", Peer::Network, Visit::of_owner());
        let local = join("a", Peer::Owner, Visit::of_owner());
        let mut less = Visit::of_owner();
        less.rights = few.clone();
        let _second = join("a", Peer::Network, less);
        assert_eq!(first.rights(), few);
        assert_eq!(
            (other.rights(), local.rights()),
            (Rights::owner(), Rights::owner())
        );
        let (seen, connections) = first.seen();
        assert_eq!((seen.app_version.as_deref(), connections), (Some("1"), 2));
    }

    #[tokio::test]
    async fn a_new_password_leaves_the_user_and_whoever_set_it() {
        let sessions = Sessions::new(Arc::default());
        let join = |name: &str, peer| sessions.join(name.into(), peer, Visit::of_owner());
        let _local = join("a", Peer::Owner);
        let setter = join("a", Peer::Network);
        let other = join("b", Peer::Network);
        drop(join("c", Peer::Network));
        assert_eq!(sessions.cut_off(Some(&setter.id)), 2);
        assert_eq!(sessions.all().len(), 2);
        // It is a new client when it comes back.
        let again = join("b", Peer::Network);
        assert_ne!(again.id, other.id);
        let waited_for = || {
            let mut count = 0;
            let load = sessions.load();
            load.count(|it| count = it.session_disconnected_waiting_reconnect);
            count
        };
        // That was "c", which left before there was a new password.
        assert_eq!(waited_for(), 1);
        drop(other);
        assert_eq!(waited_for(), 1);
        drop(again);
        assert_eq!(waited_for(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_may_come_back_before_it_is_forgotten() {
        let updates = Arc::new(EventBus::default());
        let news = Arc::new(AtomicUsize::new(0));
        let heard = Arc::clone(&news);
        updates.listen(move |_| {
            heard.fetch_add(1, Ordering::Relaxed);
            true
        });
        let sessions = Sessions::new(updates);
        let join = || sessions.join("a".into(), Peer::Network, Visit::of_owner());
        let first = join();
        let id = first.id.clone();
        drop(first);
        tokio::time::sleep(PATIENCE / 2).await;
        assert_eq!(news.load(Ordering::Relaxed), 1);
        assert_eq!(sessions.all()[0].seen().1, 0);
        drop(join());
        tokio::time::sleep(PATIENCE * 2 / 3).await;
        assert_eq!(sessions.all()[0].id, id);
        tokio::time::sleep(PATIENCE).await;
        assert!(sessions.all().is_empty());
        assert_eq!(news.load(Ordering::Relaxed), 3);
    }
}
