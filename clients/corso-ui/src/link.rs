//! A link to a page outside the app: pale words and an arrow that points away.

use gpui::prelude::*;
use gpui::{App, Role, SharedString, Window, div};

use crate::card::line;
use crate::control::{Control, Ring};
use crate::icon::Icon;
use crate::layout::Sizing;
use crate::names::{Name, Named};
use crate::theme::{ActiveTheme, icon, radius};

const HOVERED: &str = "outside-link";

/// `spoken` is what a screen reader says for it.
pub fn outside(
    name: Name,
    (label, spoken): (&'static str, &'static str),
    page: impl Into<SharedString>,
    window: &Window,
    cx: &App,
) -> Control {
    let page = page.into();
    let theme = cx.theme();
    let size = theme.font_sizes.sm;
    let (muted, foreground) = (theme.colors.foreground_muted, theme.colors.foreground);
    let arrow = Icon::ArrowUpRight
        .draw(icon::XS, Sizing::Pointer)
        .text_color(muted)
        .group_hover(HOVERED, move |icon| icon.text_color(foreground));
    let link = div()
        .named(name.clone())
        .group(HOVERED)
        .role(Role::Link)
        .aria_label(spoken)
        .flex()
        .items_center()
        .gap_1()
        .text_size(size)
        .line_height(line(size, window))
        .text_color(muted)
        .hover(move |link| link.text_color(foreground))
        .child(label)
        .child(arrow);
    Control::new(name, link, Ring::Around(radius::BASE))
        .on_click(Box::new(move |_, _, cx| cx.open_url(&page)))
}
