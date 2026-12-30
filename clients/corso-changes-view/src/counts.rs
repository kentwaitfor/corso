//! How much changed.

use corso_content::diff::{Change, compact};
use corso_ui::font::line_height;
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::names::{Name, Named};
use corso_ui::theme::{Theme, icon};
use corso_ui::tight::tight;
use gpui::prelude::*;
use gpui::{Div, Stateful, Window, div, px};

pub fn counts(
    name: Name,
    (additions, deletions): (u64, u64),
    window: &Window,
    theme: &Theme,
) -> Stateful<Div> {
    let size = theme.font_sizes.sm;
    let count = |sign: char, count, color| {
        div()
            .text_color(color)
            .child(tight(format!("{sign}{}", compact(count))))
    };
    let signals = &theme.colors.signals;
    div()
        .named(name)
        .flex_none()
        .h(px(20.))
        .flex()
        .items_center()
        .gap_1()
        .text_size(size)
        .line_height(line_height(size, window))
        .child(count('+', additions, signals.status_success))
        .child(count('-', deletions, signals.status_danger))
}

pub fn change_icon(change: Change, sizing: Sizing, theme: &Theme) -> impl IntoElement {
    let signals = &theme.colors.signals;
    let (drawing, color) = match change {
        Change::Added => (Icon::SquarePlus, signals.status_success),
        Change::Deleted => (Icon::SquareMinus, signals.status_danger),
        Change::Modified => (Icon::SquareDot, signals.status_warning),
    };
    drawing.draw(icon::SM, sizing).text_color(color)
}
