//! Adds the project of a folder that a window was opened with.

use std::path::PathBuf;

use corso_settings_view::LocalHost;
use corso_ui::shell::Asked;
use gpui::{App, Context, Window};

use super::Daemons;
use crate::local_daemon::Start;
use crate::say;

pub(super) struct Waiting {
    folder: String,
    /// The user was asked for a host, because there is none.
    has_asked: bool,
}

impl Daemons {
    pub(crate) fn open_folder(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(folder) = folder.into_os_string().into_string() else {
            say("The name of the folder to open is not Unicode.");
            return;
        };
        self.launched = Some(Waiting {
            folder,
            has_asked: false,
        });
        self.open_waiting_folder(window, cx);
    }

    /// Only once the app's own daemon runs, or is known not to.
    pub(super) fn open_waiting_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waits_for_local(cx) {
            return;
        }
        let asks = self.has_failed_local(cx);
        let Some(waiting) = &mut self.launched else {
            return;
        };
        if let Some(shown) = &self.shown {
            let folder = std::mem::take(&mut waiting.folder);
            self.launched = None;
            shown.screens.update(cx, |screens, cx| {
                screens.open_launched_folder(folder, asks, window, cx);
            });
        } else if !waiting.has_asked {
            waiting.has_asked = true;
            // Without the shell there is no window any more.
            let _ = self
                .shell
                .update(cx, |_, cx| cx.emit(Asked::DirectConnection));
        }
    }

    /// A folder of this machine must not go to another one by itself then.
    fn has_failed_local(&self, cx: &App) -> bool {
        let Some(local) = self.local.daemon() else {
            return false;
        };
        let local = local.read(cx);
        let hosts = self.hosts.read(cx);
        let is_known = match local.host() {
            LocalHost::Is(host) => hosts.find(host.as_str()).is_some(),
            LocalHost::Unknown | LocalHost::None => false,
        };
        matches!(local.start(), Start::Failed { .. }) && !is_known
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use crate::windows::tests::{open, start};

    #[test]
    fn without_a_host_the_user_is_asked_for_one_once() {
        let mut app = TestAppContext::single();
        let kept = start(&mut app);
        let (window, daemons) = open(&kept, &mut app);
        let mut open_again = |folder: Option<&str>| {
            app.update_window(window, |_, window, cx| {
                daemons.update(cx, |daemons, cx| {
                    match folder {
                        Some(folder) => daemons.open_folder(folder.into(), window, cx),
                        None => daemons.open_waiting_folder(window, cx),
                    }
                    let waiting = daemons.launched.as_ref().expect("it waits");
                    (waiting.folder.clone(), waiting.has_asked)
                })
            })
            .unwrap()
            .unwrap()
        };
        assert_eq!(open_again(Some("/src/alpha")), ("/src/alpha".into(), true));
        assert_eq!(open_again(None), ("/src/alpha".into(), true));
    }
}
