//! The sheets of the page.

use corso_devices::Step;
use corso_ui::layout::Sizing;
use corso_ui::names::Named;
use corso_ui::sheet::{Done, Filling};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, Pixels, ScrollHandle, SharedString, Subscription,
    Window, div, px,
};

use crate::daemon::Daemon;
use crate::form::{Form, FormEvent};
use crate::names;
use crate::pairing::{Pairing, PairingEvent};
use crate::ways::ways;

/// The password of the daemon alone.
pub(crate) struct PasswordSheet {
    form: Entity<Form>,
    step: Step,
    is_asking: bool,
    _heard: [Subscription; 2],
}

impl EventEmitter<Done> for PasswordSheet {}

impl PasswordSheet {
    pub(crate) fn new(form: Entity<Form>, cx: &mut Context<Self>) -> Self {
        Self {
            step: form.read(cx).step(),
            is_asking: false,
            _heard: [
                cx.observe(&form, |sheet, form, cx| {
                    let form = form.read(cx);
                    (sheet.step, sheet.is_asking) = (form.step(), form.is_asking());
                    cx.notify();
                }),
                cx.subscribe(&form, |_, _, _: &FormEvent, cx| cx.emit(Done)),
            ],
            form,
        }
    }
}

impl Filling for PasswordSheet {
    const WIDTH: Pixels = px(440.);
    const COVERS: [f32; 2] = [0.72, 0.92];

    fn title(&self) -> SharedString {
        match self.step {
            Step::Set => "Set password",
            Step::Change => "Change password",
            Step::Remove => "Remove password",
        }
        .into()
    }

    fn has_footer(&self) -> bool {
        false
    }

    fn may_close(&self) -> bool {
        !self.is_asking
    }

    fn has_back(&self) -> bool {
        self.step == Step::Remove
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.update(cx, |form, cx| form.go_back(window, cx));
    }

    fn body(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.form
            .update(cx, |form, cx| form.draw(sizing, window, cx))
    }
}

/// What a pairing sheet shows.
enum Open {
    Ways,
    Relay(Entity<Pairing>),
    Password(Entity<Form>),
}

/// The ways to get to the daemon, and each of them. In the first setup, the ways are on its step, and
/// the sheet begins with the relay.
pub(crate) struct PairSheet<const HAS_WAYS: bool> {
    daemon: Entity<Daemon>,
    open: Open,
    /// What is open.
    heard: Option<[Subscription; 2]>,
    scroll: ScrollHandle,
}

impl<const HAS_WAYS: bool> EventEmitter<Done> for PairSheet<HAS_WAYS> {}

impl<const HAS_WAYS: bool> PairSheet<HAS_WAYS> {
    pub(crate) fn new(daemon: Entity<Daemon>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut sheet = Self {
            daemon,
            open: Open::Ways,
            heard: None,
            scroll: ScrollHandle::new(),
        };
        if !HAS_WAYS {
            sheet.show_relay(window, cx);
        }
        sheet
    }

    fn show(&mut self, open: Open, heard: Option<[Subscription; 2]>, cx: &mut Context<Self>) {
        (self.open, self.heard) = (open, heard);
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    fn show_relay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        let pairing = cx.new(|cx| Pairing::new(daemon, window, cx));
        let heard = [
            cx.observe(&pairing, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &pairing,
                window,
                |sheet, _, event, window, cx| match event {
                    PairingEvent::NotNow => cx.emit(Done),
                    PairingEvent::SetPassword => sheet.show_password(window, cx),
                },
            ),
        ];
        self.show(Open::Relay(pairing), Some(heard), cx);
    }

    fn show_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        let form = cx.new(|cx| Form::new(false, daemon, window, cx));
        let heard = [
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe_in(&form, window, |sheet, _, _: &FormEvent, window, cx| {
                sheet.show_relay(window, cx);
            }),
        ];
        self.show(Open::Password(form), Some(heard), cx);
    }

    fn content(&self, sizing: Sizing, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.open {
            Open::Ways => {
                let relay = cx.listener(|sheet, _, window, cx| sheet.show_relay(window, cx));
                ways(Box::new(relay), sizing, window, cx).into_any_element()
            }
            Open::Relay(pairing) => {
                let pairing = pairing.clone();
                let drawn = pairing.update(cx, |pairing, cx| pairing.draw(sizing, window, cx));
                // Alone in its sheet, the sheet has the name.
                match HAS_WAYS {
                    true => div()
                        .named(names::RELAY_STEP)
                        .child(drawn)
                        .into_any_element(),
                    false => drawn.into_any_element(),
                }
            }
            Open::Password(form) => {
                let form = form.clone();
                let drawn = form.update(cx, |form, cx| form.draw(sizing, window, cx));
                let step = div().named(names::PASSWORD_STEP).child(drawn);
                step.into_any_element()
            }
        }
    }
}

impl<const HAS_WAYS: bool> Filling for PairSheet<HAS_WAYS> {
    const WIDTH: Pixels = px(480.);
    const HEIGHT: Option<Pixels> = if HAS_WAYS { Some(px(560.)) } else { None };
    const COVERS: [f32; 2] = [0.8, 0.92];

    fn title(&self) -> SharedString {
        match self.open {
            Open::Password(..) => "Set password",
            Open::Relay(..) if HAS_WAYS => "Relay",
            Open::Ways | Open::Relay(..) => "Pair a device",
        }
        .into()
    }

    fn has_footer(&self) -> bool {
        false
    }

    fn has_back(&self) -> bool {
        match self.open {
            Open::Ways => false,
            Open::Relay(..) => HAS_WAYS,
            Open::Password(..) => true,
        }
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.open {
            Open::Password(..) => self.show_relay(window, cx),
            Open::Ways | Open::Relay(..) => self.show(Open::Ways, None, cx),
        }
    }

    fn scroll(&self) -> Option<ScrollHandle> {
        HAS_WAYS.then(|| self.scroll.clone())
    }

    fn body(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let content = self.content(sizing, window, cx);
        if !HAS_WAYS {
            return content;
        }
        // It scrolls up to the edges, so that the ring around a field has its room.
        div()
            .id("pairing")
            .flex_1()
            .min_h_0()
            .m(px(-24.))
            .p_6()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(content)
            .into_any_element()
    }
}
