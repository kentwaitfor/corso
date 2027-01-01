//! What a window shows of the daemon that the app starts.

use corso_client::connection::State;
use corso_help_view::{FailedStart, Retry};
use gpui::prelude::*;
use gpui::{App, Context, Entity, Subscription, Window};

use super::Daemons;
use crate::local_daemon::{ForSettings, Local, Start};

pub(super) struct Follows {
    local: Option<Entity<Local>>,
    failed: Option<(Entity<FailedStart>, Subscription)>,
    _follow: Option<Subscription>,
}

impl Follows {
    pub(super) fn new(
        local: Option<Entity<Local>>,
        window: &mut Window,
        cx: &mut Context<Daemons>,
    ) -> Self {
        let follow = local.as_ref().map(|local| {
            cx.observe_in(local, window, |daemons, _, window, cx| {
                daemons.follow_local(cx);
                daemons.describe_hosts(window, cx);
                daemons.open_waiting_folder(window, cx);
            })
        });
        Self {
            local,
            failed: None,
            _follow: follow,
        }
    }

    pub(super) const fn daemon(&self) -> Option<&Entity<Local>> {
        self.local.as_ref()
    }

    pub(super) fn waits(&self, cx: &App) -> bool {
        let local = self.local.as_ref();
        local.is_some_and(|local| *local.read(cx).start() != Start::Over)
    }
}

impl Daemons {
    #[cfg(test)]
    pub(crate) const fn says_why_it_failed(&self) -> bool {
        self.local.failed.is_some()
    }

    /// Those whose folders the app opens by itself.
    #[cfg(test)]
    pub(crate) fn near(&self) -> Vec<String> {
        let shown = self.shown.iter().flat_map(|shown| shown.hosts.iter());
        let near = shown.filter(|(_, own)| own.own.told().workspaces.opens_folders);
        near.map(|(host, _)| host.0.clone()).collect()
    }

    /// Tells the settings, and shows the logo while the daemon starts or why it did not.
    pub(super) fn follow_local(&mut self, cx: &mut Context<Self>) {
        let Some(local) = self.local.local.clone() else {
            return;
        };
        let (host, start) = {
            let local = local.read(cx);
            (local.host().clone(), local.start().clone())
        };
        self.settings.update(cx, |settings, cx| {
            settings.set_local_daemon(Some(ForSettings::of(&local)), host, cx);
        });
        // As in Paseo, one daemon that answers is enough.
        if self.has_answer() {
            return;
        }
        match start {
            Start::Running => {
                self.local.failed = None;
                let _ = self.shell.update(cx, |shell, cx| shell.start_again(cx));
            }
            Start::Failed { why, log } => {
                if self.local.failed.is_some() {
                    return;
                }
                let page = cx.new(|cx| FailedStart::new(why, log, cx));
                let retry = cx.subscribe(&page, move |_, _, _: &Retry, cx| {
                    local.update(cx, Local::start_if_wanted);
                });
                let view = page.clone().into();
                self.local.failed = Some((page, retry));
                let _ = self
                    .shell
                    .update(cx, |shell, cx| shell.fail_start(view, cx));
            }
            Start::Over => {
                // Such as after a failure, when the user wants no daemon of the app any more.
                self.local.failed = None;
                let _ = self.shell.update(cx, |shell, cx| shell.start_again(cx));
                // Nobody needs to wait for the next try, because the daemon may be there now.
                for link in self.links.values() {
                    if matches!(link.client.status().state, State::Disconnected { .. }) {
                        link.client.came_to_front();
                    }
                }
                self.start(cx);
                if self.hosts.read(cx).all().is_empty() && self.is_alone() {
                    let _ = self.shell.update(cx, |shell, cx| shell.welcome(cx));
                }
            }
        }
    }
}
