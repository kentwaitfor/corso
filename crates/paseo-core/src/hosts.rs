//! Daemons on other machines that this one works with: who is saved, and what may be changed about them.

use std::fmt;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use thiserror::Error;

mod target;

pub use target::{Connection, Place, SshPlace, Target, TargetError};

/// The most hosts that can be saved.
const MOST: usize = 128;

/// Names one saved host for as long as it is saved.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostId(pub String);

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Who saved a host, and under which name of their own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub key: String,
}

/// The public key by which the daemon there is known from the first connection on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostKey(pub String);

/// What the user notes about a host, in the order in which they wrote it.
pub type Notes = Vec<(String, String)>;

#[derive(Debug, Clone)]
pub struct Host {
    pub id: HostId,
    /// The id that the daemon there says it has. `None` until the first connection.
    pub server: Option<String>,
    pub connection: Connection,
    pub key: Option<HostKey>,
    pub label: Option<String>,
    pub notes: Notes,
    pub source: Source,
    pub enabled: bool,
    pub last_online: Option<String>,
}

/// Who asks for a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub source: String,
    /// May change what others saved.
    pub manages: bool,
}

#[derive(Debug, Default)]
pub struct NewHost {
    pub connection: String,
    pub label: Option<String>,
    pub notes: Notes,
    /// The caller's own name for it. With the same one it is not saved twice.
    pub key: Option<String>,
}

#[derive(Debug, Default)]
pub struct Change {
    pub label: Option<Option<String>>,
    pub notes: Option<Notes>,
    pub enabled: Option<bool>,
    pub connection: Option<String>,
    /// Whoever answers at the new address is right.
    pub new_identity: bool,
}

impl Change {
    /// Whether the line to the host has to be opened again.
    fn restarts(&self) -> bool {
        self.connection.is_some() || self.enabled.is_some() || self.new_identity
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HostError {
    #[error(transparent)]
    Target(#[from] TargetError),
    #[error("This source key already exists. Update its registration explicitly.")]
    Taken,
    #[error("Remove a host before adding another (limit {MOST})")]
    Full,
    #[error("Unknown host registration")]
    Unknown,
    #[error("Only the source or access manager can replace its connection and metadata")]
    NotYoursToChange,
    #[error("Only the source or access manager can remove this host. Disable it to stop access.")]
    NotYoursToRemove,
    #[error("Identity replacement requires a replacement connection")]
    NoNewConnection,
}

impl HostError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Target(_) | Self::NoNewConnection => "invalid_connection",
            Self::Taken => "source_conflict",
            Self::Full => "resource_limit",
            Self::Unknown => "host_unknown",
            Self::NotYoursToChange | Self::NotYoursToRemove => "permission_denied",
        }
    }
}

/// The name of someone who comes through another daemon. `source` is the name that they have there.
pub fn source_through(server: &str, source: &str) -> String {
    let part = |text: &str| utf8_percent_encode(text, OUTSIDE).to_string();
    format!("route:owner:{}:{}", part(server), part(source))
}

/// What JavaScript's `encodeURIComponent` leaves as it is.
const OUTSIDE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// Why a host cannot be used now.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Trouble {
    #[error("Daemon identity changed. Verify the destination and explicitly replace its identity.")]
    OtherDaemon,
    #[error("This connection reaches this daemon. Remove it or replace the connection.")]
    Itself,
    #[error("Another registration already owns this daemon. Remove the duplicate registration.")]
    Duplicate,
    #[error("Update the destination daemon to use connected hosts; retrying automatically.")]
    TooOld,
    #[error("Host rejected the credentials. Replace the connection credentials.")]
    Refused,
    #[error("Cannot reach host. Check the connection; retrying automatically.")]
    Unreachable,
    #[error("{0}. Check the SSH configuration on this daemon. Retrying automatically.")]
    Ssh(&'static str),
}

