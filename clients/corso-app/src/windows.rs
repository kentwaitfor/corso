//! The windows of the app. Each one has its own connections and shows its own workspace. What the
//! app keeps, all of them share.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
use corso_content::links;
use corso_hosts::Connection;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
use corso_notifications::Destination;
use corso_ui::shell::Shell;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
use corso_ui::shell::WindowWanted;
use corso_ui::storage::Storage;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
use corso_ui::toast::{self, Toast};
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
use gpui::actions;
use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, Entity, Task, TitlebarOptions, WeakEntity, Window, WindowDecorations,
    WindowOptions, point, px,
};

use crate::daemon::{self, Daemons};
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
use crate::placement;
use crate::setup::Guide;
use crate::{Kept, help, motion, say, settings, usage};

#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
actions!(windows, [NewWindow]);

/// Where a window opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// Where the last one was. As in Paseo, only such a window is remembered.
    Last,
    /// Beside the one in front, in the usual size.
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    Beside,
}

#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
pub(crate) fn init(cx: &mut App) {
    // On macOS, the menu has the key.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([gpui::KeyBinding::new("ctrl-shift-n", NewWindow, None)]);
    cx.on_action(|_: &NewWindow, cx| {
        // The window in front is busy with the action until then.
        cx.defer(|cx| open_beside(None, cx));
    });
}

/// Opens another window in front of the others.
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
pub(crate) fn open_beside(folder: Option<PathBuf>, cx: &mut App) {
    if let Some(kept) = cx.try_global::<Kept>().cloned() {
        open(kept, Place::Beside, folder, cx);
        cx.activate(true);
    }
}

/// The user can open a project of the sidebar in a window of its own.
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
fn follow_wanted(shell: &Entity<Shell>, cx: &mut App) {
    cx.subscribe(shell, |_, WindowWanted(folder), cx| {
        let folder = PathBuf::from(folder);
        // The window with the sidebar is busy until then.
        cx.defer(|cx| {
            let Some(kept) = cx.try_global::<Kept>().cloned() else {
                return;
            };
            let opened = try_open(kept, Place::Beside, Some(folder), cx);
            cx.spawn(async move |cx| {
                if !opened.await {
                    let failed = Toast::error("Couldn't open a new window");
                    cx.update(|cx| toast::show_in_sidebar(failed, cx));
                }
            })
            .detach();
        });
    })
    .detach();
}

type Own = (AnyWindowHandle, WeakEntity<Daemons>);

/// The daemons of each window.
#[derive(Clone, Default)]
pub(crate) struct Windows(Rc<RefCell<Vec<Own>>>);

impl Windows {
    fn add(&self, window: AnyWindowHandle, daemons: WeakEntity<Daemons>) {
        let mut all = self.0.borrow_mut();
        all.retain(|(_, daemons)| daemons.upgrade().is_some());
        all.push((window, daemons));
    }

    /// All that are open, the oldest first.
    pub(crate) fn all(&self) -> Vec<(AnyWindowHandle, Entity<Daemons>)> {
        let all = self.0.borrow();
        all.iter()
            .filter_map(|(window, daemons)| Some((*window, daemons.upgrade()?)))
            .collect()
    }

    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    pub(crate) fn open_link(&self, wanted: AnyWindowHandle, to: links::Place, cx: &mut App) {
        let all = self.all();
        let Some((window, daemons)) = all.into_iter().find(|(own, _)| *own == wanted) else {
            return;
        };
        // The window may just be closing.
        let _ = window.update(cx, |_, window, cx| {
            daemons.update(cx, |daemons, cx| daemons.open_link(to, window, cx));
        });
    }

    /// Goes to what a notice is about.
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    pub(crate) fn open(&self, wanted: AnyWindowHandle, opens: Destination, cx: &mut App) {
        let own = self
            .0
            .borrow()
            .iter()
            .find(|(own, _)| *own == wanted)
            .cloned();
        let Some((window, daemons)) = own else { return };
        // The window may just be closing.
        let _ = window.update(cx, |_, window, cx| {
            let _ = daemons.update(cx, |daemons, cx| daemons.open_notified(opens, window, cx));
        });
    }
}

/// Opens a window of the app. It adds the folder as a project.
pub(crate) fn open(kept: Kept, place: Place, folder: Option<PathBuf>, cx: &mut App) {
    try_open(kept, place, folder, cx).detach();
}

/// Tells whether it could open.
fn try_open(
    kept: Kept,
    place: Place,
    #[cfg_attr(
        any(target_family = "wasm", target_os = "ios"),
        expect(unused_variables, reason = "only the desktop app opens folders")
    )]
    folder: Option<PathBuf>,
    cx: &mut App,
) -> Task<bool> {
    let options = options(&*kept.storage, place, cx);
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    // A link never waits for a window beside others.
    let link = (place == Place::Last).then(|| {
        kept.link.window_opens();
        kept.link.clone()
    });
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    let waiting = link.clone();
    let window = cx.open_window(options, move |window, cx| {
        #[cfg(target_os = "ios")]
        crate::status_bar(window);
        #[cfg_attr(
            any(target_family = "wasm", target_os = "ios"),
            expect(unused_variables, reason = "only the desktop app opens links")
        )]
        let (shell, daemons) = fill(&kept, daemon::nearest(&kept), window, cx);
        #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
        // It was only just made.
        let _ = daemons.update(cx, |daemons, cx| {
            if let Some(to) = waiting.and_then(|waiting| waiting.window_is_done()) {
                daemons.open_link(to, window, cx);
            }
            if let Some(folder) = folder {
                daemons.open_folder(folder, window, cx);
            }
        });
        shell.update(cx, |_, cx| {
            motion::follow(window, cx);
            #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
            if place == Place::Last {
                placement::follow(kept.storage.clone(), window, cx);
            }
        });
        shell
    });
    cx.spawn(async move |_| {
        let Err(why) = window.await else { return true };
        say(&format!("A window did not open: {why}"));
        #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
        if let Some(link) = link {
            link.window_is_done();
        }
        false
    })
}

