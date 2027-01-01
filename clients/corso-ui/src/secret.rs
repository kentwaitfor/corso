//! A field for a password, with an eye that shows what is in it.

use gpui::prelude::*;
use gpui::{App, Entity, MouseButton, Role, Window, div, px};

use crate::control::{Control, Press, Ring};
use crate::form::{self, State};
use crate::icon::Icon;
use crate::layout::Sizing;
use crate::names::{Name, Named};
use crate::text_field::{Kind, TextField};
use crate::theme::{ActiveTheme, icon, radius};

/// What a field for a password is made with.
pub const HIDDEN: Kind = Kind::Secret { is_revealed: false };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Usual,
    /// Lower than usual under a mouse. For a finger it is the same.
    Small,
}

pub struct Secret {
    pub field: Entity<TextField>,
    is_revealed: bool,
}

impl Secret {
    /// `field` is a [`HIDDEN`] one.
    pub const fn new(field: Entity<TextField>) -> Self {
        Self {
            field,
            is_revealed: false,
        }
    }

    /// Only the user reveals and hides it.
    pub fn turn(&mut self, cx: &mut App) {
        self.is_revealed = !self.is_revealed;
        let kind = Kind::Secret {
            is_revealed: self.is_revealed,
        };
        self.field.update(cx, |field, cx| field.set_kind(kind, cx));
    }

    /// `name` is the one of the field.
    pub fn draw(
        &self,
        (name, eye): (Name, Name),
        on_eye: Press,
        state: State,
        (sizing, size): (Sizing, Size),
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let is_disabled = state == State::Disabled;
        let highlight = theme.colors.interaction_highlight;
        let is_small = size == Size::Small && sizing == Sizing::Pointer;
        // The eye, how far it goes beyond the line of text, and the room after it.
        let (size, beyond, edge, drawing) = match sizing {
            Sizing::Pointer if is_small => (px(20.), px(1.5), px(6.), icon::XS),
            Sizing::Pointer => (px(24.), px(2.), px(8.), icon::SM),
            // It is as high as the field with its line.
            Sizing::Touch => (px(44.), px(2.), px(0.), icon::SM),
        };
        let (glyph, label) = if self.is_revealed {
            (Icon::EyeOff, "Hide password")
        } else {
            (Icon::Eye, "Show password")
        };
        let button = div()
            .named(eye.clone())
            .role(Role::Button)
            .aria_label(label)
            .size(size)
            .flex_none()
            .my(-beyond)
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::MD)
            .when(!is_disabled, |button| {
                button
                    .hover(move |style| style.bg(highlight))
                    .active(move |style| style.bg(highlight))
            })
            // The field would take the focus back.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                glyph
                    .draw(drawing, sizing)
                    .text_color(theme.colors.foreground_muted),
            );
        let mut eye = Control::new(eye, button, Ring::Around(radius::MD));
        if !is_disabled {
            eye = eye.on_click(on_eye);
        }
        let frame = Name::of(name.as_str(), "container");
        let field = if is_small {
            form::small_field
        } else {
            form::field
        };
        field(frame, &self.field, state, sizing, window, cx)
            .gap_2()
            .pr(edge)
            .child(eye)
    }
}
