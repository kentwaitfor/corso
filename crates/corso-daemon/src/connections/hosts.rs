//! Daemons on other machines. This one keeps a connection to each, and lets its own clients work there through it. The
//! other way round it takes the clients that other daemons bring.

mod budget;
mod calls;
mod channels;
mod frames;
pub mod keyed;
mod link;
mod route;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use corso_core::hosts::{
    Actor, Added, Change, Host, HostError, HostId, HostKey, Hosts, NewHost, Trouble,
};
use corso_protocol::{
    DaemonPermission, HostDirectory, HostDirectorySelf, HostSummary, HostSummaryError,
    HostSummarySource, HostSummaryStatus as Status,
};
use corso_relay::MachineKeys;
use jiff::Timestamp;
use thiserror::Error;
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;
use tokio::time::{Instant, sleep, timeout_at};
use uuid::Uuid;

use self::budget::Budget;
use self::link::{Card, Info, Link, meet};
use crate::adapters::host_file::HostFile;
use crate::updates::{Update, Updates};

pub use calls::{Calls, closed};
pub use channels::{Channels, End};
pub use frames::{MARK, Passed, is_compressed, read as read_frame};
pub use route::{Caller, Listener, Speaker, hashed};

/// How many bytes may wait for all hosts together.
const HELD: usize = 256 * 1024 * 1024;
/// How many routes there can be to all hosts together.
const ROUTES: usize = 128;
/// How long the other daemon may take to say on a new route who it is.
const HANDSHAKE: Duration = Duration::from_secs(15);
/// The pause before the second try. It doubles each time, up to the longest.
const FIRST_PAUSE: Duration = Duration::from_millis(1500);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// Why something with another host did not work, as clients get it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct Fault {
    pub code: &'static str,
    pub message: String,
}

impl Fault {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { code, message }
    }

    fn broken() -> Self {
        let error = "Host operation failed. Check the connection and retry.";
        Self::new("host_error", error)
    }

    fn broken_line() -> Self {
        Self::new("host_offline", "Host transport failed")
    }
}

impl From<HostError> for Fault {
    fn from(error: HostError) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

pub struct ConnectedHosts {
    file: HostFile,
    user_home: PathBuf,
    server: String,
    label: String,
    keys: MachineKeys,
    updates: Arc<Updates>,
    held: Arc<Budget>,
    places: Arc<Semaphore>,
    known: Mutex<Known>,
}

struct Known {
    /// `None` if the file cannot be read.
    hosts: Option<Hosts>,
    /// Those that are switched on.
    lines: HashMap<HostId, Line>,
    /// Counts the lines, so that an old one changes nothing about a new one.
    count: u64,
    is_over: bool,
}

/// What keeps the connection to a host.
struct Line {
    number: u64,
    state: State,
    task: AbortHandle,
}

enum State {
    /// The trouble is what the user has to do before it can work.
    Connecting(Option<Trouble>),
    Online(Online),
    Waiting {
        trouble: Trouble,
        next: Timestamp,
    },
    Stopped(Trouble),
}

struct Online {
    link: Arc<Link>,
    since: String,
    version: Option<String>,
    permissions: Option<Vec<DaemonPermission>>,
}

impl ConnectedHosts {
    pub fn load(
        home: &Path,
        user_home: PathBuf,
        server: &str,
        label: &str,
        keys: MachineKeys,
        updates: Arc<Updates>,
    ) -> Arc<Self> {
        let file = HostFile::new(home);
        let hosts = file.load();
        if let Err(error) = &hosts {
            tracing::error!("Cannot read saved connected hosts: {error:#}");
        }
        Arc::new(Self {
            file,
            user_home,
            server: server.into(),
            label: label.into(),
            keys,
            updates,
            held: Budget::new(HELD),
            places: Arc::new(Semaphore::new(ROUTES)),
            known: Mutex::new(Known {
                hosts: hosts.ok(),
                lines: HashMap::new(),
                count: 0,
                is_over: false,
            }),
        })
    }

