//! The ways for another device to get to the daemon.

use corso_ui::card::{Beside, Density, Detail, buttons, detail_row, section_with};
use corso_ui::control::Press;
use corso_ui::layout::Sizing;
use corso_ui::link::outside;
use corso_ui::theme::ActiveTheme;
use gpui::prelude::*;
use gpui::{App, Div, Window};

use crate::names;

pub(crate) const DOCS: &str = "https://paseo.sh/docs/connectivity";

pub(crate) fn ways(relay: Press, sizing: Sizing, window: &Window, cx: &App) -> Div {
    let texts = ("Docs", "Open connectivity documentation");
    let docs = outside(names::WAYS_DOCS, texts, DOCS, window, cx).mr_1();
    let theme = cx.theme();
    let detail = Detail {
        label: "Relay".into(),
        hint: Some("No setup, end-to-end encrypted, scan a QR code".into()),
        ..Detail::default()
    };
    let density = Density::Page(sizing);
    let relay = detail_row(names::RELAY, detail, Some(relay), density, theme, window);
    let beside = Beside {
        end: Some(docs.into_any_element()),
        ..Beside::default()
    };
    let card = buttons(vec![relay], theme);
    section_with("Ways to connect", beside, card, theme, window)
}
