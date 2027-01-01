//! The ten colors by which people tell apart what is theirs, such as labels and the profiles of the browser.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Pixels, Role, Toggled, Window, div, px};

use crate::color::Color;
use crate::control::{Control, Ring};
use crate::icon::Icon;
use crate::layout::Sizing;
use crate::names::{Name, Named};
use crate::theme::{Scheme, Theme, radius};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    Violet,
    Sky,
    Emerald,
    Orange,
    Pink,
    Indigo,
    Teal,
    Red,
    Amber,
    Blue,
}

impl Identity {
    /// In the order of Paseo's rows of colors.
    pub const ALL: [Self; 10] = [
        Self::Violet,
        Self::Sky,
        Self::Emerald,
        Self::Orange,
        Self::Pink,
        Self::Indigo,
        Self::Teal,
        Self::Red,
        Self::Amber,
        Self::Blue,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Violet => "Violet",
            Self::Sky => "Sky",
            Self::Emerald => "Emerald",
            Self::Orange => "Orange",
            Self::Pink => "Pink",
            Self::Indigo => "Indigo",
            Self::Teal => "Teal",
            Self::Red => "Red",
            Self::Amber => "Amber",
            Self::Blue => "Blue",
        }
    }

    /// In a text, an icon or a dot. It is as easy to read as the colors of states.
    pub const fn ink(self, scheme: Scheme) -> Color {
        let (light, dark) = match self {
            Self::Violet => (0x6d49b5, 0xa392d5),
            Self::Sky => (0x3d6985, 0x6aa6ce),
            Self::Emerald => (0x3e6e5d, 0x6cae96),
            Self::Orange => (0x845838, 0xcc8f64),
            Self::Pink => (0x974168, 0xd87da3),
            Self::Indigo => (0x5251c2, 0x9299d5),
            Self::Teal => (0x3e6d6c, 0x6cacab),
            Self::Red => (0x9c4243, 0xd88381),
            Self::Amber => (0x716239, 0xb29d64),
            Self::Blue => (0x39649e, 0x7ba1d5),
        };
        Color::hex(match scheme {
            Scheme::Light => light,
            Scheme::Dark => dark,
        })
    }

    /// Below something in the same color.
    pub fn tint(self, scheme: Scheme) -> Color {
        let alpha: u8 = match scheme {
            Scheme::Light => 0x1f,
            Scheme::Dark => 0x29,
        };
        self.ink(scheme).alpha(f32::from(alpha) / 255.)
    }
}

/// The colors for a dark theme are there in Paseo's light one too where a label shows its color, except in its phone
/// app. A style of its web app does not know the theme, and the app for the desktop is the web app.
pub const fn scheme_of_labels(theme: &Theme) -> Scheme {
    match cfg!(target_os = "ios") {
        true => theme.scheme,
        false => Scheme::Dark,
    }
}

/// A small icon in a disc of its color, or in a gray one.
pub fn badge(icon: Icon, identity: Option<Identity>, sizing: Sizing, theme: &Theme) -> Div {
    badge_of((px(20.), px(12.)), icon, identity, sizing, theme)
}

/// The same, as large as in the settings.
pub fn large_badge(icon: Icon, identity: Option<Identity>, sizing: Sizing, theme: &Theme) -> Div {
    badge_of((px(24.), px(14.)), icon, identity, sizing, theme)
}

fn badge_of(
    (size, glyph): (Pixels, Pixels),
    icon: Icon,
    identity: Option<Identity>,
    sizing: Sizing,
    theme: &Theme,
) -> Div {
    let (ground, ink) = match identity {
        Some(identity) => (identity.tint(theme.scheme), identity.ink(theme.scheme)),
        None => (
            theme.colors.interaction_highlight,
            theme.colors.foreground_muted,
        ),
    };
    div()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::FULL)
        .bg(ground)
        .child(icon.draw(glyph, sizing).text_color(ink))
}

pub type Choose = Rc<dyn Fn(Identity, &mut Window, &mut App)>;

/// Paseo gives the same names to the colors for a label and for a profile.
pub fn swatch_name(identity: Identity) -> Name {
    Name::of("workspace-label-swatch", identity.label().to_lowercase())
}

/// All of them in a row, to choose one.
pub fn swatches(
    name: Name,
    chosen: Identity,
    is_disabled: bool,
    choose: &Choose,
    sizing: Sizing,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let swatch = |identity: Identity| {
        let (name, choose) = (swatch_name(identity), choose.clone());
        let is_chosen = identity == chosen;
        let swatch = div()
            .size_full()
            .rounded(radius::FULL)
            .bg(identity.ink(scheme_of_labels(theme)))
            .when(is_chosen, |swatch| {
                swatch.border_2().border_color(theme.colors.foreground)
            });
        // A finger can also press beside it, where the next one is not.
        let around = match sizing {
            Sizing::Touch => px(6.),
            Sizing::Pointer => px(0.),
        };
        let button = div()
            .named(name.clone())
            .role(Role::RadioButton)
            .aria_label(identity.label())
            .aria_toggled(match is_chosen {
                true => Toggled::True,
                false => Toggled::False,
            })
            .flex_none()
            .size(px(20.) + around * 2.)
            .m(-around)
            .p(around)
            .child(swatch);
        Control::new(name, button, Ring::Around(px(10.)))
            .inert(is_disabled)
            .on_click(Box::new(move |_, window, cx| choose(identity, window, cx)))
    };
    let row: Div = div().flex().flex_wrap().items_center().gap_3();
    row.named(name).children(Identity::ALL.map(swatch))
}
