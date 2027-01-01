//! Asks whether the relay may be used, and then shows the link and the code that let a device in.

use std::time::Duration;

use corso_devices::{PasswordState, Squares};
use corso_ui::alert::{Alert, Kind, Size};
use corso_ui::card::{line, text_name};
use corso_ui::color::Color;
use corso_ui::font::code;
use corso_ui::form::{self, State};
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::link::outside;
use corso_ui::names::{Name, Named};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::text_field::{self, TextField, TextFieldEvent};
use corso_ui::theme::{ActiveTheme, radius};
use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, Div, Entity, EventEmitter, FontWeight, Role, SharedString,
    Stateful, Task, TextAlign, Window, canvas, div, fill, point, px, size, white,
};

use crate::daemon::{Daemon, Reach, Viewer};
use crate::names;
use crate::ways::DOCS;

const SECURITY: &str = "https://paseo.sh/docs/security";
const NOT_CONNECTED: &str = "Host is not connected";
const NEEDS_UPDATE: &str = "Update the host to enable relay from Paseo Desktop.";
/// The light squares around the code.
const MARGIN: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairingEvent {
    NotNow,
    SetPassword,
}

/// How far the wish for the relay is.
enum Enabling {
    No,
    Asking,
    /// It is on. The offer is asked for again.
    Reading,
    Failed(String),
}

pub(crate) struct Pairing {
    daemon: Entity<Daemon>,
    enabling: Enabling,
    link: Entity<TextField>,
    /// While the button tells that the link was copied.
    copied: Option<Task<()>>,
    _viewer: Viewer,
}

impl EventEmitter<PairingEvent> for Pairing {}

impl Pairing {
    pub(crate) fn new(daemon: Entity<Daemon>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link = cx.new(|cx| {
            let kind = text_field::Kind::Line;
            let mut link =
                TextField::new(names::LINK, "Pairing link", kind, window, cx).select_all_on_focus();
            link.set_disabled(true, cx);
            link
        });
        cx.subscribe(&link, |_, _, event, cx| {
            if matches!(event, TextFieldEvent::Focused | TextFieldEvent::Blurred) {
                cx.notify();
            }
        })
        .detach();
        cx.observe_in(&daemon, window, |this, _, window, cx| this.hear(window, cx))
            .detach();
        let viewer = daemon.update(cx, Daemon::watch);
        let mut this = Self {
            daemon,
            enabling: Enabling::No,
            link,
            copied: None,
            _viewer: viewer,
        };
        this.hear(window, cx);
        this
    }

    fn hear(&mut self, window: &Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.read(cx);
        if matches!(self.enabling, Enabling::Reading) && !daemon.is_asking() {
            self.enabling = Enabling::No;
        }
        let link = daemon.offer.as_ref().map(|offer| offer.link.clone());
        let link = link.unwrap_or_default();
        self.link.update(cx, |field, cx| {
            if field.text() != link {
                field.set_text(&link, window, cx);
            }
        });
        cx.notify();
    }