impl Trouble {
    pub fn code(&self) -> &'static str {
        match self {
            Self::OtherDaemon => "server_id_mismatch",
            Self::Itself => "self_host",
            Self::Duplicate => "duplicate_host",
            Self::TooOld => "unsupported_capability",
            Self::Refused => "authentication_failed",
            Self::Unreachable => "host_offline",
            Self::Ssh(_) => "ssh_authentication_failed",
        }
    }

    /// Whether it stays like this until the user changes something.
    pub fn is_final(&self) -> bool {
        match self {
            Self::OtherDaemon | Self::Itself | Self::Duplicate | Self::Refused => true,
            Self::TooOld | Self::Unreachable | Self::Ssh(_) => false,
        }
    }
}

/// What came of saving a host.
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    New,
    /// It was there already.
    Known(HostId),
}

/// The saved hosts, in the order in which they were added.
#[derive(Debug, Clone, Default)]
pub struct Hosts(Vec<Host>);

impl Hosts {
    pub fn new(hosts: Vec<Host>) -> Self {
        Self(hosts)
    }

    pub fn all(&self) -> &[Host] {
        &self.0
    }

    pub fn find(&self, id: &HostId) -> Result<&Host, HostError> {
        let host = self.0.iter().find(|host| host.id == *id);
        host.ok_or(HostError::Unknown)
    }

    /// The host whose daemon has this id.
    pub fn of_server(&self, server: &str) -> Option<&Host> {
        let mut hosts = self.0.iter();
        hosts.find(|host| host.server.as_deref() == Some(server))
    }

    fn find_mut(&mut self, id: &HostId) -> Result<&mut Host, HostError> {
        let host = self.0.iter_mut().find(|host| host.id == *id);
        host.ok_or(HostError::Unknown)
    }

    /// `id` and `key` are for a new host, and for one that has no name of its own.
    pub fn add(
        &mut self,
        new: NewHost,
        actor: &Actor,
        id: HostId,
        key: String,
    ) -> Result<Added, HostError> {
        let connection = Connection::read(new.connection)?;
        let source = Source {
            id: actor.source.clone(),
            key: new.key.unwrap_or(key),
        };
        if let Some(known) = self.0.iter().find(|host| host.source == source) {
            let is_same = same_address(known, &connection)
                && known.label == new.label
                && sorted(&known.notes) == sorted(&new.notes);
            return match is_same {
                true => Ok(Added::Known(known.id.clone())),
                false => Err(HostError::Taken),
            };
        }
        if self.0.len() >= MOST {
            return Err(HostError::Full);
        }
        self.0.push(Host {
            id,
            server: None,
            key: connection.target().key.clone().map(HostKey),
            connection,
            label: new.label,
            notes: new.notes,
            source,
            enabled: true,
            last_online: None,
        });
        Ok(Added::New)
    }

    /// Returns whether the line to the host has to be opened again.
    pub fn change(
        &mut self,
        id: &HostId,
        change: Change,
        actor: &Actor,
    ) -> Result<bool, HostError> {
        let restarts = change.restarts();
        let host = self.find_mut(id)?;
        let is_deep = change.connection.is_some() || change.notes.is_some() || change.new_identity;
        if is_deep && actor.source != host.source.id && !actor.manages {
            return Err(HostError::NotYoursToChange);
        }
        if change.new_identity && change.connection.is_none() {
            return Err(HostError::NoNewConnection);
        }
        if let Some(connection) = change.connection {
            let connection = Connection::read(connection)?;
            if change.new_identity {
                (host.server, host.key) = (None, None);
            }
            // An address that names another key does not replace the known one by itself.
            let named = connection.target().key.clone().map(HostKey);
            host.key = host.key.take().or(named);
            host.connection = connection;
        }
        if let Some(label) = change.label {
            host.label = label;
        }
        if let Some(notes) = change.notes {
            host.notes = notes;
        }
        if let Some(enabled) = change.enabled {
            host.enabled = enabled;
        }
        Ok(restarts)
    }

    pub fn remove(&mut self, id: &HostId, actor: &Actor) -> Result<(), HostError> {
        let host = self.find(id)?;
        if actor.source != host.source.id && !actor.manages {
            return Err(HostError::NotYoursToRemove);
        }
        self.0.retain(|host| host.id != *id);
        Ok(())
    }

