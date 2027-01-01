//! The form for the password of the daemon.

use corso_devices::{Asked, Failed, Field, PasswordForm, Problem, Step, Typed, done};
use corso_ui::alert::{Alert, Kind, Size};
use corso_ui::form::{State, labeled};
use corso_ui::layout::Sizing;
use corso_ui::names::Named;
use corso_ui::question::{Question, ask};
use corso_ui::secret::{self, HIDDEN, Secret};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::text_field::{Help, TextField, TextFieldEvent};
use corso_ui::theme::ActiveTheme;
use corso_ui::toast::{Toast, show};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, Stateful, Subscription, TextInputAction,
    Window, div, px,
};

use crate::daemon::Daemon;
use crate::names;

const REMOVE: &str = "Remove password";
const WARNING: &str = "Anyone with a pairing link or network access will be able to connect without \
    a password.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormEvent {
    Cancelled,
    Completed,
}

pub(crate) struct Form {
    daemon: Entity<Daemon>,
    form: PasswordForm,
    /// Those of the step.
    fields: Vec<(Field, Secret, Subscription)>,
}

impl EventEmitter<FormEvent> for Form {}

impl Form {
    pub(crate) fn new(
        is_set: bool,
        daemon: Entity<Daemon>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_local = daemon.read(cx).access.is_local;
        let mut this = Self {
            daemon,
            form: PasswordForm::new(is_set, is_local),
            fields: vec![],
        };
        this.begin(window, cx);
        this
    }

    pub(crate) const fn step(&self) -> Step {
        self.form.step()
    }

    pub(crate) const fn is_asking(&self) -> bool {
        self.form.is_asking()
    }

