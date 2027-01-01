//! Whether the user is in the middle of writing with an input method, so that nothing disturbs it.

use gpui::{AnyWindowHandle, App, FocusHandle, Global, WeakFocusHandle, Window};

type StillDoes = Box<dyn Fn(&App) -> bool>;

/// Where an input method was used last in each window.
#[derive(Default)]
struct Composers(Vec<(AnyWindowHandle, WeakFocusHandle, StillDoes)>);

impl Global for Composers {}

/// An input method writes to what has this focus, for as long as `still_does` says so.
pub fn began(
    focus: &FocusHandle,
    still_does: impl Fn(&App) -> bool + 'static,
    window: &Window,
    cx: &mut App,
) {
    let own = window.window_handle();
    let all = &mut cx.default_global::<Composers>().0;
    // Those that are gone go with it.
    all.retain(|(window, focus, _)| *window != own && focus.upgrade().is_some());
    all.push((own, focus.downgrade(), Box::new(still_does)));
}

/// Whether the user writes with an input method in this window now, and has not finished.
pub fn is_composing(window: &Window, cx: &App) -> bool {
    let own = window.window_handle();
    let Some(Composers(all)) = cx.try_global() else {
        return false;
    };
    all.iter().any(|(window_of, focus, still_does)| {
        let focus = focus.upgrade().filter(|_| *window_of == own);
        focus.is_some_and(|focus| focus.is_focused(window)) && still_does(cx)
    })
}
