//! The sheet that makes a profile, or gives one another name and color.

use std::rc::Rc;

use corso_browser::{Profile, ProfileProblem, ProfileSlug};
use corso_ui::form::{State, field, labeled};
use corso_ui::identity::{Choose, Identity, swatches};
use corso_ui::layout::Sizing;
use corso_ui::sheet::{Done, Filling};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::text_field::{Kind, TextField, TextFieldEvent};
use corso_ui::theme::ActiveTheme;
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, SharedString, Subscription, Window, div};

use crate::names;
use crate::profiles::{color, identity};
use crate::tabs::BrowserTabs;

/// The field takes no more, counted as JavaScript does.
const LONGEST: usize = 80;

pub(crate) struct ProfileSheet {
    tabs: Entity<BrowserTabs>,
    /// As it was. None for a new one.
    before: Option<(ProfileSlug, String, Identity)>,
    field: Entity<TextField>,
    color: Identity,
    problem: Option<ProfileProblem>,
    _heard: Subscription,
}

impl EventEmitter<Done> for ProfileSheet {}

impl ProfileSheet {
    pub(crate) fn new(
        profile: Option<&Profile>,
        tabs: Entity<BrowserTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let before = profile.map(|profile| {
            let name = profile.name().to_owned();
            (profile.slug().clone(), name, identity(profile.color))
        });
        let field = cx.new(|cx| {
            let field = TextField::new(names::SHEET_NAME, "Name", Kind::Line, window, cx);
            let mut field = field.clear_placeholder();
            field.set_placeholder("Profile name", cx);
            if let Some((_, name, _)) = &before {
                field.set_text(name, window, cx);
            }
            field
        });
        let next = identity(tabs.read(cx).profiles().next_color());
        Self {
            _heard: cx.subscribe_in(&field, window, Self::hear),
            color: before.as_ref().map_or(next, |(_, _, color)| *color),
            tabs,
            before,
            field,
            problem: None,
        }
    }

    fn hear(
        &mut self,
        field: &Entity<TextField>,
        event: &TextFieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextFieldEvent::Changed => {
                self.problem = None;
                field.update(cx, |field, cx| {
                    if let Some(short) = cut(field.text()).map(str::to_owned) {
                        field.set_text(&short, window, cx);
                    }
                });
            }
            TextFieldEvent::Return => return self.save(cx),
            TextFieldEvent::Focused | TextFieldEvent::Blurred => {}
            TextFieldEvent::Moved | TextFieldEvent::Pasted(_) => return,
        }
        cx.notify();
    }

    /// Whether there is something to save.
    fn is_new(&self, cx: &App) -> bool {
        let name = self.field.read(cx).text().trim();
        let is_same = |(_, before, color): &(_, String, _)| before == name && *color == self.color;
        !name.is_empty() && !self.before.as_ref().is_some_and(is_same)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.is_new(cx) {
            return;
        }
        let (name, color) = (self.field.read(cx).text().to_owned(), color(self.color));
        let saved = self.tabs.update(cx, |tabs, cx| match &self.before {
            Some((slug, ..)) => tabs.rename_profile(slug, &name, color, cx),
            None => tabs.create_profile(&name, color, cx).map(drop),
        });
        self.problem = saved.err();
        if self.problem.is_none() {
            cx.emit(Done);
        }
        cx.notify();
    }
}

/// None if it is short enough.
fn cut(text: &str) -> Option<&str> {
    let mut length = 0;
    let too_far = text.char_indices().find(|(_, letter)| {
        length += letter.len_utf16();
        length > LONGEST
    });
    too_far.map(|(at, _)| &text[..at])
}

impl Filling for ProfileSheet {
    fn title(&self) -> SharedString {
        match self.before {
            Some(_) => "Edit profile".into(),
            None => "New profile".into(),
        }
    }

    fn body(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let problem = self.problem.map(ProfileProblem::text);
        let problem = problem.map(|text| (names::SHEET_PROBLEM, text.into()));
        let (frame, state) = (names::SHEET_NAME_FRAME, State::Usual);
        let text = field(frame, &self.field, state, sizing, window, cx);
        let sheet = cx.weak_entity();
        let choose: Choose = Rc::new(move |color, _, cx| {
            // It is there, because somebody pressed something in it.
            let _ = sheet.update(cx, |sheet, cx| {
                sheet.color = color;
                cx.notify();
            });
        });
        let (name, theme) = (names::SHEET_COLORS, cx.theme());
        let colors = swatches(name, self.color, false, &choose, sizing, theme);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(labeled("Name", text, problem, window, cx))
            .child(labeled("Color", colors, None, window, cx))
    }

    fn footer(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = match self.before {
            Some(_) => "Save",
            None => "Create",
        };
        let cancel = TextButton::new(names::SHEET_CANCEL, "Cancel", Look::Second)
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(|_, _, _, cx| cx.emit(Done))));
        let save = TextButton::new(names::SHEET_SAVE, label, Look::Main)
            .disabled(!self.is_new(cx))
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(|sheet, _, _, cx| sheet.save(cx))));
        let buttons = div().flex().items_center().justify_end().gap_2();
        buttons.child(cancel).child(save)
    }
}
