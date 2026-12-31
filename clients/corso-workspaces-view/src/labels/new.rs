//! The menu that makes a label: its name and its color.

use std::rc::Rc;

use corso_ui::identity::{Choose, swatches};
use corso_ui::menu::field_frame;
use corso_ui::pointer::sizing;
use corso_ui::text_field::{Kind, TextField, TextFieldEvent};
use corso_ui::theme::ActiveTheme;
use corso_workspaces::{Assignment, Label, NewLabel, Outcome};
use gpui::prelude::*;
use gpui::{App, Window, px};
use gpui::{Context, Entity, EventEmitter, Keystroke, Subscription, div};

use super::{color_of, identity};
use crate::names;

/// The last row of the menu is not a part of this. It has to be drawn again after each event.
pub(super) struct NewLabelForm {
    pub(super) new: NewLabel,
    pub(super) is_offline: bool,
    field: Entity<TextField>,
    _heard: Subscription,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FormEvent {
    Changed,
    /// Return in the field.
    Submit,
}

impl EventEmitter<FormEvent> for NewLabelForm {}

impl NewLabelForm {
    /// `on_key` is told each key in the field first, and says whether it was for the menu.
    pub(super) fn new(
        is_offline: bool,
        on_key: impl Fn(&Keystroke, &mut Window, &mut App) -> bool + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            let field = TextField::new(names::NEW_LABEL, "Label name", Kind::Line, window, cx);
            let mut field = field.clear_placeholder().on_key(on_key);
            field.set_placeholder("Label name", cx);
            field
        });
        let mut form = Self {
            new: NewLabel::default(),
            is_offline,
            _heard: cx.subscribe(&field, Self::hear),
            field,
        };
        form.follow(is_offline, cx);
        form
    }

    fn hear(&mut self, field: Entity<TextField>, event: &TextFieldEvent, cx: &mut Context<Self>) {
        match event {
            TextFieldEvent::Changed => {
                self.new.name = field.read(cx).text().to_owned();
                cx.emit(FormEvent::Changed);
            }
            TextFieldEvent::Return => cx.emit(FormEvent::Submit),
            TextFieldEvent::Focused | TextFieldEvent::Blurred => cx.notify(),
            TextFieldEvent::Moved | TextFieldEvent::Pasted(_) => {}
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.field.clone();
        field.update(cx, |field, cx| field.focus(window, cx));
    }

    pub(super) fn follow(&mut self, is_offline: bool, cx: &mut Context<Self>) {
        self.is_offline = is_offline;
        let is_disabled = self.is_disabled();
        self.field
            .update(cx, |field, cx| field.set_disabled(is_disabled, cx));
        cx.notify();
    }

    const fn is_disabled(&self) -> bool {
        self.is_offline || self.new.is_pending()
    }

    /// As if it had just been made.
    pub(super) fn clear(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.new = NewLabel::default();
        self.field
            .update(cx, |field, cx| field.set_text("", window, cx));
        self.follow(self.is_offline, cx);
    }

    pub(super) fn submit(&mut self, cx: &mut Context<Self>) -> Option<Assignment> {
        let assignment = self.new.submit()?;
        self.follow(self.is_offline, cx);
        Some(assignment)
    }

    /// True if the label is made.
    pub(super) fn settle(
        &mut self,
        label: &Label,
        outcome: Outcome,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_made = self.new.settle(label, outcome);
        self.follow(self.is_offline, cx);
        is_made
    }
}

impl Render for NewLabelForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sizing = sizing(window, cx);
        let field = field_frame(&self.field, sizing, window, cx);
        let form = cx.weak_entity();
        let choose: Choose = Rc::new(move |identity, _, cx| {
            // It is there, because somebody pressed something in it.
            let _ = form.update(cx, |form, cx| {
                form.new.color = color_of(identity);
                cx.notify();
            });
        });
        let colors = swatches(
            names::NEW_LABEL_COLORS,
            identity(self.new.color),
            self.is_disabled(),
            &choose,
            sizing,
            cx.theme(),
        );
        div()
            .flex()
            .flex_col()
            .child(field)
            // Where the texts of the rows begin.
            .child(div().px(px(13.)).py_2().child(colors))
    }
}