    /// Connects to every host.
    pub fn start(self: &Arc<Self>) {
        let mut known = self.known();
        let hosts = known.hosts.iter().flat_map(Hosts::all);
        let ids: Vec<_> = hosts.map(|host| host.id.clone()).collect();
        for id in ids {
            self.connect(&mut known, &id);
        }
    }

    pub fn stop(&self) {
        let mut known = self.known();
        known.is_over = true;
        for (_, line) in known.lines.drain() {
            line.end(Fault::new("host_offline", "Daemon is stopping"));
        }
    }

    pub fn directory(&self) -> Result<HostDirectory, Fault> {
        let known = self.known();
        let hosts = known.hosts.as_ref().ok_or_else(Fault::broken)?;
        let summaries = hosts
            .all()
            .iter()
            .map(|host| summary(host, known.lines.get(&host.id)));
        Ok(HostDirectory {
            self_: HostDirectorySelf {
                server_id: self.server.clone(),
                label: self.label.clone(),
            },
            hosts: summaries.collect(),
        })
    }

    pub fn add(self: &Arc<Self>, new: NewHost, actor: &Actor) -> Result<HostSummary, Fault> {
        let mut known = self.known();
        let id = HostId(format!("hst_{}", Uuid::new_v4()));
        let key = Uuid::new_v4().to_string();
        let added = self.change(&mut known, |hosts| {
            hosts.add(new, actor, id.clone(), key).map_err(Into::into)
        })?;
        let id = match added {
            Added::Known(id) => return known.summary(&id),
            Added::New => id,
        };
        self.connect(&mut known, &id);
        let summary = known.summary(&id);
        drop(known);
        self.updates.publish(Update::Hosts);
        summary
    }

    pub fn update(
        self: &Arc<Self>,
        id: &HostId,
        change: Change,
        actor: &Actor,
    ) -> Result<HostSummary, Fault> {
        let mut known = self.known();
        let restarts = self.change(&mut known, |hosts| {
            hosts.change(id, change, actor).map_err(Into::into)
        })?;
        if restarts {
            let is_on = known.host(id)?.enabled;
            let code = if is_on {
                "host_offline"
            } else {
                "host_disabled"
            };
            known.disconnect(id, code);
            self.connect(&mut known, id);
        }
        let summary = known.summary(id);
        drop(known);
        self.updates.publish(Update::Hosts);
        summary
    }

    pub fn remove(&self, id: &HostId, actor: &Actor) -> Result<(), Fault> {
        let mut known = self.known();
        self.change(&mut known, |hosts| {
            hosts.remove(id, actor).map_err(Into::into)
        })?;
        known.disconnect(id, "host_unknown");
        drop(known);
        self.updates.publish(Update::Hosts);
        Ok(())
    }

    /// Opens a route to the daemon with this id.
    pub async fn open(&self, server: &str, caller: Caller) -> Result<(Speaker, Listener), Fault> {
        let until = Instant::now() + HANDSHAKE;
        let link = self.known().link_to(server)?;
        let place = Arc::clone(&self.places).try_acquire_owned();
        let place = place.map_err(|_| Fault::new("resource_limit", "Too many routed sessions"))?;
        let opened = timeout_at(until, link.open()).await;
        let late = |_| Fault::new("host_offline", "Host handshake timed out");
        let opened = opened.map_err(late)??;
        let (own, server) = (self.server.clone(), server.to_owned());
        Ok(route::begin(
            link, opened, caller, own, server, until, place,
        ))
    }

    /// Changes the list if it can be saved.
    fn change<T>(
        &self,
        known: &mut Known,
        change: impl FnOnce(&mut Hosts) -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        if known.is_over {
            return Err(Fault::new("host_offline", "Daemon is stopping"));
        }
        let mut hosts = known.hosts.clone().ok_or_else(Fault::broken)?;
        let changed = change(&mut hosts)?;
        self.save(known, hosts)?;
        Ok(changed)
    }