    /// Makes the fields of the step. The first one gets the keyboard.
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.form.fields();
        self.fields = all
            .iter()
            .map(|field| self.field(*field, all.last() == Some(field), window, cx))
            .collect();
        if let Some((_, secret, _)) = self.fields.first() {
            let field = secret.field.downgrade();
            // A sheet that opens takes the keyboard first.
            window.defer(cx, move |window, cx| {
                let _ = field.update(cx, |field, cx| field.focus(window, cx));
            });
        }
        cx.notify();
    }

    fn field(
        &self,
        field: Field,
        is_last: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Field, Secret, Subscription) {
        let text = self.form.typed(field).clone();
        let label = self.label(field);
        let own = cx.new(|cx| {
            let action = if is_last {
                TextInputAction::Done
            } else {
                TextInputAction::Next
            };
            let mut own = TextField::new(names::password_field(field), label, HIDDEN, window, cx)
                .help(Help {
                    knows_words: false,
                    action,
                });
            own.set_text(text.reveal(), window, cx);
            own
        });
        let heard = cx.subscribe_in(&own, window, move |this, own, event, window, cx| {
            match event {
                TextFieldEvent::Changed => {
                    let text = Typed::new(own.read(cx).text());
                    this.form.write(field, text);
                }
                TextFieldEvent::Return if is_last => this.submit(window, cx),
                TextFieldEvent::Focused | TextFieldEvent::Blurred => {}
                _ => return,
            }
            cx.notify();
        });
        (field, Secret::new(own), heard)
    }

    fn label(&self, field: Field) -> &'static str {
        match field {
            Field::Current => "Current password",
            Field::New => "New password",
            Field::Again if self.form.step() == Step::Set => "Confirm password",
            Field::Again => "Confirm new password",
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.form.step();
        if let Some(asked) = self.form.submit() {
            self.ask(step, asked, window, cx);
        }
        self.changed(cx);
    }

    fn ask(&mut self, step: Step, asked: Asked, window: &Window, cx: &mut Context<Self>) {
        let Some(store) = self.daemon.read(cx).store.clone() else {
            self.form.fail(Failed {
                code: None,
                message: "Host is not connected".into(),
            });
            return;
        };
        let told = store.set_password(asked, cx);
        // Somebody who closes the sheet hears of it all the same.
        cx.spawn_in(window, async move |this, cx| {
            let told = told.await;
            if let Ok(others) = told {
                let _ = cx.update(|_, cx| show(Toast::success(done(step, others)), cx));
            }
            let _ = this.update(cx, |this, cx| {
                match told {
                    Ok(_) => {
                        this.form.succeed();
                        cx.emit(FormEvent::Completed);
                    }
                    Err(failed) => this.form.fail(failed),
                }
                this.changed(cx);
            });
        })
        .detach();
    }

    fn changed(&self, cx: &mut Context<Self>) {
        let is_asking = self.form.is_asking();
        for (_, secret, _) in &self.fields {
            secret
                .field
                .update(cx, |field, cx| field.set_disabled(is_asking, cx));
        }
        cx.notify();
    }

    /// The daemon asks nobody on its own machine for the password. There it takes one question.
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.form.is_local() {
            self.form.go_to_remove();
            self.begin(window, cx);
            return;
        }
        let answer = ask(Question::new(REMOVE, WARNING, REMOVE), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.form.go_to_remove();
                    this.begin(window, cx);
                    this.submit(window, cx);
                });
            }
        })
        .detach();
    }

    pub(crate) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_asking() {
            self.form.back_to_change();
            self.begin(window, cx);
        }
    }

    fn banner(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        const SET: &str = "Other remote devices disconnect immediately and will need this password. \
            This device stays connected.";
        const CHANGE: &str = "Other remote devices disconnect immediately and will need the new \
            password. This device stays connected.";
        let (name, kind, text) = match self.form.step() {
            Step::Set => (names::PASSWORD_INFO, Kind::Info, SET),
            Step::Change => (names::PASSWORD_INFO, Kind::Info, CHANGE),
            Step::Remove => (names::REMOVE_WARNING, Kind::Warning, WARNING),
        };
        Alert::untitled(name, (kind, Size::Small), text).draw(window, cx)
    }

    fn draw_field(
        &self,
        (field, secret): (Field, &Secret),
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let problem = self.form.problem(field).map(Problem::text);
        let state = match problem {
            _ if self.is_asking() => State::Disabled,
            Some(_) => State::Wrong,
            None => State::Usual,
        };
        let turn = Box::new(cx.listener(move |this: &mut Self, _, _, cx| {
            let mut all = this.fields.iter_mut();
            if let Some((_, secret, _)) = all.find(|(own, ..)| *own == field) {
                secret.turn(cx);
            }
            cx.notify();
        }));
        let own = (names::password_field(field), names::password_eye(field));
        let drawn = secret.draw(own, turn, state, (sizing, secret::Size::Small), window, cx);
        let problem = problem.map(|text| (names::password_field_problem(field), text.into()));
        labeled(self.label(field), drawn, problem, window, cx).into_any_element()
    }

    pub(crate) fn draw(
        &self,
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let step = self.form.step();
        let is_asking = self.is_asking();
        let fields = self.fields.iter();
        let fields =
            fields.map(|(field, secret, _)| self.draw_field((*field, secret), sizing, window, cx));
        let problem = self.form.failure().map(|why| {
            let look = (Kind::Error, Size::Small);
            Alert::untitled(names::PASSWORD_PROBLEM, look, why.to_owned()).draw(window, cx)
        });
        let cancel = TextButton::new(names::PASSWORD_CANCEL, "Cancel", Look::Second)
            .disabled(is_asking)
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(
                |this, _, window, cx| match this.form.step() {
                    Step::Remove => this.go_back(window, cx),
                    Step::Set | Step::Change => cx.emit(FormEvent::Cancelled),
                },
            )));
        let label = match (step, is_asking) {
            (Step::Set, false) => "Set password",
            (Step::Set, true) => "Setting...",
            (Step::Change, false) => "Save password",
            (Step::Change, true) => "Saving...",
            (Step::Remove, false) => REMOVE,
            (Step::Remove, true) => "Removing...",
        };
        let look = match step {
            Step::Remove => Look::Danger,
            Step::Set | Step::Change => Look::Main,
        };
        let submit = TextButton::new(names::PASSWORD_SUBMIT, label, look)
            .running(is_asking)
            .draw(sizing, window, cx)
            .on_click(Box::new(
                cx.listener(|this, _, window, cx| this.submit(window, cx)),
            ));
        let colors = &cx.theme().colors;
        let remove = (step == Step::Change).then(|| {
            let remove = TextButton::new(names::PASSWORD_REMOVE, REMOVE, Look::Bare)
                .color(colors.destructive)
                .disabled(is_asking)
                .draw(sizing, window, cx)
                .on_click(Box::new(
                    cx.listener(|this, _, window, cx| this.remove(window, cx)),
                ));
            div()
                .flex()
                .flex_col()
                .gap_3()
                .mt_1()
                .child(div().h(px(1.)).bg(colors.border))
                .child(remove)
        });
        div()
            .named(names::password_form(step))
            .flex()
            .flex_col()
            .gap_4()
            .child(self.banner(window, cx))
            .children(fields)
            .children(problem)
            .child(
                div()
                    .flex()
                    .gap_3()
                    .mt_1()
                    .child(cancel.flex_1())
                    .child(submit.flex_1()),
            )
            .children(remove)
    }
}
