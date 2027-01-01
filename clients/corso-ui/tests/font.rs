//! How high lines are in the font that the person chose, with the fonts of this machine.
//!
//! It has a `main` of its own, because macOS only gives its fonts to the first thread.

use std::sync::Arc;

use corso_ui::card::line;
use corso_ui::device::Device;
use corso_ui::font::{
    choose, code, family, forgotten_code, interface, line_height, lines, wanted_for_code,
};
use corso_ui::shell;
use corso_ui::theme::{ActiveTheme, FontSizes, Preference, set_font_sizes};
use gpui::prelude::*;
use gpui::{App, Context, HeadlessAppContext, Window, div, font, px, size};

struct Page;

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Letters that reach below their line would be cut off, because most texts show nothing beside it.
fn letters_fit(window: &Window, cx: &App) {
    let texts = cx.text_system();
    let interface = interface(cx);
    let font = texts.resolve_font(&font(interface.clone()));
    let sizes = cx.theme().font_sizes;
    let (base, small) = lines(window);
    for (size, line) in [
        (sizes.base, base),
        (sizes.sm, small),
        (sizes.base, line(sizes.base, window)),
        (sizes.xl4, line(sizes.xl4, window)),
    ] {
        let (above, below) = (texts.ascent(font, size), texts.descent(font, size).abs());
        // GPUI puts what is missing or left over on both sides.
        let beside = (line - above - below) / 2.;
        for letter in ['g', 'j', 'y', 'É'] {
            // Not every font has all of them.
            let Ok(drawn) = texts.typographic_bounds(font, size, letter) else {
                continue;
            };
            // Some fonts draw farther than they say, and a browser cuts that off too.
            let top = (drawn.origin.y + drawn.size.height).min(above);
            let bottom = drawn.origin.y.max(-below);
            let is_cut = top > above + beside + px(0.5) || -bottom > below + beside + px(0.5);
            assert!(
                !is_cut,
                "{interface} at {size}: {letter} is cut off in {line}, {drawn:?}"
            );
        }
    }
}

fn main() {
    let fonts = gpui_platform::current_platform(true).text_system();
    let mut app = HeadlessAppContext::with_platform(fonts, Arc::new(()), || Ok(None));
    app.update(|cx| shell::init(Preference::Auto, Device::forgetful(), cx));
    let window = app
        .open_window(size(px(400.), px(300.)), |_, cx| cx.new(|_| Page))
        .expect("a window that is never shown");
    app.update_window(window.into(), |_, window, cx| {
        for family in cx.text_system().all_font_names() {
            choose(std::slice::from_ref(&family), &[], cx);
            let texts = cx.text_system();
            let font = texts.resolve_font(&font(interface(cx)));
            let letters = texts.ascent(font, px(200.)) + texts.descent(font, px(200.)).abs();
            let off = line_height(px(200.), window) - letters;
            assert!(off.abs() <= px(1.), "{family} is off by {off}");
            letters_fit(window, cx);
        }
        for size in [14, 20, 12] {
            set_font_sizes(FontSizes::new(size, 15, 12), cx);
            choose(&[family().into()], &[], cx);
            letters_fit(window, cx);
        }
        assert_ne!(interface(cx), code(cx));
        assert_eq!(forgotten_code(cx), interface(cx), "as on Paseo's desktop");
        // Terminals have a list of their own, and only leave it for what the user wants.
        assert!(wanted_for_code(cx).is_empty());
        let (before, wanted) = (code(cx), ["missing".to_owned()]);
        choose(&[], &wanted, cx);
        assert_eq!(wanted_for_code(cx), wanted);
        assert_eq!(code(cx), before);
    })
    .expect("the window is open");
}
