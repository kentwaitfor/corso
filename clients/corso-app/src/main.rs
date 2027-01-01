//! The app for macOS, Linux, iOS and browsers.

mod adding;
mod archive;
mod background_work;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod browser;
mod changing;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod command_line;
mod daemon;
mod devices;
mod diagrams;
mod download;
#[cfg(target_os = "macos")]
mod end;
mod favorites;
#[cfg(target_family = "wasm")]
mod file_input;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod front;
#[cfg(all(test, unix))]
mod full_session;
mod help;
mod host_config;
mod host_lifecycle;
mod host_list;
mod hosts;
mod icons;
mod identity;
mod importing;
mod labels;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod links;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod local_daemon;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod log;
#[cfg(target_os = "macos")]
mod menus;
mod motion;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod notices;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod placement;
mod presence;
mod profiles;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod programs;
mod project_config;
mod provider_programs;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod second_start;
mod settings;
mod setup;
mod setups;
#[cfg(not(any(target_family = "wasm", target_os = "ios")))]
mod signals;
mod storage;
mod tunnels;
mod usage;
mod windows;
mod workspaces;

use std::rc::Rc;

use corso_network::Shelf;
use corso_settings_view::{Choices, Notices};
use corso_ui::device::Device;
use corso_ui::pointer::Pointer;
use corso_ui::shell;
use corso_ui::shortcut::Keyboard;
use corso_ui::storage::Storage;
use gpui::prelude::*;
use gpui::{App, Entity, Global};

use crate::hosts::Hosts;
use crate::windows::{Place, Windows};

fn main() {
    // The user's shell starts the app for this, and wants nothing else of it.
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    if corso_shell_environment::print_if_asked() {
        return;
    }
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    let Some(starts) = second_start::meet(storage::folder().as_deref()) else {
        return;
    };
    #[cfg(target_family = "wasm")]
    gpui_platform::web_init();
    // The connection to a daemon runs on it. The guard lets GPUI's thread start one.
    #[cfg(not(target_family = "wasm"))]
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a thread for the network");
    #[cfg(not(target_family = "wasm"))]
    let _guard = runtime.enter();

    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    if let Some(folder) = storage::folder() {
        log::start(&folder);
    }

    let app = application();
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    let links = {
        let (hand_over, links) = tokio::sync::mpsc::unbounded_channel();
        // The app may be closing.
        app.on_open_urls(move |urls| drop(hand_over.send(urls)));
        links
    };
    // macOS keeps the app without a window. A click on it in the Dock asks for one again.
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| {
        if cx.windows().is_empty()
            && let Some(kept) = cx.try_global::<Kept>().cloned()
        {
            windows::open(kept, Place::Last, None, cx);
        }
    });
    #[cfg(target_os = "ios")]
    app.run(|cx| start(storage::storage(), cx));
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    app.run(|cx| {
        start(storage::storage(), cx);
        links::follow(links, cx);
        second_start::follow(starts, cx);
    });
    #[cfg(target_family = "wasm")]
    app.run(|cx| {
        cx.spawn(async |cx| {
            let storage = storage::storage().await;
            cx.update(|cx| start(storage, cx));
        })
        .detach();
    });
}

fn start(storage: Rc<dyn Storage>, cx: &mut App) {
    let device = Device {
        keyboard: keyboard(),
        pointer: pointer(),
        storage: storage.clone(),
    };
    let choices = settings::load(&storage, cx);
    shell::init(choices.read(cx).preference(), device, cx);
    choices.update(cx, |choices, cx| choices.set_look(cx));
    corso_screens::init(cx);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    browser::offer(cx);
    #[cfg(target_family = "wasm")]
    corso_ui::file_chooser::use_chooser(file_input::FileInput, cx);
    diagrams::init(cx);
    settings::tell_screens(&choices, cx);
    #[cfg(target_os = "macos")]
    menus::init(cx);
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    signals::follow(cx);
    #[cfg(target_os = "macos")]
    end::follow(cx);
    let mut kept = Kept::new(storage, choices, cx);
    kept.shelf = storage::shelf(kept.hosts.read(cx).ids());
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    {
        kept.notices = notices::start(&kept, cx);
        kept.local = local_daemon::find(&kept.hosts, &kept.choices, cx);
        if let Some(local) = &kept.local {
            local.update(cx, local_daemon::Local::start_if_wanted);
        }
    }
    cx.set_global(kept.clone());
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    kept.link.set(links::in_arguments(
        std::env::args_os()
            .skip(1)
            .filter_map(|argument| argument.into_string().ok()),
    ));
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    let folder = {
        windows::init(cx);
        second_start::launch().folder().map(ToOwned::to_owned)
    };
    #[cfg(any(target_family = "wasm", target_os = "ios"))]
    let folder = None;
    windows::open(kept, Place::Last, folder, cx);
    cx.activate(true);
}

