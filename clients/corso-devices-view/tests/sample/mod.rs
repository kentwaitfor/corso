//! A made-up daemon, and a window with the page of its devices. No real daemon or relay is asked.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use corso_devices::{Access, Asked, Connected, Failed, PasswordState, Squares};
use corso_devices_view::{DeviceStore, Devices, Offer, Reach, Tell, pair_button, ways_for_setup};
use corso_protocol::DaemonSessionSummary;
use corso_ui::layout::Sizing;
use corso_ui::shell::Shell;
use corso_ui::window_buttons::WindowButtons;
use gpui::prelude::*;
use gpui::{App, Context, Entity, Task, Window, div, px};
use serde_json::{Value, json};

pub const LINK: &str = "https://app.paseo.sh/#offer=made-up";

/// A daemon that everything works with.
pub const ALLOWED: Access = Access {
    lists_devices: true,
    may_see_devices: true,
    may_set_password: true,
    password: PasswordState::NotSet,
    is_local: true,
    offers_pairing: true,
    can_enable_relay: true,
};

#[derive(Default)]
pub struct Daemon {
    /// Those who hear about the devices, for as long as they want to.
    pub hear: RefCell<Vec<(Tell, std::rc::Weak<()>)>>,
    pub is_relay_enabled: Cell<bool>,
    /// Why the next questions fail, the last one first.
    pub refusals: RefCell<Vec<&'static str>>,
    pub offers: Cell<usize>,
    pub asked: RefCell<Vec<Asked>>,
    /// Why the next password is not taken.
    pub no_password: RefCell<Option<Failed>>,
    /// Nothing is answered for as long as this is so.
    pub is_slow: Cell<bool>,
}

impl Daemon {
    fn answer<T: 'static>(&self, answer: T, cx: &App) -> Task<T> {
        if self.is_slow.get() {
            cx.spawn(async |_| std::future::pending().await)
        } else {
            Task::ready(answer)
        }
    }

    pub fn tell(&self, told: &Result<Vec<Connected>, String>, cx: &mut App) {
        let hear = self.hear.borrow().clone();
        for (tell, wanted) in hear {
            if wanted.strong_count() > 0 {
                tell(told.clone(), cx);
            }
        }
    }

    pub fn listeners(&self) -> usize {
        let hear = self.hear.borrow();
        hear.iter()
            .filter(|(_, wanted)| wanted.strong_count() > 0)
            .count()
    }
}

impl DeviceStore for Daemon {
    fn follow_devices(&self, tell: Tell, cx: &App) -> Task<()> {
        let wanted = Rc::new(());
        self.hear.borrow_mut().push((tell, Rc::downgrade(&wanted)));
        cx.spawn(async move |_| {
            let _wanted = wanted;
            std::future::pending().await
        })
    }

    fn offer(&self, cx: &App) -> Task<Result<Offer, String>> {
        self.offers.set(self.offers.get() + 1);
        if let Some(why) = self.refusals.borrow_mut().pop() {
            return Task::ready(Err(why.into()));
        }
        let is_relay_enabled = self.is_relay_enabled.get();
        let link = if is_relay_enabled { LINK } else { "" };
        let offer = Offer {
            is_relay_enabled,
            link: link.into(),
            code: is_relay_enabled.then(code),
        };
        self.answer(Ok(offer), cx)
    }

    fn enable_relay(&self, cx: &App) -> Task<Result<(), String>> {
        if let Some(why) = self.refusals.borrow_mut().pop() {
            return Task::ready(Err(why.into()));
        }
        self.is_relay_enabled.set(true);
        self.answer(Ok(()), cx)
    }

    fn set_password(&self, asked: Asked, cx: &App) -> Task<Result<u64, Failed>> {
        self.asked.borrow_mut().push(asked);
        let answer = self.no_password.borrow_mut().take();
        self.answer(answer.map_or(Ok(2), Err), cx)
    }
}

