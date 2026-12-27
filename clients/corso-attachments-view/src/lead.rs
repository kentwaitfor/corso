//! What is before the title of an attachment: an icon, or the picture itself.

use corso_attachments::Glyph;
use corso_ui::content::{Picture, thumbnail};
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::loader::spinner_of;
use corso_ui::theme::{ActiveTheme, icon};
use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, div, px};

use crate::names::SPINNER;

/// What an attachment has there.
#[derive(Clone)]
pub(crate) enum Face {
    Glyph(Glyph),
    Picture(Picture),
    Loading,
}

const fn drawing(glyph: Glyph) -> Icon {
    match glyph {
        Glyph::File => Icon::FileText,
        Glyph::ChangeRequest => Icon::GitPullRequest,
        Glyph::Issue => Icon::CircleDot,
        Glyph::Review => Icon::MessageSquareCode,
        Glyph::Page => Icon::MousePointer,
    }
}

const SPINNER_SIZE: Pixels = px(18.);

/// In a square of this size.
pub(crate) fn draw(
    face: &Face,
    size: Pixels,
    radius: Pixels,
    sizing: Sizing,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let square = div().flex_none().size(size);
    match face {
        Face::Glyph(glyph) => square
            .flex()
            .items_center()
            .justify_center()
            .child(
                drawing(*glyph)
                    .draw(icon::SM, sizing)
                    .text_color(colors.foreground_muted),
            )
            .into_any_element(),
        Face::Loading => square
            .flex()
            .items_center()
            .justify_center()
            .child(spinner_of(SPINNER, SPINNER_SIZE, colors.foreground_muted))
            .into_any_element(),
        Face::Picture(Picture::Ready(bitmap)) => square
            .child(thumbnail(bitmap.clone(), size, radius))
            .into_any_element(),
        Face::Picture(_) => square
            .rounded(radius)
            .bg(colors.surface2)
            .into_any_element(),
    }
}