    fn save(&self, known: &mut Known, hosts: Hosts) -> Result<(), Fault> {
        self.file.save(&hosts).map_err(|error| {
            tracing::error!("cannot save the connected hosts: {error:#}");
            Fault::broken()
        })?;
        known.hosts = Some(hosts);
        Ok(())
    }

    /// Begins to connect to a host, if it is switched on.
    fn connect(self: &Arc<Self>, known: &mut Known, id: &HostId) {
        if known.is_over || !known.host(id).is_ok_and(|host| host.enabled) {
            return;
        }
        known.count += 1;
        let number = known.count;
        // It waits for the lock, so the line is there when it looks.
        let task = tokio::spawn(Arc::clone(self).keep(id.clone(), number));
        let line = Line {
            number,
            state: State::Connecting(None),
            task: task.abort_handle(),
        };
        known.lines.insert(id.clone(), line);
    }

    /// Connects again and again, until the user has to do something about it.
    async fn keep(self: Arc<Self>, id: HostId, number: u64) {
        let card = Card {
            client: format!("host-link-{}-{id}", self.server),
            label: self.label.clone(),
            keys: self.keys.clone(),
        };
        // Hosts that are away and hosts that are not fit for this are asked again at a pace of their own.
        let (mut lost, mut unfit) = (0, 0);
        loop {
            let Ok(host) = self.known().host(&id).cloned() else {
                return;
            };
            let target = host.connection.target();
            let met = meet(target, host.key.as_ref(), &self.user_home, &card).await;
            let (trouble, tries) = match met {
                Err(Trouble::Itself) => (self.met_itself(&id, number), &mut lost),
                Err(trouble) => (trouble, &mut lost),
                Ok(met) => {
                    lost = 0;
                    let (info, key) = (met.info.clone(), met.key.clone());
                    if key.is_none() {
                        tracing::info!(registration = %id, "Connected host has no key to show");
                    }
                    let (link, work) = Link::new(met, Arc::clone(&self.held));
                    match self.accept(&id, number, info, key, &link) {
                        Err(trouble) => (trouble, &mut unfit),
                        Ok(()) => {
                            unfit = 0;
                            tracing::info!(registration = %id, "Connected host is online");
                            self.updates.publish(Update::Hosts);
                            (work.run(&link).await, &mut lost)
                        }
                    }
                }
            };
            let state = match trouble.is_final() {
                true => State::Stopped(trouble),
                false => State::Waiting {
                    next: Timestamp::now() + pause(*tries),
                    trouble,
                },
            };
            let pause = pause(*tries);
            *tries += 1;
            let is_over = matches!(state, State::Stopped(_));
            if !self.set(&id, number, state) || is_over {
                return;
            }
            sleep(pause).await;
            if !self.connecting(&id, number) {
                return;
            }
        }
    }

    /// The address leads back here.
    fn met_itself(&self, id: &HostId, number: u64) -> Trouble {
        let mut known = self.known();
        let known = &mut *known;
        if known.line(id, number).is_some()
            && let Some(mut hosts) = known.hosts.clone()
        {
            match hosts.met(id, &self.server) {
                Ok(true) => drop(self.save(known, hosts)),
                Ok(false) => {}
                Err(trouble) => return trouble,
            }
        }
        Trouble::Itself
    }

    /// Takes the daemon that answered, if it is the right one.
    fn accept(
        &self,
        id: &HostId,
        number: u64,
        info: Info,
        key: Option<HostKey>,
        link: &Arc<Link>,
    ) -> Result<(), Trouble> {
        let unsaved = |_| Trouble::Unreachable;
        let mut known = self.known();
        let known = &mut *known;
        if known.line(id, number).is_none() {
            return Err(Trouble::Unreachable);
        }
        let mut hosts = known.hosts.clone().ok_or(Trouble::Unreachable)?;
        let mut is_news = hosts.met(id, &info.server)?;
        if let Some(key) = key {
            is_news |= hosts.knows(id, key);
        }
        if is_news {
            // It stays known also if it cannot be used.
            self.save(known, hosts.clone()).map_err(unsaved)?;
        }
        hosts.check(id, &info.server, &self.server, info.able)?;
        let since = format!("{:.3}", Timestamp::now());
        hosts.came_online(id, since.clone());
        self.save(known, hosts).map_err(unsaved)?;
        if let Some(line) = known.line(id, number) {
            line.state = State::Online(Online {
                link: Arc::clone(link),
                since,
                version: info.version,
                permissions: info.permissions,
            });
        }
        Ok(())
    }