    fn enable(&mut self, cx: &mut Context<Self>) {
        let daemon = self.daemon.read(cx);
        let Some(store) = daemon.store.clone() else {
            self.enabling = Enabling::Failed(NOT_CONNECTED.into());
            cx.notify();
            return;
        };
        let era = daemon.era;
        self.enabling = Enabling::Asking;
        let done = store.enable_relay(cx);
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        this.enabling = Enabling::Reading;
                        this.daemon.update(cx, |daemon, cx| {
                            if daemon.era == era {
                                daemon.ask(cx);
                            } else {
                                cx.notify();
                            }
                        });
                    }
                    Err(why) => this.enabling = Enabling::Failed(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let offer = self.daemon.read(cx).offer.as_ref();
        let Some(link) = offer.map(|offer| offer.link.clone()) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        self.copied = Some(cx.spawn(async move |this, cx| {
            let time = Duration::from_secs(2);
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn draw(
        &self,
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let daemon = self.daemon.read(cx);
        let content = div().named(names::PAIRING);
        if daemon.reach == Reach::Offline {
            return content.child(self.failed(NOT_CONNECTED, sizing, window, cx));
        }
        if let Some(why) = &daemon.problem {
            return content.child(self.failed(why, sizing, window, cx));
        }
        let Some(offer) = &daemon.offer else {
            return content.child(if daemon.access.offers_pairing {
                state("Loading pairing offer...", window, cx)
            } else {
                self.consent(sizing, window, cx)
            });
        };
        content.child(if !offer.is_relay_enabled {
            self.consent(sizing, window, cx)
        } else if offer.link.is_empty() {
            state("Pairing offer unavailable.", window, cx)
        } else {
            self.offer(offer.code.as_ref(), sizing, window, cx)
        })
    }

    fn failed(
        &self,
        why: &str,
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let retry = TextButton::new(names::RETRY, "Retry", Look::Outlined)
            .icon(Icon::RotateCw)
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(|this, _, _, cx| {
                this.daemon.update(cx, Daemon::ask);
            })));
        Alert::untitled(names::PROBLEM, (Kind::Error, Size::Small), why.to_owned())
            .actions(vec![retry.into_any_element()])
            .draw(window, cx)
    }

    fn consent(&self, sizing: Sizing, window: &Window, cx: &Context<Self>) -> Div {
        const TEXT: &str = "Relay lets this device connect from anywhere. Pairing traffic is \
            end-to-end encrypted.";
        const DIRECT: &str = "Without relay, connect directly over TCP, Tailscale, or another VPN. \
            No QR code is created.";
        let theme = cx.theme();
        let colors = &theme.colors;
        let (base, small) = (theme.font_sizes.base, theme.font_sizes.sm);
        let shield = Icon::ShieldCheck.draw(px(20.), Sizing::Pointer);
        let badge = div()
            .size_12()
            .mb_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::FULL)
            .bg(colors.surface2)
            .border_1()
            .border_color(colors.border)
            .child(shield.text_color(colors.accent_bright));
        let link = |name, label, spoken, page: SharedString| {
            div()
                .flex()
                .child(outside(name, (label, spoken), page, window, cx))
        };
        let docs = link(
            names::RELAY_DOCS,
            "How relay works",
            "Read how Paseo relay works",
            SECURITY.into(),
        );
        let hero = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(badge)
            .child(
                words("Enable relay?", base, colors.foreground)
                    .line_height(line(base, window))
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(words(TEXT, base, colors.foreground_muted).line_height(base * 1.5))
            .child(docs);
        let can_enable = self.can_enable(cx);
        let alert = |name, kind, text: SharedString| {
            Alert::untitled(name, (kind, Size::Small), text).draw(window, cx)
        };
        let problem = match &self.enabling {
            Enabling::Failed(why) => Some(alert(names::PROBLEM, Kind::Error, why.clone().into())),
            _ => None,
        };
        let needs_update =
            (!can_enable).then(|| alert(names::NEEDS_UPDATE, Kind::Warning, NEEDS_UPDATE.into()));
        let not_now = TextButton::new(names::NOT_NOW, "Not now", Look::Second)
            .draw(sizing, window, cx)
            .on_click(Box::new(
                cx.listener(|_, _, _, cx| cx.emit(PairingEvent::NotNow)),
            ));
        let (label, is_running) = match self.enabling {
            Enabling::No => ("Enable relay", false),
            Enabling::Asking | Enabling::Reading => ("Enabling...", true),
            Enabling::Failed(_) => ("Retry", false),
        };
        let enable = can_enable.then(|| {
            TextButton::new(names::ENABLE_RELAY, label, Look::Main)
                .running(is_running)
                .draw(sizing, window, cx)
                .on_click(Box::new(cx.listener(|this, _, _, cx| this.enable(cx))))
                .flex_1()
        });
        let network = Icon::Network.draw(px(14.), Sizing::Pointer);
        let direct = div()
            .flex()
            .items_start()
            .gap_2()
            .pt_4()
            .border_t_1()
            .border_color(colors.border)
            .child(
                network
                    .flex_none()
                    .mt(px(1.))
                    .text_color(colors.foreground_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .child(words(DIRECT, small, colors.foreground_muted).line_height(small * 1.5))
                    .child(link(
                        names::DIRECT_DOCS,
                        "Set up Tailscale",
                        "Read how to connect over Tailscale",
                        format!("{DOCS}#tailscale").into(),
                    )),
            );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(hero)
            .children(problem)
            .children(needs_update)
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(not_now.flex_1())
                    .children(enable),
            )
            .child(direct)
    }

    fn can_enable(&self, cx: &App) -> bool {
        let access = self.daemon.read(cx).access;
        access.offers_pairing && access.can_enable_relay
    }

    fn offer(
        &self,
        drawn: Option<&Squares>,
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        const HINT: &str = "Scan this QR code with Paseo on your phone, or copy the link below.";
        let theme = cx.theme();
        let colors = &theme.colors;
        let (base, small) = (theme.font_sizes.base, theme.font_sizes.sm);
        let code_or_not = match drawn {
            Some(drawn) => squares(drawn.clone()).into_any_element(),
            None => words("QR code unavailable.", small, colors.foreground_muted)
                .line_height(line(small, window))
                .into_any_element(),
        };
        let tile = div()
            .size(px(224.))
            .max_w_full()
            .mx_auto()
            .p_3()
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::XL)
            .border_1()
            .border_color(colors.border)
            .bg(white())
            .child(code_or_not);
        let frame = Name::of(names::LINK.as_str(), "container");
        let link = form::field(frame, &self.link, State::Usual, sizing, window, cx)
            .flex_1()
            .min_w_0()
            .font_family(code(cx))
            .text_size(small)
            .text_color(colors.foreground_muted);
        let (label, glyph) = match self.copied {
            Some(_) => ("Copied", Icon::Check),
            None => ("Copy", Icon::Copy),
        };
        let copy = TextButton::new(names::COPY, label, Look::Outlined)
            .icon(glyph)
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(|this, _, _, cx| this.copy(cx))))
            .flex_none();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                words(HINT, base, colors.foreground_muted)
                    .line_height(line(base, window))
                    .text_align(TextAlign::Center),
            )
            .child(tile)
            .child(div().flex().items_center().gap_2().child(link).child(copy))
            .child(self.protection(sizing, window, cx))
    }

    /// What keeps others out.
    fn protection(&self, sizing: Sizing, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        const PROTECTED: &str = "Password required. Devices scanning this code will enter this \
            host's password.";
        const OPEN: &str = "Treat this pairing link like a password. Anyone with it can access \
            this daemon.";
        let access = self.daemon.read(cx).access;
        if access.password != PasswordState::NotSet {
            let look = (Kind::Info, Size::Small);
            return Alert::untitled(names::PROTECTED, look, PROTECTED).draw(window, cx);
        }
        let set = access.may_offer_password().then(|| {
            TextButton::new(names::SET_PASSWORD, "Set password", Look::Second)
                .small()
                .draw(sizing, window, cx)
                .on_click(Box::new(
                    cx.listener(|_, _, _, cx| cx.emit(PairingEvent::SetPassword)),
                ))
                .into_any_element()
        });
        Alert::untitled(names::UNPROTECTED, (Kind::Warning, Size::Small), OPEN)
            .actions(set.into_iter().collect())
            .draw(window, cx)
    }
}

