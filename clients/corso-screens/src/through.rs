//! Web pages that come through the computer of a daemon.

use corso_browser::{Address, Gate, HostName, Way};
use corso_browser_view::HostLook;
use corso_ui::host_badge::Ink;
use corso_ui::icon::Icon;
use corso_workspaces::HostId;
use corso_workspaces_view::new_workspace::Link;
use gpui::{App, Context, Window};

use crate::browsing::shared;
use crate::page_host::link_of;
use crate::screens::Screens;

/// What a daemon is for web pages.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PageLead {
    /// It is on this computer, so nothing has to come through it.
    pub is_near: bool,
    /// Whether it lets pages through, while it is connected.
    pub is_open: bool,
    /// The color that the user gave its icon.
    pub ink: Option<Ink>,
}

/// How a daemon lets web pages come through its computer.
pub trait LeadsPages {
    fn page_lead(&self, cx: &App) -> PageLead;
    /// Its connection is there for the gates of [`browse_with`](crate::browse_with), as long as it lasts.
    fn offer_tunnels(&self, cx: &mut App);
}

/// Tells the tabs how it goes with the port that leads to a daemon.
pub fn follow_gate(host: &HostId, gate: Gate, cx: &mut App) {
    if let Some(host) = HostName::new(&host.0) {
        shared(cx).update(cx, |tabs, cx| tabs.follow_gate(&host, gate, cx));
    }
}

impl Screens {
    pub(crate) fn follow_page_way(&self, host: &HostId, cx: &mut Context<Self>) {
        let Some((name, own)) = HostName::new(&host.0).zip(self.hosts.at(host)) else {
            return;
        };
        let PageLead {
            is_near,
            is_open,
            ink,
        } = own.daemon.page_lead(cx);
        let way = match link_of(&own.told) {
            _ if is_near => Way::Near,
            Link::Online if is_open => Way::Open,
            Link::Online => Way::NeedsUpdate,
            Link::Connecting => Way::Connecting,
            Link::Offline => Way::Away,
        };
        let machine = &own.told.machine;
        let look = HostLook {
            label: machine.label.clone().into(),
            machine: machine.icon.unwrap_or(Icon::Server),
            ink,
        };
        let window = cx.entity_id();
        self.browsing.tabs.update(cx, |tabs, cx| {
            tabs.follow_host(&name, window, (way, look), cx);
        });
    }

    pub(crate) fn forget_page_way(&self, host: &HostId, cx: &mut Context<Self>) {
        if let Some(host) = HostName::new(&host.0) {
            self.browsing
                .tabs
                .update(cx, |tabs, cx| tabs.forget_host(&host, cx));
        }
    }

    /// Whether an address is on the computer of the open workspace, and that is not this one, so that only a tab of
    /// the app can show it.
    pub(crate) fn is_over_there(&self, url: &str, cx: &App) -> bool {
        let host = self.selected.as_ref();
        let host = host.and_then(|key| HostName::new(&key.host.0));
        self.browsing.is_possible(cx)
            && Address::is_near(url)
            && host.is_some_and(|host| self.browsing.tabs.read(cx).leads_through(&host))
    }

    /// Opens the address from a text of the workspace.
    pub(crate) fn open_address(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.is_over_there(url, cx) {
            true => self.new_browser(Some(url), window, cx),
            false => self.follow_link(url, window, cx),
        }
    }
}
