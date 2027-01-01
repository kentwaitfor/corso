//! The button in the sidebar that lists the hosts, with a way to add one and a way to their
//! settings.

use std::rc::Rc;

use corso_ui::button::{Place, icon_button};
use corso_ui::control::{Press, Tooltip};
use corso_ui::floating::Side;
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::names::{SIDEBAR_ADD_HOST, SIDEBAR_HOSTS, listed_host};
use corso_ui::picker::{Finds, Opens, Picker, PickerEvent};
use corso_ui::pointer::sizing;
use corso_ui::theme::ActiveTheme;
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, Pixels, Window, div, px};

use crate::names;
use crate::new_workspace::Daemon;
use crate::new_workspace::hosts::{Pick, draw, rows};

const LABEL: &str = "Hosts";
const LEAST_WIDTH: Pixels = px(328.);
/// A list with more hosts has a search.
const MOST_WITHOUT_SEARCH: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostsEvent {
    /// The list opened, and shows how long each host takes to answer.
    Opened,
    /// The user wants the settings of the host with this ID.
    Open(String),
    Add,
    /// The user wants to see the list in the settings.
    Manage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    Footer,
    Phone,
}

pub struct HostsButton {
    spot: Spot,
    /// In this order.
    hosts: Rc<[Daemon]>,
    list: Entity<Picker<Pick>>,
}

impl EventEmitter<HostsEvent> for HostsButton {}

impl HostsButton {
    /// For the footer of a wide sidebar.
    pub fn in_footer(cx: &mut Context<Self>) -> Self {
        Self::new(Spot::Footer, cx)
    }

    /// For the bar over the list of a phone.
    pub fn on_phone(cx: &mut Context<Self>) -> Self {
        Self::new(Spot::Phone, cx)
    }

    fn new(spot: Spot, cx: &mut Context<Self>) -> Self {
        let (own, button) = (cx.weak_entity(), cx.weak_entity());
        let list = cx.new(|cx| {
            Picker::new(names::HOSTS, LABEL, Opens::Above, cx)
                .least_width(LEAST_WIDTH)
                .draw_with(move |choice, look, window, cx| {
                    let hosts = own.upgrade().map(|own| own.read(cx).hosts.clone());
                    hosts.map_or_else(
                        || div().into_any_element(),
                        |hosts| draw(choice, look, &hosts, window, cx),
                    )
                })
                .beside(
                    Pick::Add,
                    move |window, cx| {
                        let button = button.clone();
                        let press: Press = Box::new(move |_, window, cx| {
                            // Without the button there is no list.
                            let _ = button.update(cx, |button, cx| button.manage(window, cx));
                        });
                        let sizing = sizing(window, cx);
                        let (named, place) = ((names::MANAGE_HOSTS, "Manage hosts"), Place::Header);
                        // Its icon ends where the texts above end, and the row is no higher for it.
                        let beyond = (place.size(sizing) - place.glyph(sizing)) / 2.;
                        let theme = cx.theme();
                        let muted = theme.colors.foreground_muted;
                        icon_button(named, Icon::Settings, muted, place, sizing, theme)
                            .tooltip(Tooltip::new("Manage hosts", Side::Top))
                            .on_click(press)
                            .flex_none()
                            .my(-beyond)
                            .ml(px(4.) - beyond)
                            .mr(px(12.) - beyond)
                    },
                    cx,
                )
        });
        cx.subscribe(&list, |_, _, event, cx| match event {
            PickerEvent::Opened => cx.emit(HostsEvent::Opened),
            PickerEvent::Picked(Pick::Host(id)) => cx.emit(HostsEvent::Open(id.clone())),
            PickerEvent::Picked(Pick::Add) => cx.emit(HostsEvent::Add),
            PickerEvent::Closed => {}
        })
        .detach();
        let button = Self {
            spot,
            hosts: Rc::default(),
            list,
        };
        button.fill(cx);
        button
    }

    pub fn show(&mut self, hosts: Vec<Daemon>, cx: &mut Context<Self>) {
        if *self.hosts != *hosts {
            self.hosts = hosts.into();
            self.fill(cx);
            cx.notify();
        }
    }

    fn fill(&self, cx: &mut Context<Self>) {
        let rows = rows(&self.hosts, listed_host, SIDEBAR_ADD_HOST);
        let is_long = self.hosts.len() > MOST_WITHOUT_SEARCH;
        let search = is_long.then(|| ("Search hosts...".into(), Finds::BestFirst));
        self.list.update(cx, |list, cx| {
            list.set_search(search);
            list.show(rows, None, cx);
            // What a row says can change without its choice.
            cx.notify();
        });
    }

    fn manage(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| list.close(window, cx));
        cx.emit(HostsEvent::Manage);
    }
}

impl Render for HostsButton {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (color, place, sizing) = match self.spot {
            Spot::Footer => {
                let muted = theme.colors.foreground_muted;
                (muted, Place::Footer, sizing(window, cx))
            }
            Spot::Phone => (theme.colors.foreground, Place::Capsule, Sizing::Touch),
        };
        let named = (SIDEBAR_HOSTS, LABEL);
        let button = icon_button(named, Icon::Server, color, place, sizing, theme);
        let button = match self.spot {
            Spot::Footer => button.tooltip(Tooltip::new(LABEL, Side::Top)),
            Spot::Phone => button,
        };
        let list = self.list.clone();
        let press: Press = Box::new(move |_, window: &mut Window, cx: &mut App| {
            list.update(cx, |list, cx| list.toggle(window, cx));
        });
        button.on_click(press).child(self.list.clone())
    }
}
