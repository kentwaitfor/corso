//! Goes to what a link from outside names.

use corso_content::links::Place;
use corso_ui::shell::{Asked, SettingsWanted};
use gpui::{Context, Window};

use super::Daemons;

impl Daemons {
    /// All but the settings need a host, so before the first one is to see they wait for it.
    pub(crate) fn open_link(&mut self, to: Place, window: &mut Window, cx: &mut Context<Self>) {
        // The newest one counts.
        self.link = None;
        match (&self.shown, to) {
            (Some(shown), to) => shown
                .screens
                .update(cx, |screens, cx| screens.show_place(&to, window, cx)),
            (None, Place::Settings(page)) => {
                // Without the shell there is no window any more.
                let _ = self.shell.update(cx, |_, cx| match page {
                    Some(page) => cx.emit(SettingsWanted(page)),
                    None => cx.emit(Asked::OpenSettings),
                });
            }
            (None, to) => self.link = Some(to),
        }
    }

    pub(super) fn open_waiting_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.is_some()
            && let Some(to) = self.link.take()
        {
            self.open_link(to, window, cx);
        }
    }

    /// Whether something is in front, and the link that waits.
    #[cfg(test)]
    pub(crate) fn link_state(&self, cx: &gpui::App) -> (bool, Option<Place>) {
        let shell = self.shell.upgrade();
        let has_front = shell.is_some_and(|shell| shell.read(cx).has_front());
        (has_front, self.link.clone())
    }
}
