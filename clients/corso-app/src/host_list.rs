//! The buttons in the sidebar that list the hosts.

use corso_ui::shell::{SettingsPage, SettingsWanted, Shell};
use corso_workspaces::HostId;
use corso_workspaces_view::{HostsButton, HostsEvent};
use gpui::prelude::*;
use gpui::{App, Entity, Window};

use crate::daemon::Daemons;

/// What the user wants to do with the hosts of a list.
pub(crate) enum Wish {
    Open(String),
    Add,
    Manage,
}

impl Wish {
    pub(crate) fn fulfill(
        self,
        shell: &Entity<Shell>,
        daemons: &Entity<Daemons>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Self::Open(id) => daemons.update(cx, |daemons, cx| {
                daemons.show_host(shell, HostId(id), window, cx);
            }),
            Self::Add => daemons.update(cx, |daemons, cx| daemons.add_host(window, cx)),
            Self::Manage => shell.update(cx, |_, cx| cx.emit(SettingsWanted(SettingsPage::Hosts))),
        }
    }
}

/// One for the footer, and one for a phone.
pub(crate) fn buttons(
    shell: &Entity<Shell>,
    daemons: &Entity<Daemons>,
    window: &mut Window,
    cx: &mut App,
) -> [Entity<HostsButton>; 2] {
    let buttons = [
        cx.new(HostsButton::in_footer),
        cx.new(HostsButton::on_phone),
    ];
    for button in &buttons {
        show(button, daemons, cx);
        // The shell keeps the buttons.
        let shown = button.downgrade();
        cx.observe(daemons, move |daemons, cx| {
            if let Some(button) = shown.upgrade() {
                show(&button, &daemons, cx);
            }
        })
        .detach();
        let (shell, daemons) = (shell.downgrade(), daemons.clone());
        window
            .subscribe(button, cx, move |_, event, window, cx| {
                let wish = match event {
                    HostsEvent::Opened => {
                        return daemons.update(cx, |daemons, cx| daemons.measure_new(cx));
                    }
                    HostsEvent::Open(id) => Wish::Open(id.clone()),
                    HostsEvent::Add => Wish::Add,
                    HostsEvent::Manage => Wish::Manage,
                };
                if let Some(shell) = shell.upgrade() {
                    wish.fulfill(&shell, &daemons, window, cx);
                }
            })
            .detach();
    }
    buttons
}

fn show(button: &Entity<HostsButton>, daemons: &Entity<Daemons>, cx: &mut App) {
    let hosts = daemons.read(cx).listed(cx);
    button.update(cx, |button, cx| button.show(hosts, cx));
}
