//! The folders that the user already ran agents in, each with a switch.

use corso_setup::{Offer, Suggestion, Suggestions};
use corso_ui::ago::ago;
use corso_ui::card::{Room, Texts, line, row_with, rows};
use corso_ui::control::Press;
use corso_ui::layout::Sizing;
use corso_ui::loader::pulsing;
use corso_ui::names::{Name, Named};
use corso_ui::switch::switch;
use corso_ui::theme::{ActiveTheme, icon, radius};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Role, SharedString, Window, div, px, relative};
use jiff::Zoned;

use crate::names;
use crate::steps::{Icons, folder_icon};

/// Rows in place of the first suggestions, and of those after others.
const FIRST: usize = 3;
const MORE: usize = 1;

/// `turn` changes the switch of a folder.
pub(crate) fn suggested(
    suggestions: &Suggestions,
    icons: &Icons,
    turn: impl Fn(String) -> Press,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let offers = suggestions.offers();
    let is_reading = suggestions.is_reading();
    if offers.is_empty() && !is_reading {
        let small = cx.theme().font_sizes.sm;
        return div()
            .named(names::NO_SUGGESTIONS)
            .text_size(small)
            .line_height(line(small, window))
            .text_color(cx.theme().colors.foreground_muted)
            .child("No recent projects found")
            .into_any_element();
    }
    let now = Zoned::now();
    let waiting = match (is_reading, offers.is_empty()) {
        (false, _) => 0,
        (true, true) => FIRST,
        (true, false) => MORE,
    };
    let mut all: Vec<AnyElement> = vec![];
    for offer in offers {
        let turn = (!suggestions.is_adding()).then(|| turn(offer.suggestion.root.clone()));
        let row = suggestion(offer, icons, turn, &now, sizing, window, cx);
        all.push(row.into_any_element());
    }
    all.extend((0..waiting).map(|at| skeleton(at, sizing, cx).into_any_element()));
    rows(all, cx.theme())
        .named(names::SUGGESTIONS)
        .when(is_reading, |rows| {
            rows.aria_label("Looking for folders you've worked in")
        })
        .into_any_element()
}

fn suggestion(
    offer: Offer,
    icons: &Icons,
    turn: Option<Press>,
    now: &Zoned,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let Offer {
        suggestion,
        is_checked,
        failure,
    } = offer;
    let name = names::suggestion(&suggestion.root);
    let title: SharedString = suggestion.name.clone().into();
    let own = switch(name, title.clone(), is_checked, turn, sizing, window, cx);
    let theme = cx.theme();
    let colors = &theme.colors;
    let small = theme.font_sizes.sm;
    let below = |text: SharedString| {
        let text = div().child(text);
        text.mt_1()
            .text_size(small)
            .line_height(line(small, window))
    };
    let failure = failure.map(|why| {
        let why = why.unwrap_or_else(|| "Couldn't add this folder".into());
        below(why.into())
            .id("failure")
            .role(Role::Alert)
            .text_color(colors.signals.status_danger)
    });
    let last_used = last_used(&suggestion, now);
    let root: SharedString = suggestion.root.clone().into();
    let note = div()
        .child(below(root).truncate().text_color(colors.foreground_muted))
        .child(
            below(last_used)
                .truncate()
                .text_color(colors.foreground_extra_muted),
        )
        .children(failure);
    let texts = Texts {
        title: Some(title),
        note: Some(note.into_any_element()),
        ..Texts::default()
    };
    let tile = folder_icon(&suggestion.root, &suggestion.name, icons, window);
    let own = (own.into_any_element(), Room::Own);
    row_with(
        Some(tile.into_any_element()),
        texts,
        own,
        sizing,
        theme,
        window,
    )
}

fn last_used(suggestion: &Suggestion, now: &Zoned) -> SharedString {
    let time = suggestion.used_at().map(|used| ago(used, now).0);
    format!("Last used {}", time.unwrap_or_default()).into()
}

/// In the shape of a suggestion: the icon and the name, the folder and its last use, the switch.
fn skeleton(at: usize, sizing: Sizing, cx: &App) -> impl IntoElement + use<> {
    let color = cx.theme().colors.surface2;
    let shape = |part, width, height, corner| {
        let shape = div().w(px(width)).h(px(height)).max_w(relative(1.));
        let name = Name::of(names::READING.as_str(), format!("{at}-{part}"));
        pulsing(name, shape.flex_none().rounded(corner).bg(color))
    };
    let least = match sizing {
        Sizing::Pointer => px(52.),
        Sizing::Touch => px(58.),
    };
    let title = div()
        .flex()
        .items_center()
        .gap_2()
        .child(shape("icon", 16., 16., (icon::MD / 4.).round()))
        .child(shape("title", 120., 12., radius::SM));
    let below = div()
        .ml_6()
        .mt_2()
        .flex()
        .flex_col()
        .gap_2()
        .child(shape("folder", 220., 10., radius::SM))
        .child(shape("time", 90., 10., radius::SM));
    div()
        .named(Name::of(names::READING.as_str(), at))
        .p_4()
        .min_h(least)
        .flex()
        .items_center()
        .justify_between()
        .child(div().flex_1().min_w_0().mr_3().child(title).child(below))
        .child(shape("switch", 34., 20., radius::FULL))
}