    /// `false` if this line does not count any more.
    fn set(&self, id: &HostId, number: u64, state: State) -> bool {
        {
            let mut known = self.known();
            let Some(line) = known.line(id, number) else {
                return false;
            };
            if let State::Online(online) = std::mem::replace(&mut line.state, state) {
                let server = known.host(id).ok().and_then(|host| host.server.clone());
                online.link.end(route::gone(&server.unwrap_or_default()));
            }
        }
        self.updates.publish(Update::Hosts);
        true
    }

    /// The same for the next try. What the user has to do stays there meanwhile.
    fn connecting(&self, id: &HostId, number: u64) -> bool {
        let before = self.known().line(id, number).map(|line| match &line.state {
            State::Waiting { trouble, .. } if *trouble == Trouble::TooOld => Some(Trouble::TooOld),
            _ => None,
        });
        before.is_some_and(|trouble| self.set(id, number, State::Connecting(trouble)))
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // The list and the lines are replaced in single steps, so they are whole after a panic.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Known {
    fn host(&self, id: &HostId) -> Result<&Host, Fault> {
        let hosts = self.hosts.as_ref().ok_or_else(Fault::broken)?;
        Ok(hosts.find(id)?)
    }

    fn line(&mut self, id: &HostId, number: u64) -> Option<&mut Line> {
        let line = self.lines.get_mut(id);
        line.filter(|line| line.number == number)
    }

    fn summary(&self, id: &HostId) -> Result<HostSummary, Fault> {
        Ok(summary(self.host(id)?, self.lines.get(id)))
    }

    fn disconnect(&mut self, id: &HostId, code: &'static str) {
        if let Some(line) = self.lines.remove(id) {
            let error = "Host access was disabled, replaced or removed";
            line.end(Fault::new(code, error));
        }
    }

    fn link_to(&self, server: &str) -> Result<Arc<Link>, Fault> {
        let hosts = self.hosts.as_ref().ok_or_else(Fault::broken)?;
        let host = hosts
            .of_server(server)
            .ok_or_else(|| Fault::new("host_unknown", format!("Unknown host {server}")))?;
        if !host.enabled {
            let error = format!("Enable host {server} before using it");
            return Err(Fault::new("host_disabled", error));
        }
        let state = self.lines.get(&host.id).map(|line| &line.state);
        match state {
            Some(State::Online(online)) => Ok(Arc::clone(&online.link)),
            Some(
                State::Waiting { trouble, .. }
                | State::Stopped(trouble)
                | State::Connecting(Some(trouble)),
            ) => Err(Fault::new(trouble.code(), trouble.to_string())),
            Some(State::Connecting(None)) | None => {
                let error = format!("Host {server} is offline");
                Err(Fault::new("host_offline", error))
            }
        }
    }
}

impl Line {
    fn end(self, why: Fault) {
        self.task.abort();
        if let State::Online(online) = self.state {
            online.link.end(why);
        }
    }
}

fn pause(tries: u32) -> Duration {
    let longer = FIRST_PAUSE.saturating_mul(2_u32.saturating_pow(tries));
    longer.min(LONGEST_PAUSE)
}

/// The host as clients see it, without anything secret.
fn summary(host: &Host, line: Option<&Line>) -> HostSummary {
    let state = line.map(|line| &line.state);
    let (status, trouble) = match state {
        None if host.enabled => (Status::Connecting, None),
        None => (Status::Disabled, None),
        Some(State::Connecting(trouble)) => (Status::Connecting, trouble.as_ref()),
        Some(State::Online(_)) => (Status::Online, None),
        Some(State::Waiting { trouble, .. }) => (Status::Offline, Some(trouble)),
        Some(State::Stopped(trouble)) => (Status::Error, Some(trouble)),
    };
    let online = match state {
        Some(State::Online(online)) => Some(online),
        _ => None,
    };
    HostSummary {
        registration_id: host.id.0.clone(),
        server_id: host.server.clone(),
        label: host.label.clone(),
        source: HostSummarySource {
            id: host.source.id.clone(),
            key: host.source.key.clone(),
        },
        metadata: host.notes.iter().cloned().collect(),
        enabled: host.enabled,
        status,
        target_description: host.connection.target().description.clone(),
        last_online_at: host.last_online.clone(),
        next_retry_at: match state {
            Some(State::Waiting { next, .. }) => Some(format!("{next:.3}")),
            _ => None,
        },
        error: trouble.map(|trouble| HostSummaryError {
            code: trouble.code().into(),
            message: trouble.to_string(),
        }),
        version: online.and_then(|online| online.version.clone().map(Some)),
        permissions: online.and_then(|online| online.permissions.clone()),
        connected_at: online.map(|online| Some(online.since.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::files::TestFolder;

    fn new(connection: &str) -> NewHost {
        NewHost {
            connection: connection.into(),
            ..NewHost::default()
        }
    }

    #[test]
    fn pauses_get_longer_up_to_a_limit() {
        let pauses = [0, 1, 4, 5, 90].map(|tries| pause(tries).as_millis());
        assert_eq!(pauses, [1500, 3000, 24_000, 30_000, 30_000]);
    }

    #[tokio::test]
    async fn a_file_that_cannot_be_read_stays_as_it_is() {
        let folder = TestFolder::new();
        let file = folder.0.join("hosts.json");
        std::fs::write(&file, "{").unwrap();
        let home = folder.0.clone();
        let hosts = ConnectedHosts::load(
            &folder.0,
            home,
            "s",
            "h",
            MachineKeys::make(rand::fill),
            Arc::default(),
        );
        let owner = Actor {
            source: "owner".into(),
            manages: true,
        };
        let broken = Err(Fault::broken());
        assert_eq!(hosts.directory().map(drop), broken);
        assert_eq!(hosts.add(new("b:1"), &owner).map(drop), broken);
        assert_eq!(std::fs::read(&file).unwrap(), b"{");
    }

    #[tokio::test]
    async fn a_host_is_there_until_it_is_removed() {
        let folder = TestFolder::new();
        let home = folder.0.clone();
        let hosts = ConnectedHosts::load(
            &folder.0,
            home,
            "s",
            "h",
            MachineKeys::make(rand::fill),
            Arc::default(),
        );
        let actor = |source: &str, manages| Actor {
            source: source.into(),
            manages,
        };
        // Nobody listens there.
        let address = "tcp://127.0.0.1:1?password=secret";
        let added = hosts.add(new(address), &actor("one", false)).unwrap();
        assert_eq!(added.status, Status::Connecting);
        assert!(!format!("{:?}", hosts.directory()).contains("secret"));
        let id = HostId(added.registration_id);
        let off = Change {
            enabled: Some(false),
            ..Change::default()
        };
        let off = hosts.update(&id, off, &actor("other", false)).unwrap();
        assert_eq!((off.status, off.error), (Status::Disabled, None));
        let removed = hosts.remove(&id, &actor("other", false));
        assert_eq!(removed.unwrap_err().code, "permission_denied");
        hosts.remove(&id, &actor("other", true)).unwrap();
        assert!(hosts.directory().unwrap().hosts.is_empty());
        let unknown = hosts.remove(&id, &actor("one", false)).unwrap_err();
        assert_eq!(unknown.code, "host_unknown");
        hosts.stop();
        let late = hosts.add(new("b:1"), &actor("one", false)).unwrap_err();
        assert_eq!(late.message, "Daemon is stopping");
    }
}
