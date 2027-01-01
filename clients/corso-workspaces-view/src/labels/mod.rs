//! The labels of a workspace: how they look in its row, and the menu that chooses and makes them.

mod chips;
mod choosing;
mod managing;
mod new;

use corso_ui::color::Color;
use corso_ui::identity::{Identity, scheme_of_labels};
use corso_ui::theme::Theme;
use corso_workspaces::LabelColor;

pub(crate) use self::chips::chips;
pub(crate) use self::choosing::{Labelling, entry, opens_form};
pub use self::managing::{ManageLabels, ManageLabelsEvent};
pub(crate) use self::new::FormEvent;

pub(crate) const fn identity(color: LabelColor) -> Identity {
    match color {
        LabelColor::Violet => Identity::Violet,
        LabelColor::Sky => Identity::Sky,
        LabelColor::Emerald => Identity::Emerald,
        LabelColor::Orange => Identity::Orange,
        LabelColor::Pink => Identity::Pink,
        LabelColor::Indigo => Identity::Indigo,
        LabelColor::Teal => Identity::Teal,
        LabelColor::Red => Identity::Red,
        LabelColor::Amber => Identity::Amber,
        LabelColor::Blue => Identity::Blue,
    }
}

const fn color_of(identity: Identity) -> LabelColor {
    match identity {
        Identity::Violet => LabelColor::Violet,
        Identity::Sky => LabelColor::Sky,
        Identity::Emerald => LabelColor::Emerald,
        Identity::Orange => LabelColor::Orange,
        Identity::Pink => LabelColor::Pink,
        Identity::Indigo => LabelColor::Indigo,
        Identity::Teal => LabelColor::Teal,
        Identity::Red => LabelColor::Red,
        Identity::Amber => LabelColor::Amber,
        Identity::Blue => LabelColor::Blue,
    }
}

/// The color of a label in a text or a dot. It is as easy to read as the colors of states.
pub fn ink(color: LabelColor, theme: &Theme) -> Color {
    identity(color).ink(scheme_of_labels(theme))
}

/// Below a text in the same color.
fn ground(color: LabelColor, theme: &Theme) -> Color {
    identity(color).tint(scheme_of_labels(theme))
}