    /// Notes who answered. The first one that does is the right one from then on. Returns whether that is news.
    pub fn met(&mut self, id: &HostId, server: &str) -> Result<bool, Trouble> {
        let Ok(host) = self.find_mut(id) else {
            return Ok(false);
        };
        match &host.server {
            Some(known) if known != server => Err(Trouble::OtherDaemon),
            Some(_) => Ok(false),
            None => {
                host.server = Some(server.into());
                Ok(true)
            }
        }
    }

    /// Whether the daemon that answered can be used. `own` is the id of this daemon, and `able` says whether the
    /// other one can take part.
    pub fn check(&self, id: &HostId, server: &str, own: &str, able: bool) -> Result<(), Trouble> {
        if server == own {
            return Err(Trouble::Itself);
        }
        if self.of_server(server).is_some_and(|first| first.id != *id) {
            return Err(Trouble::Duplicate);
        }
        if able { Ok(()) } else { Err(Trouble::TooOld) }
    }

    pub fn came_online(&mut self, id: &HostId, now: String) {
        if let Ok(host) = self.find_mut(id) {
            host.last_online = Some(now);
        }
    }

    /// From now on the key says who the host is, and nothing secret has to be kept for it. Returns whether that is
    /// news.
    pub fn knows(&mut self, id: &HostId, key: HostKey) -> bool {
        let Ok(host) = self.find_mut(id) else {
            return false;
        };
        let connection = host.connection.without_secrets();
        let is_news = host.key.as_ref() != Some(&key)
            || connection.secret_text() != host.connection.secret_text();
        (host.key, host.connection) = (Some(key), connection);
        is_news
    }
}

/// Once the key of a host is known, its address is kept without what let this daemon in.
fn same_address(known: &Host, given: &Connection) -> bool {
    let kept = known.connection.secret_text();
    kept == given.secret_text()
        || (known.key.is_some() && kept == given.without_secrets().secret_text())
}

