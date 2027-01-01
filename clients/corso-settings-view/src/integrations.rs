//! The command `corso`, which a person can have in every terminal of this computer.

use std::rc::Rc;

use corso_ui::card::{Beside, Room, row, rows, section_with};
use corso_ui::control::Press;
use corso_ui::layout::Sizing;
use corso_ui::names::{Name, Named};
use corso_ui::switch::switch;
use corso_ui::theme::ActiveTheme;
use corso_ui::toast::{self, Toast};
use gpui::prelude::*;
use gpui::{App, Context, Div, Stateful, Task, Window, div};

use crate::heading::link_saying;
use crate::names;

const PAGE: &str = "https://paseo.sh/docs/cli";

/// Reaches the command on this computer. All of it ends with whether a command of that name is
/// there now, whoever put it there.
pub trait CommandLine {
    fn look(&self, cx: &App) -> Task<Result<bool, String>>;

    /// Takes the place of another command of that name.
    fn install(&self, cx: &App) -> Task<Result<bool, String>>;

    /// Leaves one alone that this app did not install.
    fn uninstall(&self, cx: &App) -> Task<Result<bool, String>>;
}

/// Installs the command or removes it, and tells the person what went wrong. Ends with what is
/// there then, or with nothing if it failed.
pub fn turn_command(command: &dyn CommandLine, is_wanted: bool, cx: &App) -> Task<Option<bool>> {
    let changed = if is_wanted {
        command.install(cx)
    } else {
        command.uninstall(cx)
    };
    cx.spawn(async move |cx| {
        let changed = changed.await;
        cx.update(|cx| match changed {
            Ok(is_there) => {
                if is_there && !is_wanted {
                    let kept = "Kept a corso command that Corso didn't install. Remove it yourself to uninstall it.";
                    toast::show(Toast::new(kept), cx);
                }
                Some(is_there)
            }
            Err(_) => {
                let problem = if is_wanted {
                    "Unable to install the Corso CLI."
                } else {
                    "Unable to uninstall the Corso CLI."
                };
                toast::show(Toast::error(problem), cx);
                None
            }
        })
    })
}

/// The row with its switch. Without `turn` nobody can change it now.
pub fn command_row(
    name: Name,
    is_on: bool,
    turn: Option<Press>,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let control = switch(
        name,
        "Install the Corso CLI",
        is_on,
        turn,
        sizing,
        window,
        cx,
    );
    let hint = "Control and script agents from your terminal";
    row(
        ("Command line".into(), Some(hint.into())),
        (control.into_any_element(), Room::Own),
        sizing,
        cx.theme(),
        window,
    )
}

/// The part of the settings with it.
pub(crate) struct Integrations {
    command: Option<Rc<dyn CommandLine>>,
    is_installed: Option<bool>,
    looking: Option<Task<()>>,
    is_working: bool,
    sizing: Sizing,
}

impl Integrations {
    pub(crate) const fn new() -> Self {
        Self {
            command: None,
            is_installed: None,
            looking: None,
            is_working: false,
            sizing: Sizing::Pointer,
        }
    }

    pub(crate) fn set_command(&mut self, command: Rc<dyn CommandLine>, cx: &mut Context<Self>) {
        self.command = Some(command);
        self.look(cx);
        cx.notify();
    }

    pub(crate) const fn fit(&mut self, sizing: Sizing) {
        self.sizing = sizing;
    }

    /// Finds out whether the command is there. What was known last stays until then.
    pub(crate) fn look(&mut self, cx: &mut Context<Self>) {
        let Some(command) = &self.command else { return };
        let found = command.look(cx);
        self.looking = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.looking = None;
                match found {
                    Ok(is_there) => this.is_installed = Some(is_there),
                    Err(_) => {
                        toast::show(Toast::error("Unable to check CLI install status."), cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn turn(&mut self, is_wanted: bool, cx: &mut Context<Self>) {
        let Some(command) = &self.command else { return };
        let turned = turn_command(command.as_ref(), is_wanted, cx);
        // What a look finds may be from before.
        self.looking = None;
        self.is_working = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let turned = turned.await;
            let _ = this.update(cx, |this, cx| {
                this.is_working = false;
                this.is_installed = turned.or(this.is_installed);
                cx.notify();
            });
        })
        .detach();
    }

    fn section(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_on = self.is_installed == Some(true);
        let may_turn = self.is_installed.is_some() && !self.is_working;
        let turn = cx.listener(move |this, _, _, cx| this.turn(!is_on, cx));
        let turn = may_turn.then(|| Box::new(turn) as _);
        let row = command_row(names::COMMAND_LINE, is_on, turn, self.sizing, window, cx);
        let texts = ("CLI docs", "Open CLI documentation");
        let beside = Beside {
            end: Some(link_saying(names::CLI_DOCS, texts, PAGE, None, window, cx)),
            ..Beside::default()
        };
        let theme = cx.theme();
        section_with("Integrations", beside, rows([row], theme), theme, window)
            .named(names::INTEGRATIONS)
    }
}

impl Render for Integrations {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self.command.is_some().then(|| self.section(window, cx));
        div().children(section)
    }
}