/// Everything in a window. It ends with the window, and so do its connections.
fn fill(
    kept: &Kept,
    near: Option<Connection>,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<Shell>, WeakEntity<Daemons>) {
    let Kept {
        storage, choices, ..
    } = kept.clone();
    let shell = cx.new(|cx| Shell::new(window, cx));
    let settings = settings::follow(&shell, choices.clone(), window, cx);
    if let Some(notices) = kept.notices.clone() {
        settings.update(cx, |settings, cx| settings.set_notices(notices, cx));
    }
    let for_setup = {
        let settings = settings.read(cx);
        (settings.providers_for_setup(), settings.skills_for_setup())
    };
    let guide = Guide::new(
        &shell,
        choices.clone(),
        for_setup,
        kept.hosts.clone(),
        storage.clone(),
        window,
        cx,
    );
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    if let Some(command) = crate::command_line::here() {
        settings.update(cx, |settings, cx| settings.set_command(command.clone(), cx));
        guide.update(cx, |guide, cx| guide.set_command(command, cx));
    }
    let daemons = daemon::connect(&shell, settings.clone(), guide, kept, near, window, cx);
    usage::follow(&shell, &choices, &daemons, &settings, &storage, window, cx);
    help::follow(&shell, &choices, &daemons, window, cx);
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    follow_wanted(&shell, cx);
    kept.windows
        .add(window.window_handle(), daemons.downgrade());
    (shell, daemons.downgrade())
}

/// As the original's desktop app opens a window. Phones and browsers choose the size themselves.
#[cfg_attr(
    any(target_family = "wasm", target_os = "ios"),
    expect(unused_variables, reason = "there is one place for the window")
)]
fn options(storage: &dyn Storage, place: Place, cx: &mut App) -> WindowOptions {
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    let (bounds, display_id) = match place {
        Place::Last => placement::find(storage, cx),
        Place::Beside => placement::beside(cx),
    };
    #[cfg(any(target_family = "wasm", target_os = "ios"))]
    let (bounds, display_id) = (
        gpui::WindowBounds::centered(None, gpui::size(px(1200.), px(800.)), cx),
        None,
    );
    WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some(corso_content::own::NAME.into()),
            appears_transparent: true,
            // The original opens it with them 4 points lower, and moves them at once.
            traffic_light_position: Some(point(px(16.), px(10.))),
        }),
        app_id: Some(corso_content::own::SHORT_NAME.into()),
        // On Linux, where the app draws its own buttons.
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::OnceCell;

    use corso_ui::device::Device;
    use corso_ui::shell;
    use corso_ui::theme::Preference;
    use gpui::TestAppContext;

    use super::*;

    /// All that is there before the first window. It keeps nothing.
    pub(crate) fn start(app: &mut TestAppContext) -> Kept {
        app.update(|cx| {
            let device = Device::forgetful();
            let storage = device.storage.clone();
            shell::init(Preference::Auto, device, cx);
            corso_screens::init(cx);
            let choices = settings::load(&storage, cx);
            Kept::new(storage, choices, cx)
        })
    }

    /// A window that looks for no daemon beside those that are kept.
    pub(crate) fn open(
        kept: &Kept,
        app: &mut TestAppContext,
    ) -> (AnyWindowHandle, WeakEntity<Daemons>) {
        let (kept, seen) = (kept.clone(), Rc::new(OnceCell::new()));
        let filled = seen.clone();
        app.update(|cx| {
            cx.open_window(WindowOptions::default(), move |window, cx| {
                let (shell, daemons) = fill(&kept, None, window, cx);
                let _ = filled.set((window.window_handle(), daemons));
                shell
            })
            .detach();
        });
        app.run_until_parked();
        seen.get().expect("a window").clone()
    }

    /// On macOS the app goes on without a window, and may open another one.
    #[test]
    fn a_closed_window_ends_its_connections() {
        let mut app = TestAppContext::single();
        let kept = start(&mut app);
        for _ in 0..2 {
            let (opened, daemons) = open(&kept, &mut app);
            assert!(daemons.upgrade().is_some());
            app.update_window(opened, |_, window, _| window.remove_window())
                .expect("it is open");
            app.run_until_parked();
            assert!(app.windows().is_empty());
            assert!(daemons.upgrade().is_none(), "it is still connected");
        }
    }

    #[test]
    fn the_buttons_of_macos_are_where_the_original_moves_them() {
        let mut app = TestAppContext::single();
        let kept = start(&mut app);
        let options = app.update(|cx| options(&*kept.storage, Place::Last, cx));
        let place = options.titlebar.and_then(|bar| bar.traffic_light_position);
        assert_eq!(place, Some(point(px(16.), px(10.))));
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn there_can_be_more_than_one() {
        let mut app = TestAppContext::single();
        let kept = start(&mut app);
        app.update(|cx| {
            init(cx);
            cx.set_global(kept);
            cx.dispatch_action(&NewWindow);
        });
        app.run_until_parked();
        assert_eq!(app.windows().len(), 1);
        app.dispatch_action(app.windows()[0], NewWindow);
        app.run_until_parked();
        assert_eq!(app.windows().len(), 2);
    }
}
