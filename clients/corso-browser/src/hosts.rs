//! Pages that come through the computer of their workspace, so that they reach what only that one reaches.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU16;

use corso_browser_link::Partition;
use uuid::Uuid;

use crate::browser::{Browser, BrowserId, Routing};
use crate::profiles::ProfileSlug;

/// The id that a host gives itself.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostName(String);

/// For names of folders. It never changes, or the cookies of all hosts are lost.
const HOSTS: Uuid = Uuid::from_u128(0x6f1d_7a52_9c0b_4e1e_8f37_2b64_d3a1_90c5);

impl HostName {
    /// `None` for an empty one.
    pub fn new(id: &str) -> Option<Self> {
        let id = id.trim();
        (!id.is_empty()).then(|| Self(id.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Where its pages keep their things, apart from those of this computer and of all other hosts.
    fn partition(&self, profile: &ProfileSlug, port: NonZeroU16) -> Option<Partition> {
        let folder = Uuid::new_v5(&HOSTS, self.0.as_bytes()).simple();
        let name = match profile.is_default() {
            true => folder.to_string(),
            false => format!("{folder}-profile-{profile}"),
        };
        Partition::of_host(&name, port)
    }
}

/// Whether pages can come through a host. The best is first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Way {
    /// It is this computer, so they come from there anyway.
    Near,
    Open,
    NeedsUpdate,
    Connecting,
    Away,
}

/// The port of this computer where the pages of a host go in, and what is behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    /// It stays the same as long as the app runs. `None` if there could not be one.
    pub port: Option<NonZeroU16>,
    pub state: GateState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateState {
    Connecting,
    Up,
    /// It was up before.
    Lost,
    /// With what to tell the person.
    Failed(String),
}

/// Where the page of a tab comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// From this computer. If the workspace is on another one, that is `other`.
    Here {
        other: Option<HostName>,
    },
    Through {
        host: HostName,
        link: Link,
    },
    Blocked {
        host: HostName,
        why: Blocked,
    },
}

/// How it goes with a host whose pages are there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Up,
    /// The page stays, and reaches nothing for now.
    Reconnecting,
    Failed,
}

/// Why no page can come through a host now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    Connecting,
    NeedsUpdate,
    Away,
    /// With what to tell the person.
    Failed(String),
}

impl Route {
    /// The other computer that the workspace is on.
    pub fn host(&self) -> Option<&HostName> {
        match self {
            Self::Here { other } => other.as_ref(),
            Self::Through { host, .. } | Self::Blocked { host, .. } => Some(host),
        }
    }

    pub fn is_here(&self) -> bool {
        matches!(self, Self::Here { .. })
    }
}

struct Host {
    way: Way,
    gate: Option<Gate>,
    /// Their pages have been there, so they stay when the host is away for a while.
    bound: BTreeSet<ProfileSlug>,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            way: Way::Away,
            gate: None,
            bound: BTreeSet::new(),
        }
    }
}

/// All hosts, and which tabs belong to them.
#[derive(Default)]
pub(crate) struct Hosts {
    all: BTreeMap<HostName, Host>,
    homes: BTreeMap<BrowserId, HostName>,
}

/// Where to open a page, or that it has to wait.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Opens {
    In(Option<Partition>),
    Waits,
}

impl Hosts {
    pub(crate) fn settle(&mut self, id: &BrowserId, host: HostName) -> bool {
        self.homes.insert(id.clone(), host.clone()) != Some(host)
    }

    pub(crate) fn leave(&mut self, id: &BrowserId) {
        self.homes.remove(id);
    }

    /// Gives whether that is new.
    pub(crate) fn follow(&mut self, host: HostName, way: Way) -> bool {
        let is_known = self.all.contains_key(&host);
        let own = self.all.entry(host).or_default();
        std::mem::replace(&mut own.way, way) != way || !is_known
    }

    pub(crate) fn gate(&self, host: &HostName) -> Option<&Gate> {
        self.all.get(host)?.gate.as_ref()
    }

    pub(crate) fn follow_gate(&mut self, host: &HostName, gate: Gate) {
        if let Some(own) = self.all.get_mut(host) {
            own.gate = Some(gate);
        }
    }

    pub(crate) fn forget(&mut self, host: &HostName) {
        self.all.remove(host);
    }

    /// The pages of this profile have been there now, if they could.
    pub(crate) fn bind(&mut self, browser: &Browser) {
        let Some(host) = self.homes.get(browser.id()) else {
            return;
        };
        let Some(host) = self.all.get_mut(host) else {
            return;
        };
        let is_up = |gate: &Gate| gate.port.is_some() && gate.state == GateState::Up;
        if host.way == Way::Open && host.gate.as_ref().is_some_and(is_up) {
            host.bound.insert(browser.profile().clone());
        }
    }

    pub(crate) fn route(&self, browser: &Browser) -> Route {
        let Some(name) = self.homes.get(browser.id()) else {
            return Route::Here { other: None };
        };
        // Nothing is known of a host that the app does not have, so it is away.
        let host = self.all.get(name);
        let way = host.map_or(Way::Away, |host| host.way);
        if way == Way::Near {
            return Route::Here { other: None };
        }
        let name = name.clone();
        if browser.routing_mode == Some(Routing::Local) {
            return Route::Here { other: Some(name) };
        }
        let gate = host.and_then(|host| host.gate.as_ref());
        let is_bound = host.is_some_and(|host| host.bound.contains(browser.profile()));
        let state = gate.map(|gate| &gate.state);
        let link = match (way, state) {
            (Way::Open, Some(GateState::Up)) => Some(Link::Up),
            (Way::Open, Some(GateState::Failed(_))) if is_bound => Some(Link::Failed),
            (Way::Open | Way::Connecting | Way::Away, _) if is_bound => Some(Link::Reconnecting),
            _ => None,
        };
        if let Some(link) = link {
            return Route::Through { host: name, link };
        }
        let why = match (way, state) {
            (Way::NeedsUpdate, _) => Blocked::NeedsUpdate,
            (Way::Away, _) => Blocked::Away,
            (Way::Open, Some(GateState::Failed(why))) => Blocked::Failed(why.clone()),
            (Way::Open | Way::Connecting | Way::Near, _) => Blocked::Connecting,
        };
        Route::Blocked { host: name, why }
    }

    /// The host whose gate the page of this tab needs, if there can be one.
    pub(crate) fn needed(&self, browser: &Browser) -> Option<HostName> {
        let name = self.homes.get(browser.id())?;
        let is_open = self.all.get(name)?.way == Way::Open;
        let is_through = browser.routing_mode != Some(Routing::Local);
        (is_open && is_through).then(|| name.clone())
    }

    pub(crate) fn opens(&self, browser: &Browser) -> Opens {
        let profile = browser.profile();
        match self.route(browser) {
            Route::Here { .. } => Opens::In(profile.partition()),
            Route::Blocked { .. } => Opens::Waits,
            Route::Through { host, .. } => {
                let gate = self.all.get(&host).and_then(|host| host.gate.as_ref());
                let partition = gate.and_then(|gate| host.partition(profile, gate.port?));
                // Never from this computer in place of the other one.
                partition.map_or(Opens::Waits, |partition| Opens::In(Some(partition)))
            }
        }
    }
}
