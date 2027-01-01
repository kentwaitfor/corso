//! The computers that the pages of a tab can come through.

use std::collections::BTreeMap;

use corso_browser::{AgentWindow, BrowserId, Gate, HostName, Way};
use corso_ui::host_badge::Ink;
use corso_ui::icon::Icon;
use gpui::{App, Context, EntityId, SharedString};

use crate::tabs::{BrowserEvent, BrowserTabs};

/// Opens ports of this computer that lead to hosts. How it goes with them comes to [`BrowserTabs::follow_gate`], but
/// not before the call has returned.
pub trait Gates {
    /// Does nothing if it is open.
    fn open(&self, host: &HostName, cx: &mut App);
    /// Ends what goes through it, and opens it again.
    fn open_anew(&self, host: &HostName, cx: &mut App);
    /// Nobody needs it any more.
    fn close(&self, host: &HostName, cx: &mut App);
}

/// How the person tells a host from others.
#[derive(Clone, Debug, PartialEq)]
pub struct HostLook {
    pub label: SharedString,
    pub machine: Icon,
    /// Muted without one.
    pub ink: Option<Ink>,
}

/// What is known of a host for the button and the messages in a pane.
#[derive(Default)]
pub(crate) struct Known {
    pub(crate) gates: Option<Box<dyn Gates>>,
    looks: BTreeMap<HostName, HostLook>,
    /// Each window has a connection of its own, and any of them is good enough.
    ways: BTreeMap<HostName, BTreeMap<EntityId, Way>>,
}

impl BrowserTabs {
    /// The tab is in a workspace of this host.
    pub fn settle(&mut self, id: &BrowserId, host: HostName, cx: &mut Context<Self>) {
        if self.pages.settle(id, host) {
            self.open_gate(id, cx);
            Self::tell_hosts(cx);
        }
    }

    /// What `window` knows of a host.
    pub fn follow_host(
        &mut self,
        host: &HostName,
        window: EntityId,
        (way, look): (Way, HostLook),
        cx: &mut Context<Self>,
    ) {
        let ways = self.hosts.ways.entry(host.clone()).or_default();
        ways.insert(window, way);
        let is_new = self.hosts.looks.get(host) != Some(&look);
        if is_new {
            self.hosts.looks.insert(host.clone(), look);
        }
        self.take_best(host, is_new, cx);
    }

    /// The window is gone, and with it its connections.
    pub fn leave_window(&mut self, window: EntityId, cx: &mut Context<Self>) {
        self.pages.leave_window(AgentWindow(window.as_u64()));
        let left = |ways: &mut BTreeMap<EntityId, Way>| ways.remove(&window).is_some();
        let hosts = self.hosts.ways.iter_mut();
        let hosts = hosts.filter_map(|(host, ways)| left(ways).then(|| host.clone()));
        for host in hosts.collect::<Vec<_>>() {
            self.take_best(&host, false, cx);
        }
    }

    fn take_best(&mut self, host: &HostName, is_new: bool, cx: &mut Context<Self>) {
        let best = self.way(host);
        let has_changed = self.pages.follow_host(host.clone(), best);
        if has_changed && self.pages.need(host) {
            self.ask_gates(|gates, cx| gates.open(host, cx), cx);
        }
        if has_changed || is_new {
            Self::tell_hosts(cx);
        }
    }

    /// How it goes with the port that leads to a host.
    pub fn follow_gate(&mut self, host: &HostName, gate: Gate, cx: &mut Context<Self>) {
        self.pages.follow_gate(host, gate);
        Self::tell_hosts(cx);
    }

    /// The person does not want this host any more.
    pub fn forget_host(&mut self, host: &HostName, cx: &mut Context<Self>) {
        self.hosts.ways.remove(host);
        self.hosts.looks.remove(host);
        self.pages.forget_host(host);
        self.ask_gates(|gates, cx| gates.close(host, cx), cx);
        Self::tell_hosts(cx);
    }

    /// Whether links to this computer are better opened in a tab, because they mean the other one.
    pub fn leads_through(&self, host: &HostName) -> bool {
        self.way(host) == Way::Open
    }

    pub(crate) fn way(&self, host: &HostName) -> Way {
        let ways = self.hosts.ways.get(host);
        let best = ways.and_then(|ways| ways.values().min().copied());
        best.unwrap_or(Way::Away)
    }

    pub(crate) fn label(&self, host: &HostName) -> SharedString {
        let look = self.hosts.looks.get(host);
        let label = look.map(|look| look.label.clone());
        let label = label.filter(|label| !label.trim().is_empty());
        label.unwrap_or_else(|| host.as_str().to_owned().into())
    }

    pub(crate) fn look(&self, host: &HostName) -> Option<&HostLook> {
        self.hosts.looks.get(host)
    }

    pub(crate) fn open_gate(&self, id: &BrowserId, cx: &mut Context<Self>) {
        if let Some(host) = self.pages.needs(id) {
            self.ask_gates(|gates, cx| gates.open(&host, cx), cx);
        }
    }

    pub(crate) fn ask_gate(&self, host: &HostName, cx: &mut Context<Self>) {
        self.ask_gates(|gates, cx| gates.open(host, cx), cx);
    }

    pub(crate) fn open_gate_anew(&self, host: &HostName, cx: &mut Context<Self>) {
        self.ask_gates(|gates, cx| gates.open_anew(host, cx), cx);
    }

    fn ask_gates(&self, ask: impl FnOnce(&dyn Gates, &mut App), cx: &mut Context<Self>) {
        if let Some(gates) = &self.hosts.gates {
            ask(&**gates, cx);
        }
    }

    fn tell_hosts(cx: &mut Context<Self>) {
        cx.emit(BrowserEvent::Hosts);
        cx.notify();
    }
}
