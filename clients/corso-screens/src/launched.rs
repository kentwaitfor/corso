//! The folder that a window was opened with. It becomes a project on one of the hosts.

use corso_workspaces::HostId;
use corso_workspaces::adding::Wish;
use gpui::{Context, Window};

use crate::screens::Screens;

#[derive(Default)]
pub(crate) enum Launched {
    #[default]
    Nothing,
    /// The user is choosing where the folder is.
    Choosing(String),
    /// For the connection to this host.
    Waiting {
        host: HostId,
        folder: String,
        is_again: bool,
    },
}

impl Screens {
    /// Adds a project with this folder, and asks for the host if there are several. It also asks
    /// if there is one and `asks`.
    pub fn open_launched_folder(
        &mut self,
        folder: String,
        asks: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = folder.trim().to_owned();
        if folder.is_empty() {
            return;
        }
        let hosts = self.machines();
        match &hosts[..] {
            [] => {}
            [only] if !asks => {
                let host = HostId(only.id.clone());
                self.add_launched(host, folder, false, window, cx);
            }
            _ => {
                self.launched = Launched::Choosing(folder);
                self.host_chooser.update(cx, |chooser, cx| {
                    chooser.open("Choose host", hosts, window, cx);
                });
            }
        }
    }

    /// Whether the user chose the host for a folder. Otherwise it was for something else.
    pub(crate) fn launch_on(
        &mut self,
        host: &HostId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Launched::Choosing(folder) = &mut self.launched else {
            return false;
        };
        let folder = std::mem::take(folder);
        self.add_launched(host.clone(), folder, false, window, cx);
        true
    }

    fn add_launched(
        &mut self,
        host: HostId,
        folder: String,
        is_again: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.launched = Launched::Waiting {
            host,
            folder,
            is_again,
        };
        self.follow_launched(window, cx);
    }

    /// As in Paseo, nobody hears that it did not work. After a lost connection it is tried once more.
    pub(crate) fn follow_launched(&mut self, window: &Window, cx: &Context<Self>) {
        let Launched::Waiting { host, .. } = &self.launched else {
            return;
        };
        let told = self.hosts.told(host);
        let Some(daemon) = self
            .hosts
            .daemon(host)
            .filter(|_| told.is_connected && told.host.is_some())
        else {
            return;
        };
        let can_add = told.projects.adds;
        let daemon = daemon.clone();
        let Launched::Waiting {
            host,
            folder,
            is_again,
        } = std::mem::take(&mut self.launched)
        else {
            return;
        };
        if !can_add {
            return;
        }
        let added = daemon.add_project(&Wish::Open {
            path: folder.clone(),
        });
        cx.spawn_in(window, async move |screens, cx| {
            if added.await.is_ok() || is_again {
                return;
            }
            let _ = screens.update_in(cx, |screens, window, cx| {
                let is_lost = !screens.hosts.told(&host).is_connected;
                if is_lost && matches!(screens.launched, Launched::Nothing) {
                    screens.add_launched(host, folder, true, window, cx);
                }
            });
        })
        .detach();
    }
}
