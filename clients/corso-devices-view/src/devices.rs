//! The page of a daemon's devices.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use corso_devices::{Access, Connected, PasswordState, Rights};
use corso_ui::card::{
    Density, Detail, Texts, badge, buttons, card, detail_row, nested_row, nested_rows,
    nested_value, round, section, telling_row,
};
use corso_ui::control::Control;
use corso_ui::font::code;
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::link::outside;
use corso_ui::names::Named;
use corso_ui::shell::Shell;
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, radius};
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, Entity, Render, SharedString, Task, WeakEntity, Window};
use gpui::{div, px};
use jiff::Timestamp;

use crate::daemon::{Daemon, Reach};
use crate::form::Form;
use crate::names;
use crate::sheets::{PairSheet, PasswordSheet};
use crate::store::DeviceStore;
use crate::ways::ways;

const UPDATES: &str = "https://paseo.sh/docs/updates";
const MINUTE: Duration = Duration::from_mins(1);

/// Who is connected, and whether they need a password.
pub struct Devices {
    shell: WeakEntity<Shell>,
    daemon: Entity<Daemon>,
    /// `None` until the daemon told them.
    devices: Option<Result<Vec<Connected>, String>>,
    following: Option<Task<()>>,
    /// Of the store that is followed.
    era: u32,
    /// Draws anew how long the devices are there.
    tick: Option<Task<()>>,
    /// Those of which more is to see.
    open: HashSet<String>,
    is_shown: bool,
    sizing: Sizing,
}

impl Devices {
    pub fn new(shell: &Entity<Shell>, cx: &mut Context<Self>) -> Self {
        let daemon = cx.new(|_| Daemon::new());
        cx.observe(&daemon, |_, _, cx| cx.notify()).detach();
        Self {
            shell: shell.downgrade(),
            daemon,
            devices: None,
            following: None,
            era: 0,
            tick: None,
            open: HashSet::new(),
            is_shown: false,
            sizing: Sizing::Pointer,
        }
    }

    /// For another daemon.
    pub fn set_store(&mut self, store: Option<Rc<dyn DeviceStore>>, cx: &mut Context<Self>) {
        self.daemon
            .update(cx, |daemon, cx| daemon.set_store(store, cx));
        self.open.clear();
        self.follow(cx);
    }

    pub fn set_access(&mut self, access: Access, reach: Reach, cx: &mut Context<Self>) {
        let is_other = self
            .daemon
            .update(cx, |daemon, cx| daemon.set_access(access, reach, cx));
        if is_other {
            self.follow(cx);
        }
    }

    /// The settings of the daemon changed. The offer for others depends on them.
    pub fn expect_other_offer(&self, cx: &mut Context<Self>) {
        self.daemon.update(cx, Daemon::expect_other);
    }

    /// The person comes to the page, or leaves it.
    pub fn set_shown(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        if self.is_shown != is_shown {
            self.is_shown = is_shown;
            self.open.clear();
            self.follow(cx);
        }
    }

    /// Call it before each time it is drawn.
    pub const fn fit(&mut self, sizing: Sizing) {
        self.sizing = sizing;
    }

