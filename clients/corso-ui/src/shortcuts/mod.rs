//! The keyboard shortcuts of the app, as the interface needs them.

mod dialog;
mod hint;
mod keys;
mod numbers;
mod pressed;
mod store;

use corso_shortcuts::{Platform, Press};
use gpui::prelude::*;
use gpui::{App, Div, Global, Modifiers, Pixels, Window, div};

use crate::card::line;
use crate::pointer::Pointer;
use crate::shortcut::{Keyboard, badge};
use crate::theme::ActiveTheme;

pub use dialog::{CONTENT, DIALOG, SEARCH, ShortcutsDialog, row_name};
pub use hint::{KeyHint, written};
pub use keys::{
    Answers, COMMAND_CENTER, MESSAGE_INPUT, Own, TERMINAL, TEXT_FIELD, WEB_PAGE, answer, find_own,
    run, run_unused, unless_held,
};
pub(crate) use keys::{hear_key, hold, lose_keys};
pub use numbers::{NUMBERS_DELAY, Numbers, holds};
pub use pressed::pressed;
pub use store::{Recording, ShortcutStore};

struct Runs(Platform);

impl Global for Runs {}

/// Where the app runs, and what the person changed. It needs the keyboard and the storage of the app.
pub(crate) fn init(cx: &mut App) {
    cx.set_global(Runs(Platform {
        is_mac: Keyboard::of(cx) == Keyboard::Mac,
        is_desktop: cfg!(not(target_family = "wasm")),
    }));
    cx.set_global(WasSeen(false));
    store::init(cx);
    numbers::init(cx);
    keys::init(cx);
}

/// What the app runs on. Only a browser has shortcuts of its own that are in the way.
pub fn platform(cx: &App) -> Platform {
    cx.global::<Runs>().0
}

/// Goes on as if the app ran somewhere else.
#[cfg(feature = "driver")]
pub fn pretend(platform: Platform, cx: &mut App) {
    cx.set_global(Runs(platform));
}

/// Whether somebody held a modifier here, which a keyboard on the screen has no use for.
struct WasSeen(bool);

impl Global for WasSeen {}

/// Whether there is a keyboard that shortcuts are for. As Paseo does, this guesses it from what people point with, and
/// learns it from the first key with a modifier.
pub fn has_keyboard(cx: &App) -> bool {
    !Pointer::of(cx).is_finger() || cx.global::<WasSeen>().0
}

/// A phone can lose its keyboard again, so there it only counts what people point with.
fn notice(held: Modifiers, cx: &mut App) {
    let is_known = has_keyboard(cx) || cfg!(target_os = "ios");
    if !is_known && (held.control || held.alt || held.shift || held.platform) {
        cx.set_global(WasSeen(true));
        cx.refresh_windows();
    }
}

/// Modifiers without another key.
pub fn held(modifiers: Modifiers) -> Press {
    Press {
        ctrl: modifiers.control,
        alt: modifiers.alt,
        shift: modifiers.shift,
        meta: modifiers.platform,
        ..Press::default()
    }
}

/// Keys after each other, each in a frame of its own. They are written already.
pub fn draw_keys(keys: Vec<String>, window: &Window, cx: &App) -> Div {
    let line = line(cx.theme().font_sizes.sm, window);
    in_frames(keys, line, cx)
}

fn in_frames(keys: Vec<String>, line: Pixels, cx: &App) -> Div {
    let badges = keys.into_iter();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(badges.map(|keys| badge(keys, line, cx.theme())))
}
