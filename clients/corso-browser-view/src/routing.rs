//! Whether the page comes through the computer of its workspace: the button for that, and why it cannot.

use corso_browser::{Blocked, HostName, Link, Route, Routing};
use corso_ui::alert::{Alert, Kind, Size};
use corso_ui::control::{Control, Press};
use corso_ui::font::line_height;
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::loader::spinner_of;
use corso_ui::names::Named;
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, icon};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Pixels, Role, SharedString, Window, div, px};

use crate::bar::{around, frame};
use crate::names;
use crate::pane::BrowserPane;

const DOT: Pixels = px(6.);
/// Keeps the dot apart from the icon.
const HALO: Pixels = px(9.);

impl BrowserPane {
    fn route_by(routing: Routing, cx: &Context<Self>) -> Press {
        Box::new(cx.listener(move |pane: &mut Self, _, _, cx| {
            pane.tabs.update(cx, |tabs, cx| {
                tabs.choose_routing(&pane.id, routing, cx);
            });
        }))
    }

    /// Only a workspace on another computer has it.
    pub(crate) fn routing(&self, cx: &Context<Self>) -> Option<Control> {
        let theme = cx.theme();
        let tabs = self.tabs.read(cx);
        let route = tabs.route(&self.id);
        let host = route.host()?;
        let name = tabs.label(host);
        let (says, does, other): (SharedString, SharedString, _) = if route.is_here() {
            (
                format!("Browsing locally. Click to browse through {name}.").into(),
                format!("Switch browser routing from Local to {name}").into(),
                Routing::Host,
            )
        } else {
            (
                format!("Browsing through {name}. Click to browse locally.").into(),
                format!("Switch browser routing from {name} to Local").into(),
                Routing::Local,
            )
        };
        let muted = theme.colors.foreground_muted;
        let signals = &theme.colors.signals;
        let color = match &route {
            Route::Here { .. } => None,
            Route::Through { link: Link::Up, .. } => Some(signals.status_success),
            Route::Through {
                link: Link::Failed, ..
            }
            | Route::Blocked {
                why: Blocked::Failed(_),
                ..
            } => Some(signals.status_danger),
            Route::Through { .. } | Route::Blocked { .. } => Some(signals.status_warning),
        };
        let frame = frame(names::ROUTING, does, theme);
        let button = match color {
            None => {
                let monitor = Icon::Monitor.draw(icon::MD, Sizing::Pointer);
                frame.child(monitor.text_color(muted))
            }
            Some(color) => {
                let look = tabs.look(host);
                let machine = look.map_or(Icon::Server, |look| look.machine);
                let ink = look.and_then(|look| look.ink);
                let machine = machine.draw(icon::MD, Sizing::Pointer);
                let machine = machine.text_color(ink.map_or(muted, |ink| ink.of(theme)));
                let group: SharedString = names::ROUTING.as_str().to_owned().into();
                let ground = theme.colors.surface2;
                let halo = div()
                    .absolute()
                    .right(px(-2.))
                    .bottom(px(-2.))
                    .size(HALO)
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.colors.surface0)
                    .group_hover(group.clone(), move |halo| halo.bg(ground))
                    .child(div().size(DOT).rounded_full().bg(color));
                let icon = div()
                    .relative()
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center();
                frame.group(group).child(icon.child(machine).child(halo))
            }
        };
        Some(around(names::ROUTING, says, button).on_click(Self::route_by(other, cx)))
    }

    /// Stands over the place of the page while none can come through the other computer.
    pub(crate) fn no_route(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let tabs = self.tabs.read(cx);
        let Route::Blocked { host, why } = tabs.route(&self.id) else {
            return None;
        };
        let name = tabs.label(&host);
        let locally = TextButton::new(names::BROWSE_LOCALLY, "Browse locally", Look::Outlined)
            .draw(Sizing::Pointer, window, cx)
            .on_click(Self::route_by(Routing::Local, cx))
            .into_any_element();
        let alert = |kind, title: String, text: String, actions| {
            let alert = Alert::new(names::NO_ROUTE, (kind, Size::Medium), title, text);
            let alert = alert.actions(actions).draw(window, cx);
            div()
                .w_full()
                .max_w(px(420.))
                .child(alert)
                .into_any_element()
        };
        let content = match why {
            Blocked::Connecting => Self::connecting(&name, locally, window, cx),
            Blocked::NeedsUpdate => alert(
                Kind::Warning,
                format!("Update {name} to browse through this host"),
                "This host does not support browser proxying yet.".into(),
                vec![locally],
            ),
            Blocked::Away => alert(
                Kind::Warning,
                format!("{name} is offline"),
                "Wait for the host to reconnect or browse locally.".into(),
                vec![locally],
            ),
            Blocked::Failed(why) => alert(
                Kind::Error,
                "Could not connect browser proxy".into(),
                why,
                vec![Self::try_again(host, window, cx), locally],
            ),
        };
        let over = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(cx.theme().colors.surface0)
            .occlude();
        Some(over.child(content).into_any_element())
    }

    fn try_again(host: HostName, window: &Window, cx: &Context<Self>) -> AnyElement {
        let press = cx.listener(move |pane: &mut Self, _, _, cx| {
            pane.tabs
                .update(cx, |tabs, cx| tabs.open_gate_anew(&host, cx));
        });
        TextButton::new(names::TRY_ROUTE_AGAIN, "Retry", Look::Second)
            .draw(Sizing::Pointer, window, cx)
            .on_click(Box::new(press))
            .into_any_element()
    }

    fn connecting(
        name: &str,
        locally: AnyElement,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (size, muted) = (theme.font_sizes.base, theme.colors.foreground_muted);
        let label = format!("Connecting to {name}...");
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(spinner_of(names::ROUTE_SPINNER, icon::MD, muted))
            .child(
                div()
                    .text_size(size)
                    .line_height(line_height(size, window))
                    .text_color(muted)
                    .child(label.clone()),
            );
        div()
            .named(names::NO_ROUTE)
            .role(Role::Label)
            .aria_label(label)
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(row)
            .child(locally)
            .into_any_element()
    }
}