fn words(text: &'static str, size: gpui::Pixels, color: Color) -> Stateful<Div> {
    div()
        .named(text_name(text))
        .text_size(size)
        .text_color(color)
        .child(text)
}

/// A line in place of everything else.
fn state(text: &'static str, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let size = theme.font_sizes.base;
    let text = words(text, size, theme.colors.foreground_muted);
    div().py_6().child(
        text.line_height(line(size, window))
            .text_align(TextAlign::Center),
    )
}

/// The code, as large as there is room.
fn squares(code: Squares) -> Stateful<Div> {
    let paint = move |place: Bounds<gpui::Pixels>, (), window: &mut Window, _: &mut App| {
        let scale = window.scale_factor();
        let unit = place.size.width / (code.width() + 2 * MARGIN) as f32;
        // Between two squares nothing light is to see.
        let edge = |at: usize| {
            let at = f32::from(unit) * (at + MARGIN) as f32 * scale;
            px(at.round() / scale)
        };
        for (row, from, count) in code.lines() {
            let (left, top) = (edge(from), edge(row));
            let own = size(edge(from + count) - left, edge(row + 1) - top);
            let own = Bounds::new(place.origin + point(left, top), own);
            window.paint_quad(fill(own, gpui::black()));
        }
    };
    div()
        .named(names::CODE)
        .role(Role::Image)
        .aria_label("Pairing QR code")
        .size_full()
        .child(canvas(|_, _, _| (), paint).size_full())
}