fn sorted(notes: &Notes) -> Notes {
    let mut notes = notes.clone();
    notes.sort();
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(source: &str, manages: bool) -> Actor {
        Actor {
            source: source.into(),
            manages,
        }
    }

    fn id(name: &str) -> HostId {
        HostId(name.into())
    }

    fn new(connection: &str, key: &str) -> NewHost {
        NewHost {
            connection: connection.into(),
            key: Some(key.into()),
            ..NewHost::default()
        }
    }

    fn with(connection: &str) -> Hosts {
        let mut hosts = Hosts::default();
        let added = hosts.add(
            new(connection, "k"),
            &actor("owner", true),
            id("a"),
            "".into(),
        );
        assert_eq!(added, Ok(Added::New));
        hosts
    }

    #[test]
    fn a_source_behind_another_daemon_has_a_name_of_its_own() {
        assert_eq!(source_through("srv_a", "owner"), "route:owner:srv_a:owner");
        let twice = source_through("srv_b", &source_through("srv_a", "x y"));
        assert_eq!(twice, "route:owner:srv_b:route%3Aowner%3Asrv_a%3Ax%2520y");
    }

    #[test]
    fn a_name_of_the_source_stands_for_one_host() {
        let mut hosts = with("tcp://b:1?password=p");
        let owner = actor("owner", true);
        let mut add = |host, actor: &Actor| hosts.add(host, actor, id("n"), "x".into());
        let same = || new("tcp://b:1?password=p", "k");
        assert_eq!(add(same(), &owner), Ok(Added::Known(id("a"))));
        assert_eq!(add(new("b:2", "k"), &owner), Err(HostError::Taken));
        let noted = NewHost {
            notes: vec![("a".into(), "b".into())],
            ..same()
        };
        assert_eq!(add(noted, &owner), Err(HostError::Taken));
        assert_eq!(add(same(), &actor("other", false)), Ok(Added::New));
        // The password is gone by then, and whoever adds the host again still has it.
        assert!(hosts.knows(&id("a"), HostKey("key".into())));
        assert!(!hosts.knows(&id("a"), HostKey("key".into())));
        let kept = hosts.find(&id("a")).unwrap().connection.secret_text();
        assert_eq!(kept, "tcp://b:1");
        let again = hosts.add(same(), &owner, id("n"), "x".into());
        assert_eq!(again, Ok(Added::Known(id("a"))));
    }

    #[test]
    fn there_is_a_limit_that_known_hosts_do_not_meet() {
        let mut hosts = Hosts::default();
        let owner = actor("owner", true);
        for number in 0..MOST {
            let key = number.to_string();
            let added = hosts.add(new("b:1", &key), &owner, HostId(key.clone()), "".into());
            assert_eq!(added, Ok(Added::New));
        }
        let mut add = |key| hosts.add(new("b:1", key), &owner, id("n"), "".into());
        assert_eq!(add("0"), Ok(Added::Known(id("0"))));
        assert_eq!(add("new"), Err(HostError::Full));
    }

    #[test]
    fn others_may_only_switch_a_host_off() {
        let mut hosts = with("b:1");
        let other = actor("other", false);
        let mut change = |change, actor: &Actor| hosts.change(&id("a"), change, actor);
        let moved = || Change {
            connection: Some("b:2".into()),
            ..Change::default()
        };
        let off = Change {
            enabled: Some(false),
            ..Change::default()
        };
        let named = Change {
            label: Some(Some("B".into())),
            ..Change::default()
        };
        assert_eq!(change(moved(), &other), Err(HostError::NotYoursToChange));
        assert_eq!(change(off, &other), Ok(true));
        assert_eq!(change(named, &other), Ok(false));
        assert_eq!(change(moved(), &actor("access", true)), Ok(true));
        assert_eq!(
            hosts.remove(&id("a"), &other),
            Err(HostError::NotYoursToRemove)
        );
        assert_eq!(hosts.remove(&id("a"), &actor("owner", false)), Ok(()));
        assert_eq!(
            hosts.remove(&id("a"), &actor("owner", false)),
            Err(HostError::Unknown)
        );
    }

    #[test]
    fn the_first_daemon_that_answers_is_the_right_one() {
        let mut hosts = with("b:1");
        let owner = actor("owner", true);
        assert_eq!(hosts.met(&id("a"), "srv_b"), Ok(true));
        assert_eq!(hosts.met(&id("a"), "srv_b"), Ok(false));
        assert_eq!(hosts.met(&id("a"), "srv_c"), Err(Trouble::OtherDaemon));
        let change = |connection: Option<&str>| Change {
            connection: connection.map(Into::into),
            new_identity: true,
            ..Change::default()
        };
        assert_eq!(
            hosts.change(&id("a"), change(None), &owner),
            Err(HostError::NoNewConnection)
        );
        assert_eq!(
            hosts.change(&id("a"), change(Some("c:1")), &owner),
            Ok(true)
        );
        assert_eq!(hosts.met(&id("a"), "srv_c"), Ok(true));
    }

    #[test]
    fn a_known_key_stays_until_the_identity_is_replaced() {
        let mut hosts = with("tcp://b:1?daemonKey=one&daemonCode=c");
        let owner = actor("owner", true);
        let key = |hosts: &Hosts| hosts.all()[0].key.clone().map(|key| key.0);
        assert_eq!(key(&hosts).as_deref(), Some("one"));
        let mut change = |new_identity| {
            let change = Change {
                connection: Some("tcp://b:1?daemonKey=two".into()),
                new_identity,
                ..Change::default()
            };
            hosts.change(&id("a"), change, &owner).unwrap();
            key(&hosts)
        };
        assert_eq!(change(false).as_deref(), Some("one"));
        assert_eq!(change(true).as_deref(), Some("two"));
    }

    #[test]
    fn only_one_host_leads_to_a_daemon_and_none_to_this_one() {
        let mut hosts = with("b:1");
        let owner = actor("owner", true);
        hosts
            .add(new("b:1", "second"), &owner, id("b"), "".into())
            .unwrap();
        for name in ["a", "b"] {
            hosts.met(&id(name), "srv_b").unwrap();
        }
        let check = |name, server, able| hosts.check(&id(name), server, "srv_own", able);
        assert_eq!(check("a", "srv_b", true), Ok(()));
        assert_eq!(check("a", "srv_b", false), Err(Trouble::TooOld));
        assert_eq!(check("b", "srv_b", true), Err(Trouble::Duplicate));
        assert_eq!(check("a", "srv_own", true), Err(Trouble::Itself));
    }
}