/// What outlives a window.
#[derive(Clone)]
struct Kept {
    storage: Rc<dyn Storage>,
    choices: Entity<Choices>,
    hosts: Entity<Hosts>,
    /// What the hosts told before. `None` if nothing can be kept.
    shelf: Option<Shelf>,
    /// The daemon that the app starts, if it has one.
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    local: Option<Entity<local_daemon::Local>>,
    /// Only a desktop has them.
    notices: Option<Entity<Notices>>,
    windows: Windows,
    /// A link that came before there was a window for it.
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    link: links::Waiting,
}

impl Kept {
    fn new(storage: Rc<dyn Storage>, choices: Entity<Choices>, cx: &mut App) -> Self {
        Self {
            hosts: cx.new(|_| Hosts::open(storage.clone())),
            shelf: None,
            #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
            local: None,
            storage,
            choices,
            notices: None,
            windows: Windows::default(),
            #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
            link: links::Waiting::default(),
        }
    }
}

impl Global for Kept {}

#[cfg(not(target_family = "wasm"))]
fn application() -> gpui::Application {
    gpui_platform::application()
}

/// The browser draws the characters that the app's font doesn't have, if GPUI lets it.
#[cfg(target_family = "wasm")]
fn application() -> gpui::Application {
    use gpui_platform_web::{CanvasFontFallback, WebBackendPreference, WebPlatform};

    gpui::Application::with_platform(std::rc::Rc::new(
        WebPlatform::new_with_backend_and_font_fallback(
            true,
            WebBackendPreference::Auto,
            CanvasFontFallback::EmojiAndCjk,
        ),
    ))
    .with_assets(corso_ui::font::PageFonts)
}

#[cfg(not(target_family = "wasm"))]
fn keyboard() -> Keyboard {
    Keyboard::NATIVE
}

/// The browser only tells what system it runs on.
#[cfg(target_family = "wasm")]
fn keyboard() -> Keyboard {
    let system = web_sys::window()
        .and_then(|window| window.navigator().user_agent().ok())
        .unwrap_or_default();
    let is_mac = ["Macintosh", "Mac OS", "iPhone", "iPad", "iPod"]
        .iter()
        .any(|name| system.contains(name));
    if is_mac {
        Keyboard::Mac
    } else {
        Keyboard::Other
    }
}

#[cfg(not(target_family = "wasm"))]
fn pointer() -> Pointer {
    Pointer::NATIVE
}

#[cfg(target_family = "wasm")]
fn pointer() -> Pointer {
    let has_mouse = web_sys::window()
        .and_then(|window| {
            window
                .match_media("(hover: hover) and (pointer: fine)")
                .ok()?
        })
        .is_some_and(|query| query.matches());
    if has_mouse {
        Pointer::Mouse
    } else {
        Pointer::Finger
    }
}

/// Keeps the clock and the battery readable. As in the original, they go with the system's colors.
#[cfg(target_os = "ios")]
fn status_bar(window: &mut gpui::Window) {
    use gpui::WindowAppearance::{Dark, VibrantDark};
    use gpui_platform_ios::{StatusBarContentStyle, ios::set_status_bar_style};

    let follow = |window: &mut gpui::Window| {
        set_status_bar_style(match window.appearance() {
            Dark | VibrantDark => StatusBarContentStyle::Light,
            _ => StatusBarContentStyle::Dark,
        });
    };
    follow(window);
    window
        .observe_window_appearance(move |window, _| follow(window))
        .detach();
}

/// Tells developers something. People who use the app only see it in the log and the report about
/// the app, so it says nothing that somebody wrote and no secret.
fn say(what: &str) {
    say_aside(what);
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    log::write(what);
}

/// What may hold parts of a message does not go into the log.
fn say_aside(what: &str) {
    #[cfg(not(target_family = "wasm"))]
    eprintln!("{what}");
    #[cfg(target_family = "wasm")]
    web_sys::console::log_1(&what.into());
}