    /// Hears about the devices while they are to see.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let daemon = self.daemon.read(cx);
        let access = daemon.access;
        let may = daemon.reach == Reach::Online && access.lists_devices && access.may_see_devices;
        let store = daemon.store.clone();
        let store = store.filter(|_| self.is_shown && may);
        let was = std::mem::replace(&mut self.era, daemon.era);
        if store.is_some() && self.following.is_some() && was == self.era {
            return;
        }
        self.devices = None;
        (self.following, self.tick) = (None, None);
        if let Some(store) = store {
            let page = cx.weak_entity();
            let tell = Rc::new(move |told, cx: &mut App| {
                let _ = page.update(cx, |page, cx| {
                    page.devices = Some(told);
                    cx.notify();
                });
            });
            self.following = Some(store.follow_devices(tell, cx));
            self.tick = Some(cx.spawn(async move |page, cx| {
                loop {
                    cx.background_executor().timer(MINUTE).await;
                    if page.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn open_password(&self, window: &mut Window, cx: &mut Context<Self>) {
        let is_set = self.daemon.read(cx).access.password != PasswordState::NotSet;
        let daemon = self.daemon.clone();
        let form = cx.new(|cx| Form::new(is_set, daemon, window, cx));
        let sheet = cx.new(|cx| PasswordSheet::new(form, cx));
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_sheet(names::PASSWORD_SHEET, sheet, window, cx);
        });
    }

    fn open_pairing<const HAS_WAYS: bool>(&self, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        let sheet = cx.new(|cx| PairSheet::<HAS_WAYS>::new(daemon, window, cx));
        let name = if HAS_WAYS {
            names::PAIR_SHEET
        } else {
            names::RELAY_STEP
        };
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_sheet(name, sheet, window, cx);
        });
    }

    fn access(&self, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let daemon = self.daemon.read(cx);
        if daemon.reach != Reach::Online || !daemon.access.may_set_password {
            return None;
        }
        let password = daemon.access.password;
        let (summary, hint) = match password {
            PasswordState::ByEnvironment => (
                "Set by environment",
                "Controlled by PASEO_PASSWORD on this host",
            ),
            PasswordState::Set => ("Set", "Required for remote connections"),
            PasswordState::NotSet => ("Not set", "Anyone with a pairing link can connect"),
        };
        let open = (password != PasswordState::ByEnvironment).then(|| {
            Box::new(cx.listener(|this, _, window, cx| this.open_password(window, cx))) as _
        });
        let detail = Detail {
            label: "Password".into(),
            hint: Some(hint.into()),
            summary: Some(summary.into()),
            ..Detail::default()
        };
        let theme = cx.theme();
        let density = Density::Page(self.sizing);
        let row = detail_row(names::PASSWORD, detail, open, density, theme, window);
        let card = buttons(vec![row], theme).named(names::ACCESS_CARD);
        Some(section("Access", card, theme, window))
    }

    fn devices(&self, window: &Window, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let content = match self.shown(cx) {
            Shown::Devices(all) => {
                let last = all.len() - 1;
                let all = all.iter().enumerate();
                let rows = all.map(|(at, device)| {
                    let row = self.device(device, (at == 0, at == last), window, cx);
                    row.when(at > 0, |row| {
                        row.border_t_1().border_color(theme.colors.border)
                    })
                });
                card(theme).children(rows)
            }
            Shown::Text(texts) => card(theme).child(telling_row(texts, self.sizing, theme, window)),
            Shown::NeedsUpdate => {
                let texts = ("How to update", "How to update");
                let docs = outside(names::UPDATE_DOCS, texts, UPDATES, window, cx);
                let texts = Texts {
                    note: Some(div().mt_1().flex().child(docs).into_any_element()),
                    ..Texts::new(
                        "Update this host to view connected devices",
                        "This host does not report connected devices yet",
                    )
                };
                card(theme).child(telling_row(texts, self.sizing, theme, window))
            }
        };
        let content = content.named(names::DEVICES_CARD);
        section("Devices", content, theme, window)
    }

    fn shown(&self, cx: &App) -> Shown<'_> {
        let daemon = self.daemon.read(cx);
        let text = |title: &'static str| {
            Shown::Text(Texts {
                title: Some(title.into()),
                ..Texts::default()
            })
        };
        if daemon.reach != Reach::Online {
            let texts = Texts::new("Unable to load devices", "Host is not connected");
            return Shown::Text(texts);
        }
        if !daemon.access.lists_devices {
            return Shown::NeedsUpdate;
        }
        if !daemon.access.may_see_devices {
            return Shown::Text(Texts::new(
                "Access management required",
                "Your session does not have permission to view connected devices",
            ));
        }
        match &self.devices {
            None => text("Loading devices..."),
            Some(Err(why)) => Shown::Text(Texts {
                title: Some("Could not load devices".into()),
                problem: Some(why.clone().into()),
                ..Texts::default()
            }),
            Some(Ok(all)) if all.is_empty() => text("No connected devices"),
            Some(Ok(all)) => Shown::Devices(all),
        }
    }

    fn device(
        &self,
        device: &Connected,
        (is_first, is_last): (bool, bool),
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let signals = &theme.colors.signals;
        let is_away = device.is_away();
        let color = match is_away {
            true => signals.status_dot_warning,
            false => signals.status_dot_success,
        };
        let dot = div().size(px(7.)).rounded(radius::FULL).bg(color);
        let dot = div().w(px(10.)).flex().justify_center().child(dot);
        let is_open = self.open.contains(device.id());
        let detail = Detail {
            label: device.title().into(),
            hint: Some(device.hint().into()),
            icon: Some(dot.into_any_element()),
            badge: (!is_away)
                .then(|| badge(device.rights().label(), theme, window).into_any_element()),
            summary: is_away.then(|| "Reconnecting".into()),
            is_open,
            ..Detail::default()
        };
        let id = device.id().to_owned();
        let turn = cx.listener(move |this, _, _, cx| {
            if !this.open.remove(&id) {
                this.open.insert(id.clone());
            }
            cx.notify();
        });
        let name = names::device_toggle(device.id());
        let density = Density::Page(self.sizing);
        let row = detail_row(name, detail, Some(Box::new(turn)), density, theme, window);
        let row = round(row.expanded(is_open), (is_first, is_last && !is_open));
        let more = is_open.then(|| nested_rows(self.more(device, window, cx), is_last, theme));
        let device = div().named(names::device(device.id()));
        div().child(device.child(row).children(more))
    }

    /// All that is known of a device.
    fn more(&self, device: &Connected, window: &Window, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let value = |text: SharedString| nested_value(text, theme, window);
        let row = |label: &'static str, own: AnyElement| {
            nested_row((label.into(), None), own, self.sizing, theme, window).into_any_element()
        };
        let text = |label, text: String| row(label, value(text.into()).into_any_element());
        let address = device.address().map(|address| {
            let address = value(address.to_owned().into()).font_family(code(cx));
            row("IP address", address.into_any_element())
        });
        let rights: Vec<_> = device.right_names().collect();
        let rights = match device.rights() {
            Rights::Full => text("Access", Rights::Full.label()),
            _ if rights.is_empty() => text("Access", "None".into()),
            _ => {
                let all = rights.into_iter().map(|right| badge(right, theme, window));
                let all = div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(6.))
                    .children(all);
                row("Access", all.into_any_element())
            }
        };
        let since = device.since(Timestamp::now());
        let all = [
            device.device().map(|device| text("Device", device)),
            Some(text("App", device.app())),
            Some(text("Connection", device.connection())),
            address,
            device.proof().map(|proof| text("Auth", proof.into())),
            Some(rights),
            since.map(|since| text("Connected", since)),
        ];
        all.into_iter().flatten().collect()
    }
}

/// What the card says.
enum Shown<'a> {
    Devices(&'a [Connected]),
    NeedsUpdate,
    Text(Texts),
}

impl Render for Devices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .children(self.access(window, cx))
            .child(self.devices(window, cx))
    }
}

/// Lets another device in. It stands in the title of the page.
pub fn pair_button(page: &Entity<Devices>, sizing: Sizing, window: &Window, cx: &App) -> Control {
    let page = page.clone();
    TextButton::new(names::PAIR, "Pair a device", Look::Second)
        .icon(Icon::Plus)
        .draw(sizing, window, cx)
        .on_click(Box::new(move |_, window, cx| {
            page.update(cx, |page, cx| page.open_pairing::<true>(window, cx));
        }))
}

/// The ways for a phone to get to the daemon, for the first setup. The relay opens in a sheet of its
/// own.
pub fn ways_for_setup(page: &Entity<Devices>, sizing: Sizing, window: &Window, cx: &App) -> Div {
    let page = page.clone();
    let relay = Box::new(move |_: &_, window: &mut Window, cx: &mut App| {
        page.update(cx, |page, cx| page.open_pairing::<false>(window, cx));
    });
    ways(relay, sizing, window, cx)
}
