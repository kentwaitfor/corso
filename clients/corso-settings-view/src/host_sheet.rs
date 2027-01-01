//! The sheet in which a setting of a host is edited.

use corso_ui::names::Name;
use corso_ui::sheet::{Done, Filling};
use corso_ui::shell::Shell;
use gpui::{App, Entity, WeakEntity, Window};

/// Only as long as the host is there. Without it the sheet closes without a word, as in Paseo.
pub(crate) struct HostSheet<F>(Option<WeakEntity<F>>);

impl<F> Default for HostSheet<F> {
    fn default() -> Self {
        Self(None)
    }
}

impl<F: Filling> HostSheet<F> {
    pub(crate) fn open(
        &mut self,
        name: Name,
        filling: Entity<F>,
        shell: &WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0 = Some(filling.downgrade());
        // Without the shell nobody can see it.
        let _ = shell.update(cx, |shell, cx| shell.open_sheet(name, filling, window, cx));
    }

    pub(crate) fn host_is(&mut self, is_online: bool, cx: &mut App) {
        if is_online {
            return;
        }
        if let Some(filling) = self.0.take() {
            // The person may have closed it already.
            let _ = filling.update(cx, |_, cx| cx.emit(Done));
        }
    }
}
