//! The usage of the account of one agent, for the details about it.

use std::collections::HashMap;
use std::time::Duration;

use corso_ui::hover_card::Around as Place;
use corso_ui::names::Named;
use corso_ui::pointer::{Pointer, sizing};
use corso_ui::theme::ActiveTheme;
use corso_usage::card::Card;
use corso_usage::{Report, ReportId, text};
use gpui::prelude::*;
use gpui::{App, Context, Empty, Entity, Subscription, Task, Window, div, px};
use jiff::Zoned;

use crate::card::{Around, Presses, Refresh, draw};
use crate::drawing::sentence;
use crate::known::{Account, AgentView, Usage};
use crate::names;
use crate::surface::ended;

const MINUTE: Duration = Duration::from_secs(60);

/// It asks the host as soon as it is to see, and draws a line above what it has to show.
#[derive(IntoElement)]
pub struct AgentUsage {
    usage: Entity<Usage>,
    account: Account,
    place: Place,
}

impl AgentUsage {
    /// `None` if the host can't be asked.
    pub fn new(usage: &Entity<Usage>, account: Account, place: Place, cx: &App) -> Option<Self> {
        usage.read(cx).tells(&account.host).then(|| Self {
            usage: usage.clone(),
            account,
            place,
        })
    }
}

impl RenderOnce for AgentUsage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            usage,
            account,
            place,
        } = self;
        let Account { host, agent, scope } = &account;
        let key = format!("agent-usage {host} {agent} {scope:?}");
        let details = window.use_keyed_state(key, cx, |_, cx| Details::new(usage, account, cx));
        details.update(cx, |details, _| details.place = place);
        details
    }
}

/// Lives as long as it is to see.
struct Details {
    usage: Entity<Usage>,
    account: Account,
    place: Place,
    refreshes: HashMap<ReportId, Refresh>,
    /// What is told of times gets old.
    _clock: Task<()>,
    _heard: [Subscription; 2],
}

impl Details {
    fn new(usage: Entity<Usage>, account: Account, cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MINUTE).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let (asked, own) = (usage.clone(), account.clone());
        // It is being drawn just now.
        cx.defer(move |cx| asked.update(cx, |usage, cx| usage.look_at_agent(&own, cx)));
        Self {
            _heard: [
                cx.observe(&usage, |_, _, cx| cx.notify()),
                cx.on_release(|this, cx| {
                    let account = this.account.clone();
                    this.usage
                        .update(cx, |usage, _| usage.leave_agent(&account));
                }),
            ],
            usage,
            account,
            place: Place::Card,
            refreshes: HashMap::new(),
            _clock: clock,
        }
    }

    fn refresh(&mut self, report: Report, cx: &mut Context<Self>) {
        self.refreshes.insert(report.id.clone(), Refresh::Pending);
        let (this, id) = (cx.weak_entity(), report.id.clone());
        let done = move |has_worked: bool, cx: &mut App| {
            // It may be closed by now.
            let _ = this.update(cx, |this, cx| {
                this.refreshes.insert(id, ended(has_worked));
                cx.notify();
            });
        };
        self.usage.update(cx, |usage, cx| {
            usage.refresh_of_agent(&self.account, report, done, cx);
        });
        cx.notify();
    }
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = self.usage.read(cx);
        let view = usage.agent_view(&self.account);
        let preferences = usage.preferences().clone();
        let muted = cx.theme().colors.foreground_muted;
        let message = |text: String| {
            let text = sentence(text, muted, cx.theme());
            vec![text.named(names::MESSAGE).into_any_element()]
        };
        let content = match view {
            AgentView::Nothing => return Empty.into_any_element(),
            AgentView::Loading => message(text::LOADING.into()),
            AgentView::Error(why) => message(format!("Unable to load usage: {why}")),
            AgentView::Ready(reports) => {
                let sizing = sizing(window, cx);
                let now = Zoned::now();
                // A card that a press opened goes with the next one.
                let can_refresh = self.place == Place::Sheet || !Pointer::of(cx).is_finger();
                let cards = preferences.arranged(&reports).into_iter().map(|report| {
                    let around = Around {
                        report,
                        card: Card::of(report, preferences.display, &now),
                        refresh: self.refreshes.get(&report.id).copied().unwrap_or_default(),
                        has_pins: false,
                        grip: None,
                        sizing,
                    };
                    let own = report.clone();
                    let refresh = cx.listener(move |this, _, _, cx| this.refresh(own.clone(), cx));
                    let presses = Presses {
                        refresh: can_refresh.then(|| Box::new(refresh) as _),
                        toggle: &|_| Box::new(|_, _, _| {}),
                        is_pinned: &|_| false,
                    };
                    let card = draw(around, presses, window, cx);
                    card.named(names::report(&report.id)).into_any_element()
                });
                cards.collect()
            }
        };
        let gap = match self.place {
            Place::Card => px(12.),
            Place::Sheet => px(16.),
        };
        div()
            .pt(gap)
            .flex()
            .flex_col()
            .gap(gap)
            .child(div().h_px().bg(cx.theme().colors.border))
            .children(content)
            .into_any_element()
    }
}
