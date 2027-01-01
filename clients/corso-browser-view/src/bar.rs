//! The bar over the page: where it is, and how large.

use corso_browser::{Browser, Device, DeviceKind, ProfileSlug, Purpose, Viewport};
use corso_browser_link::PageAsk;
use corso_ui::control::{Control, Press, Ring, Tooltip};
use corso_ui::floating::Side;
use corso_ui::font::line_height;
use corso_ui::icon::Icon;
use corso_ui::identity::badge;
use corso_ui::layout::Sizing;
use corso_ui::names::{Name, Named};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, Theme, icon, radius};
use corso_ui::toolbar::{End, toolbar};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, MouseButton, Role, SharedString, Stateful, Window, div, px,
};

use crate::names;
use crate::pane::BrowserPane;
use crate::profiles::look;

const RED: u32 = 0xef4444;

fn device_icon(kind: DeviceKind) -> Icon {
    match kind {
        DeviceKind::Pane => Icon::Maximize,
        DeviceKind::Phone => Icon::Smartphone,
        DeviceKind::Tablet => Icon::Tablet,
        DeviceKind::Computer => Icon::Monitor,
    }
}

pub(crate) fn device_items() -> impl Iterator<Item = (Name, String, Icon, &'static Device)> {
    let items = corso_browser::DEVICES.iter().enumerate();
    items.map(|(index, device)| {
        (
            names::device(index),
            device.label(),
            device_icon(device.kind),
            device,
        )
    })
}

/// Paseo's buttons in this bar are larger than those in the others.
pub(crate) fn frame(name: Name, label: SharedString, theme: &Theme) -> Stateful<Div> {
    let ground = theme.colors.surface2;
    div()
        .named(name)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::MD)
        // Otherwise pressing it would also move the window.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .hover(move |button| button.bg(ground))
        .active(move |button| button.bg(ground))
}

fn control(name: Name, label: &'static str, content: impl IntoElement, theme: &Theme) -> Control {
    let button = frame(name.clone(), label.into(), theme).child(content);
    around(name, label, button)
}

pub(crate) fn around(name: Name, label: impl Into<SharedString>, button: Stateful<Div>) -> Control {
    Control::new(name, button, Ring::Inside(radius::MD))
        .tooltip(Tooltip::new(label, Side::Bottom).small().at_once())
}

