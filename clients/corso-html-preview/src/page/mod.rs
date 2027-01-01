//! What draws the page.

use std::rc::Rc;

use gpui::{AnyElement, App, Global, Window};

use crate::document::Document;

#[cfg(target_family = "wasm")]
mod browser;
#[cfg(target_os = "ios")]
mod dialogs;
#[cfg(target_os = "ios")]
mod phone;
#[cfg(target_os = "ios")]
mod web_kit;
#[cfg(target_os = "ios")]
mod web_view;

/// The part of a system that draws web pages. It goes away when it is dropped.
pub trait Page {
    /// Starts anew with a document.
    fn load(&self, document: &Document, cx: &mut App);

    /// Shows it where this is, and fills the parent.
    fn element(self: Rc<Self>) -> AnyElement;
}

/// Makes a page that belongs to a window, or none if that is not possible now.
pub type Draw = Box<dyn Fn(&mut Window, &mut App) -> Option<Rc<dyn Page>>>;

struct Drawing(Rc<Draw>);

impl Global for Drawing {}

/// For systems without web pages of their own: the app draws them in this way.
pub fn draw_with(draw: Draw, cx: &mut App) {
    cx.set_global(Drawing(Rc::new(draw)));
}

/// `None` if there is none here. The page belongs to this window.
pub(crate) fn of_this_system(window: &mut Window, cx: &mut App) -> Option<Rc<dyn Page>> {
    let draw = cx.try_global::<Drawing>().map(|given| given.0.clone());
    if let Some(draw) = draw {
        return draw(window, cx);
    }
    #[cfg(target_family = "wasm")]
    return Some(Rc::new(browser::Frame::new()?));
    #[cfg(target_os = "ios")]
    return Some(Rc::new(phone::Phone::new(window)?));
    #[cfg(not(any(target_family = "wasm", target_os = "ios")))]
    None
}
