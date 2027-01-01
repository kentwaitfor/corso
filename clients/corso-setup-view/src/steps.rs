//! What is on each step.

use std::collections::HashMap;

use corso_setup::Step;
use corso_ui::card::{Room, line, row, row_with, rows};
use corso_ui::color::Color;
use corso_ui::content::Picture;
use corso_ui::control::{Control, Press};
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::names::Named;
use corso_ui::project_tile::{initial, project_tile};
use corso_ui::switch::switch;
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, icon};
use gpui::prelude::*;
use gpui::{App, Div, FontWeight, SharedString, Window, div, px};

use crate::names;

/// The icons that the daemon found in folders.
pub(crate) type Icons = HashMap<String, Picture>;

/// It stays the same in every theme.
const ADDED: Color = Color::hex(0x4ade80);

/// The title of a step and what it is about.
pub(crate) fn heading(step: Step, window: &Window, cx: &App) -> Div {
    let (title, description) = match step {
        Step::Appearance => ("Welcome to Corso", "Let's start by picking a look"),
        Step::Providers => (
            "Your providers",
            "Corso runs the agent CLIs already on this computer",
        ),
        Step::Projects => (
            "Add your projects",
            "Where do you want your agents to work on",
        ),
        Step::Orchestration => (
            "Let agents use Corso",
            "Let your agents create workspaces and talk to other agents",
        ),
        Step::Phone => (
            "Take your agents with you",
            "The fully featured native mobile app allows you to control any Corso computer from \
             your phone",
        ),
    };
    let theme = cx.theme();
    let (large, base) = (theme.font_sizes.xl, theme.font_sizes.base);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .named(names::TITLE)
                .text_size(large)
                .line_height(line(large, window))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.colors.foreground)
                .child(title),
        )
        .child(
            div()
                .named(names::DESCRIPTION)
                .text_size(base)
                .line_height(base * 1.5)
                .text_color(theme.colors.foreground_muted)
                .child(description),
        )
}

pub(crate) fn add_project(sizing: Sizing, window: &Window, cx: &App) -> Control {
    TextButton::new(names::ADD_PROJECT, "Add project", Look::Outlined)
        .icon(Icon::FolderPlus)
        .draw(sizing, window, cx)
}

/// The icon of a folder, which may not be a project yet.
pub(crate) fn folder_icon(
    root: &str,
    name: &str,
    icons: &Icons,
    window: &Window,
) -> impl IntoElement + use<> {
    // Below Paseo's smallest size.
    project_tile(root, initial(name).or(Some("?".into())), icon::MD)
        .showing(icons.get(root).cloned())
        .text_size(px(10.))
        .line_height(line(px(10.), window))
        .font_weight(FontWeight::SEMIBOLD)
}

/// The folders that the daemon has as projects.
pub(crate) fn added(
    roots: &[SharedString],
    icons: &Icons,
    sizing: Sizing,
    window: &Window,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let small = theme.font_sizes.sm;
    let rows_of = roots.iter().map(|root| {
        let name = last_part(root);
        let tile = folder_icon(root, name, icons, window);
        let badge = div()
            .flex()
            .items_center()
            .gap_1()
            .text_size(small)
            .line_height(line(small, window))
            .text_color(theme.colors.foreground_muted)
            .child(Icon::Check.draw(px(14.), sizing).text_color(ADDED))
            .child("Added");
        let texts = (name.to_owned().into(), Some(root.clone()));
        let badge = (badge.into_any_element(), Room::Own);
        row_with(
            Some(tile.into_any_element()),
            texts,
            badge,
            sizing,
            theme,
            window,
        )
    });
    rows(rows_of, theme)
}

/// Without `turn` nobody can change it now.
pub(crate) fn tools_row(
    is_on: bool,
    turn: Option<Press>,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let own = switch(
        names::TOOLS,
        "Enable tools",
        is_on,
        turn,
        sizing,
        window,
        cx,
    );
    let texts = (
        "Enable tools".into(),
        Some("Let Corso and plugins give tools to agents.".into()),
    );
    let own = (own.into_any_element(), Room::Own);
    row(texts, own, sizing, cx.theme(), window)
}

fn last_part(path: &str) -> &str {
    let mut parts = path.rsplit(['/', '\\']);
    parts.find(|part| !part.is_empty()).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_called_like_its_folder() {
        for (path, name) in [
            ("/work/shop", "shop"),
            ("/work/shop/", "shop"),
            (r"C:\work\shop", "shop"),
            ("shop", "shop"),
            ("/", "/"),
        ] {
            assert_eq!(last_part(path), name, "{path}");
        }
    }
}
