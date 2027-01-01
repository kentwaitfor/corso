//! The hosts as the list in the sidebar shows them.

use std::time::Duration;

use corso_screens::machine_of;
use corso_settings_view::{HostPage, Page};
use corso_ui::shell::Shell;
use corso_workspaces::HostId;
use corso_workspaces_view::new_workspace::Daemon;
use gpui::{App, Context, Entity, Window};

use super::{Connected, Daemons};

/// How long a host has to answer when it is measured for the list.
const PATIENCE: Duration = Duration::from_secs(3);

impl Daemons {
    /// Those of this machine come before all others.
    pub(crate) fn listed(&self, cx: &App) -> Vec<Daemon> {
        let mut hosts = self.connected(cx);
        hosts.sort_by_key(|own| !own.is_near.get());
        let hosts = hosts.iter();
        hosts
            .map(|own| machine_of(&own.host, &own.told()))
            .collect()
    }

    /// Lists the ways to add one.
    pub(crate) fn add_host(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_how(window, cx);
    }

    /// The regular checks tell how long a host takes to answer, but not right after it connected.
    pub(crate) fn measure_new(&self, cx: &mut Context<Self>) {
        for own in self.connected(cx) {
            if own.knows_trip() {
                continue;
            }
            let client = own.client.clone();
            cx.spawn(async move |daemons, cx| {
                // Whether it is still there is for the regular checks to find out.
                if let Ok(trip) = client.measure(PATIENCE).await {
                    own.measured.set(Some(trip));
                    let _ = daemons.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
    }

    /// Opens the settings of this host.
    pub(crate) fn show_host(
        &mut self,
        shell: &Entity<Shell>,
        host: HostId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settle_on(Some(host), cx);
        self.settings.update(cx, |settings, cx| {
            settings.start_over(cx);
            settings.open(Page::Host(HostPage::Daemon), cx);
        });
        let settings = self.settings.clone().into();
        shell.update(cx, |shell, cx| shell.show_in_front(settings, window, cx));
    }
}

impl Connected {
    fn knows_trip(&self) -> bool {
        self.measured.get().is_some() || self.client.status().round_trip.is_some()
    }
}