fn button(
    (name, label): (Name, &'static str),
    icon: Icon,
    is_possible: bool,
    press: Press,
    theme: &Theme,
) -> Control {
    let drawing = icon
        .draw(icon::MD, Sizing::Pointer)
        .text_color(theme.colors.foreground_muted);
    let button = control(name, label, drawing, theme);
    let button = if is_possible {
        button
    } else {
        button.opacity(0.45)
    };
    button.inert(!is_possible).on_click(press)
}

impl BrowserPane {
    pub(crate) fn bar(&self, browser: Option<&Browser>, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let asks = |ask: PageAsk| -> Press {
            Box::new(cx.listener(move |pane: &mut Self, _, _, cx| pane.ask(ask.clone(), cx)))
        };
        let can = |can: fn(&Browser) -> bool| browser.is_some_and(can);
        let refresh = match can(|browser| browser.is_loading) {
            true => "Stop loading",
            false => "Refresh",
        };
        let ways = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(button(
                (names::BACK, "Back"),
                Icon::ArrowLeft,
                can(|browser| browser.can_go_back),
                asks(PageAsk::Back),
                theme,
            ))
            .child(button(
                (names::FORWARD, "Forward"),
                Icon::ArrowRight,
                can(|browser| browser.can_go_forward),
                asks(PageAsk::Forward),
                theme,
            ))
            .child(button(
                (names::REFRESH, refresh),
                Icon::RotateCw,
                true,
                Box::new(cx.listener(|pane, _, _, cx| pane.refresh(cx))),
                theme,
            ));
        let address = div()
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .px_2()
            .flex()
            .items_center()
            .rounded(radius::MD)
            .bg(theme.colors.surface1)
            .border_1()
            .border_color(theme.colors.border)
            .text_size(theme.font_sizes.base)
            .text_color(theme.colors.foreground)
            .child(div().flex_1().min_w_0().child(self.address.clone()));
        toolbar(
            Name::new("browser-toolbar"),
            End::Frame,
            Sizing::Pointer,
            theme,
        )
        .child(ways)
        .children(self.routing(cx))
        .child(address)
        .child(self.profile(browser, cx))
        .child(self.devices(browser, theme))
        .child(button(
            (names::TOOLS, "Open browser dev tools"),
            Icon::Wrench,
            true,
            asks(PageAsk::OpenTools),
            theme,
        ))
        .child(self.picker(Purpose::Comment, cx))
        .child(self.picker(Purpose::Copy, cx))
    }

    /// Lets the person choose an element, or ends that.
    fn picker(&self, purpose: Purpose, cx: &Context<Self>) -> Control {
        let theme = cx.theme();
        let is_active = self.picks_for() == Some(purpose);
        let (name, label, icon) = match purpose {
            Purpose::Comment => (names::PICK, "Annotate element", Icon::MousePointer),
            Purpose::Copy => (names::PICTURE, "Screenshot element", Icon::Camera),
        };
        let accent = theme.colors.accent;
        let (label, color) = match is_active {
            true => ("Cancel element selector", accent),
            false => (label, theme.colors.foreground_muted),
        };
        let drawing = icon.draw(icon::MD, Sizing::Pointer).text_color(color);
        let frame = frame(name.clone(), label.into(), theme).child(drawing);
        let frame = frame.when(is_active, |frame| {
            frame.bg(accent.alpha(f32::from(0x20_u8) / 255.))
        });
        around(name, label, frame).on_click(Box::new(cx.listener(
            move |pane: &mut Self, _, window, cx| pane.toggle_picking(purpose, window, cx),
        )))
    }

    /// Whose cookies and data the page uses, with the menu to change that.
    fn profile(&self, browser: Option<&Browser>, cx: &Context<Self>) -> Control {
        let theme = cx.theme();
        let default = ProfileSlug::default();
        let slug = browser.map_or(&default, Browser::profile);
        let (name, identity) = look(slug, self.tabs.read(cx).profiles());
        let arrow = Icon::ChevronDown.draw(icon::XS, Sizing::Pointer);
        let content = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(badge(Icon::UserRound, identity, Sizing::Pointer, theme))
            .child(arrow.text_color(theme.colors.foreground_extra_muted));
        let label = format!("Browser profile: {name}").into();
        let button = frame(names::PROFILES, label, theme).w_auto().min_w(px(28.));
        let button = button.px(px(6.)).child(content);
        let menu = self.profiles.menu.clone();
        around(names::PROFILES, name, button)
            .takes_focus()
            .on_click(Box::new(move |_, window, cx| {
                menu.update(cx, |menu, cx| menu.toggle(window, cx));
            }))
            .child(div().absolute().inset_0().child(self.profiles.menu.clone()))
    }

    /// What to say if nobody knows which profiles there are.
    pub(crate) fn no_profiles(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        if self.tabs.read(cx).profiles().is_readable() {
            return None;
        }
        let again = TextButton::new(names::RETRY, "Retry", Look::Bare)
            .small()
            .draw(Sizing::Pointer, window, cx)
            .on_click(Box::new(
                cx.listener(|pane, _, _, cx| pane.read_profiles(cx)),
            ));
        let text = "Unable to open browser profile";
        Some(error(text, Some(again), window, cx))
    }

    fn devices(&self, browser: Option<&Browser>, theme: &Theme) -> Control {
        let viewport = browser.map_or(Viewport::Responsive, |browser| browser.viewport);
        let kind = Device::of(viewport).map_or(DeviceKind::Pane, |device| device.kind);
        let muted = theme.colors.foreground_muted;
        let icons = [(device_icon(kind), icon::MD), (Icon::ChevronDown, icon::XS)];
        let content =
            div().flex_none().flex().items_center().gap_1().children(
                icons.map(|(icon, size)| icon.draw(size, Sizing::Pointer).text_color(muted)),
            );
        let menu = self.menu.clone();
        control(names::DEVICES, "Device size", content, theme)
            .takes_focus()
            .on_click(Box::new(move |_, window, cx| {
                menu.update(cx, |menu, cx| menu.toggle(window, cx));
            }))
            .child(div().absolute().inset_0().child(self.menu.clone()))
    }
}

/// What went wrong, in one line under the bar. `again` is a button after it.
pub(crate) fn error(text: &str, again: Option<Control>, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let size = theme.font_sizes.sm;
    div()
        .named(names::ERROR)
        .role(Role::Label)
        .aria_label(text.to_owned())
        .flex_none()
        .flex()
        .items_center()
        .px_2()
        .py_1()
        .bg(theme.colors.surface0)
        .border_b_1()
        .border_color(theme.colors.border)
        .text_size(size)
        .line_height(line_height(size, window))
        .text_color(corso_ui::color::Color::hex(RED))
        .child(div().flex_1().min_w_0().truncate().child(text.to_owned()))
        .children(again)
        .into_any_element()
}
