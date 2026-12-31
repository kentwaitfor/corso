use gpui::prelude::*;
use gpui::{App, Div, Entity, Focusable, MouseButton, Window, div, px};

use crate::layout::Sizing;
use crate::text_field::TextField;
use crate::theme::{ActiveTheme, radius};

/// What is around a field to write in, for an [`Entry::Content`](super::Entry::Content).
pub fn field_frame(field: &Entity<TextField>, sizing: Sizing, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let is_focused = field.focus_handle(cx).is_focused(window);
    let own = field.clone();
    div()
        .min_h(match sizing {
            Sizing::Pointer => px(28.),
            Sizing::Touch => px(44.),
        })
        .mx_1()
        .px_2()
        .py_1()
        .flex()
        .items_center()
        .rounded(radius::MD)
        .border_1()
        .border_color(match is_focused {
            true => theme.colors.border_focus,
            false => theme.colors.border_accent,
        })
        .bg(theme.colors.surface2)
        .text_size(theme.font_sizes.sm)
        .line_height(px(18.))
        .text_color(theme.colors.foreground)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            // The field itself puts the caret where the mouse is.
            if !own.focus_handle(cx).is_focused(window) {
                own.focus_handle(cx).focus(window, cx);
            }
        })
        .child(div().flex_1().min_w_0().child(field.clone()))
}