/// A made-up code that the original drew.
fn code() -> Squares {
    const ALL: &str = include_str!("../../../../crates/corso-server/src/pairing/original.json");
    let all: Value = serde_json::from_str(ALL).expect("a recording");
    let mut texts = vec![];
    collect(&all, &mut texts);
    let mut codes = texts.iter().filter_map(|text| Squares::read(text));
    codes.next().expect("a code")
}

fn collect<'a>(value: &'a Value, texts: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => texts.push(text),
        Value::Array(all) => all.iter().for_each(|own| collect(own, texts)),
        Value::Object(all) => all.values().for_each(|own| collect(own, texts)),
        _ => {}
    }
}

/// This app, a phone through the relay, and a browser that is away.
pub fn devices() -> Vec<Connected> {
    let own = |id: &str, more: Value| -> DaemonSessionSummary {
        let mut own = json!({
            "sessionId": id, "deviceKey": null, "principalId": "owner", "isCurrentSession": false,
            "name": null, "platform": null, "clientType": "browser", "appVersion": "0.22.4", "transport": "local",
            "remoteIp": null, "ipSource": null, "authMethod": null, "permissions": [],
            "connectedAt": "2026-12-01T10:00:00.000Z", "socketCount": 1,
        });
        let all = own.as_object_mut().expect("an object");
        all.extend(more.as_object().expect("an object").clone());
        serde_json::from_value(own).expect("a session")
    };
    let all_rights = [
        "daemon.read",
        "daemon.manage",
        "tunnel.manage",
        "access.manage",
        "workspace.read",
        "workspace.write",
        "workspace.manage",
        "automation.manage",
        "hub.execute",
    ];
    let sessions = [
        own(
            "this",
            json!({"isCurrentSession": true, "name": "workbench", "appKind": "desktop",
                "platform": "macos", "osName": "macOS", "osVersion": "26.1",
                "authMethod": "local_credential", "permissions": all_rights}),
        ),
        own(
            "phone",
            json!({"name": "phone", "clientType": "mobile", "appKind": "mobile",
                "platform": "ios", "osName": "iOS", "osVersion": "26.1", "transport": "relay",
                "remoteIp": "192.0.2.7", "authMethod": "password",
                "permissions": ["daemon.read", "workspace.read"]}),
        ),
        own(
            "browser",
            json!({"browserName": "Safari", "osName": "macOS", "appKind": "web",
                "socketCount": 0}),
        ),
    ];
    Connected::all(&sessions)
}

/// The page as the settings show it, with the button of its title.
pub struct Page {
    pub devices: Entity<Devices>,
    /// The first setup shows only the ways to connect.
    is_setup: bool,
    sizing: Sizing,
}

impl Page {
    /// In a window with a shell around it.
    pub fn in_shell(
        daemon: &Rc<Daemon>,
        (access, is_setup): (Access, bool),
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) -> (Shell, Entity<Devices>) {
        let mut shell = Shell::new(window, cx);
        shell.set_window_buttons(WindowButtons::Outside, cx);
        shell.start(cx);
        let own = cx.entity();
        let devices = cx.new(|cx| Devices::new(&own, cx));
        let store: Rc<dyn DeviceStore> = daemon.clone();
        devices.update(cx, |page, cx| {
            page.set_store(Some(store), cx);
            page.set_access(access, Reach::Online, cx);
            page.set_shown(true, cx);
            page.fit(sizing);
        });
        let page = cx.new(|_| Self {
            devices: devices.clone(),
            is_setup,
            sizing,
        });
        shell.show_in_front(page.into(), window, cx);
        (shell, devices)
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.is_setup {
            ways_for_setup(&self.devices, self.sizing, window, cx)
        } else {
            let button = pair_button(&self.devices, self.sizing, window, cx);
            div()
                .child(div().flex().mb_4().child(button))
                .child(self.devices.clone())
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .p_6()
            .child(content.w_full().max_w(px(688.)))
    }
}
