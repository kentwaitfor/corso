//! The program of a provider: which version is there, and how it gets a newer one.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use corso_settings::installation::{Answer, Found, Installation, Newer, News, Program, Stage};
use corso_ui::card::{Room, Texts, line, row, rows, section, telling_row};
use corso_ui::color::Color;
use corso_ui::content::{Choices, Lettering, Place, Plain, Selection, selectable};
use corso_ui::control::{Control, Press};
use corso_ui::layout::Sizing;
use corso_ui::loader::{SpinnerSize, spinner};
use corso_ui::names::{Name, Named};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, radius};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, ScrollHandle, SharedString, Stateful, Task, Window, div,
    px,
};

use crate::heading::outward;
use crate::names;
use crate::tools::{Hear, HostStore};

/// What was known last of each, so that nobody waits when they come back.
pub(crate) type Kept = Rc<RefCell<BTreeMap<String, Program>>>;

/// How to reach the daemon.
#[derive(Clone)]
pub(crate) struct Way {
    pub store: Rc<dyn HostStore>,
    pub is_online: bool,
    /// Whether it knows anything about programs.
    pub knows: bool,
    pub kept: Kept,
}

/// Something that the daemon was asked.
struct Asked {
    again: bool,
    _answer: Task<()>,
}

/// Follows the program of one provider as long as it is to see.
pub(crate) struct ProgramCard {
    id: String,
    way: Way,
    program: Program,
    looking: Option<Asked>,
    checking: Option<Asked>,
    following: Option<Task<()>>,
    selection: Entity<Selection>,
    texts: BTreeMap<Place, Entity<Plain>>,
    output_at: ScrollHandle,
}

impl ProgramCard {
    /// The one that the view shows for this provider. It ends when the view stops to show it.
    pub(crate) fn of(id: &str, way: &Way, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let key = Name::of(names::PROGRAM.as_str(), id);
        let card = window.use_keyed_state(key.as_str().to_owned(), cx, |_, cx| Self {
            id: id.to_owned(),
            way: Way {
                is_online: false,
                ..way.clone()
            },
            program: Program::default(),
            looking: None,
            checking: None,
            following: None,
            selection: cx.new(Selection::new),
            texts: BTreeMap::new(),
            output_at: ScrollHandle::new(),
        });
        card.update(cx, |card, cx| card.fit(way, cx));
        card
    }

    pub(crate) const fn program(&self) -> &Program {
        &self.program
    }

    /// Whether the daemon looks again because somebody wants it.
    pub(crate) fn is_looking(&self) -> bool {
        let both = [&self.looking, &self.checking];
        both.into_iter().flatten().any(|asked| asked.again)
    }

    fn fit(&mut self, way: &Way, cx: &mut Context<Self>) {
        let is_same = Rc::ptr_eq(&self.way.store, &way.store);
        let is_new = !is_same || self.way.is_online != way.is_online || self.way.knows != way.knows;
        if !is_new && self.following.is_some() == (way.is_online && way.knows) {
            return;
        }
        self.way = way.clone();
        (self.looking, self.checking, self.following) = (None, None, None);
        if !is_same || self.program == Program::default() {
            let kept = self.way.kept.borrow().get(&self.id).cloned();
            self.program = kept.unwrap_or_default();
        }
        // What is known stays to see while there is no connection.
        if !way.is_online {
            return;
        }
        self.program.is_supported = way.knows;
        if way.knows {
            self.follow(cx);
            self.look(false, cx);
            if self.program.was_there() {
                self.check(false, cx);
            }
        }
    }

    /// Asks again, also for what the daemon has just looked for.
    pub(crate) fn look_again(&mut self, cx: &mut Context<Self>) {
        if self.following.is_none() {
            return;
        }
        self.look(true, cx);
        if self.program.was_there() {
            self.check(true, cx);
        }
        cx.notify();
    }

    fn look(&mut self, again: bool, cx: &mut Context<Self>) {
        let told = self.way.store.installation(&self.id, again, cx);
        let answer = cx.spawn(async move |card, cx| {
            let told = told.await;
            let _ = card.update(cx, |card, cx| {
                let was_there = card.program.was_there();
                card.program.set_installation(told);
                card.keep();
                // Whoever waits for the version does not wait for this too.
                if card.program.was_there() && !was_there {
                    card.check(false, cx);
                }
                cx.notify();
                card.looking = None;
            });
        });
        self.looking = Some(Asked {
            again,
            _answer: answer,
        });
    }

    fn check(&mut self, again: bool, cx: &mut Context<Self>) {
        let told = self.way.store.newer(&self.id, again, cx);
        let answer = cx.spawn(async move |card, cx| {
            let told = told.await;
            let _ = card.update(cx, |card, cx| {
                card.program.newer = told.into();
                card.keep();
                cx.notify();
                card.checking = None;
            });
        });
        self.checking = Some(Asked {
            again,
            _answer: answer,
        });
    }

    /// The daemon tells by itself about updates.
    fn keep(&self) {
        let mut kept = Program::default();
        kept.is_supported = true;
        if let Answer::Told(told) = self.program.installation() {
            kept.set_installation(Ok(told.clone()));
        }
        kept.newer = self.program.newer.clone();
        self.way.kept.borrow_mut().insert(self.id.clone(), kept);
    }

    fn follow(&mut self, cx: &Context<Self>) {
        let card = cx.weak_entity();
        let hear: Hear = Rc::new(move |news, cx| {
            let _ = card.update(cx, |card, cx| card.hear(news, cx));
        });
        self.following = Some(self.way.store.follow_updates(&self.id, hear, cx));
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        if self.program.updates.hear(news) {
            self.look(false, cx);
            if self.program.was_there() {
                self.check(false, cx);
            }
        }
        self.output_at.scroll_to_bottom();
        cx.notify();
    }

    fn start_update(&mut self, cx: &mut Context<Self>) {
        if self.program.is_updating() {
            return;
        }
        let started = self.way.store.start_update(&self.id, cx);
        self.program.is_starting = true;
        self.program.problem = None;
        cx.spawn(async move |card, cx| {
            let started = started.await;
            let _ = card.update(cx, |card, cx| {
                card.program.is_starting = false;
                match started {
                    Ok(Some(update)) => card.program.updates.started(update),
                    Ok(None) => {}
                    Err(why) => card.program.problem = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `None` if there is nothing to say.
    pub(crate) fn section(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.program.is_supported {
            return None;
        }
        if let Answer::Told(told) = self.program.installation()
            && !told.as_ref().is_some_and(Installation::says_something)
        {
            return None;
        }
        let known = self.program.known().cloned().unwrap_or_default();
        let is_updating = self.program.is_updating();
        let first = self.version_row(&known, sizing, window, cx);
        // The program may be half replaced while it is updated, so that nobody finds it.
        let updates = (known.is_installed() || is_updating)
            .then(|| self.updates_row(&known, sizing, window, cx))
            .flatten();
        let run = self.run_row(&known, sizing, window, cx);
        let list = rows([first, updates, run].into_iter().flatten(), cx.theme());
        let list = selectable(&self.selection, list, cx);
        let section = section("Installation", list, cx.theme(), window);
        Some(section.named(names::PROGRAM).into_any_element())
    }

    fn version_row(
        &mut self,
        known: &Installation,
        sizing: Sizing,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        const VERSION: &str = "Version";
        let guide = known.install_page.clone().map(|page| {
            let label = "Install instructions";
            outward(
                names::INSTALL_GUIDE,
                (label, label),
                page.into(),
                window,
                cx,
            )
        });
        let problem = match self.program.installation() {
            Answer::Waiting => {
                let busy = busy(small("Checking...", window, cx), cx).into_any_element();
                let texts = (VERSION.into(), None);
                return Some(row(texts, (busy, Room::Own), sizing, cx.theme(), window));
            }
            Answer::Failed(why) => Some(why.clone()),
            Answer::Told(_) => match &known.found {
                Some(Found::NotInstalled) => {
                    let texts: (SharedString, _) = ("Not installed".into(), None);
                    let Some(page) = known.install_page.clone() else {
                        return Some(telling_row(texts, sizing, cx.theme(), window));
                    };
                    let open: Press = Box::new(move |_, _, cx| cx.open_url(&page));
                    let name = names::INSTALL_PROGRAM;
                    let button = button(name, "Install", false, sizing, window, cx).on_click(open);
                    let control = (button.into_any_element(), Room::Own);
                    return Some(row(texts, control, sizing, cx.theme(), window));
                }
                Some(Found::Installed(version)) => {
                    let version = match version.clone().filter(|version| !version.is_empty()) {
                        Some(version) => {
                            let version = self.code(FIRST, &version, window, cx);
                            let version = div().child(version).named(names::PROGRAM_VERSION);
                            version.into_any_element()
                        }
                        None => small("Installed", window, cx).into_any_element(),
                    };
                    let texts = (VERSION.into(), None);
                    return Some(row(texts, (version, Room::Own), sizing, cx.theme(), window));
                }
                Some(Found::Failed(why)) => Some(why.clone()),
                None => None,
            },
        };
        let texts = match problem.filter(|why| !why.is_empty()) {
            Some(why) => Texts {
                title: Some("Couldn't check this installation".into()),
                hint: Some(why.into()),
                note: guide.map(|guide| div().mt_1().flex().child(guide).into_any_element()),
                ..Texts::default()
            },
            None => Texts {
                note: Some(div().flex().child(guide?).into_any_element()),
                ..Texts::default()
            },
        };
        Some(telling_row(texts, sizing, cx.theme(), window))
    }

    /// The button stays whatever the provider says about a newer version. That can be an hour old,
    /// and its own updater tells if there is nothing newer.
    fn updates_row(
        &mut self,
        known: &Installation,
        sizing: Sizing,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let is_updating = self.program.is_updating();
        let button = if is_updating || known.can_update {
            let label = if is_updating { "Updating..." } else { "Update" };
            let start = cx.listener(|card, _, _, cx| card.start_update(cx));
            let name = names::START_UPDATE;
            let button = button(name, label, is_updating, sizing, window, cx);
            Some(button.on_click(Box::new(start)))
        } else {
            known.update_page.clone().map(|page| {
                let open: Press = Box::new(move |_, _, cx| cx.open_url(&page));
                let (name, label) = (names::UPDATE_GUIDE, UPDATE_GUIDE);
                button(name, label, false, sizing, window, cx).on_click(open)
            })
        };
        let newer = self.program.newer.clone();
        let newer = if self.program.was_there() {
            newer
        } else {
            Answer::Told(None)
        };
        // Without a button, it waits until there is something to say.
        if button.is_none() && matches!(newer, Answer::Waiting | Answer::Told(None)) {
            return None;
        }
        let is_newer = matches!(newer, Answer::Told(Some(Newer::Yes { .. })));
        let title = if is_newer {
            "Update available"
        } else {
            "Updates"
        };
        let said = |text: String, cx: &App| {
            let text = small(text, window, cx).mt_1();
            Some(text.into_any_element())
        };
        let below: Vec<AnyElement> = match newer {
            Answer::Told(None) => vec![],
            Answer::Waiting => {
                let text = small("Checking...", window, cx).mt_1();
                vec![busy(text, cx).into_any_element()]
            }
            Answer::Told(Some(Newer::No)) => said("Up to date".into(), cx).into_iter().collect(),
            Answer::Told(Some(Newer::Yes { versions, message })) => {
                let versions = versions.iter().enumerate().map(|(at, version)| {
                    let place = Place {
                        message: NEWER,
                        part: at,
                    };
                    let text = self.code(place, version, window, cx);
                    let name = Name::of(names::NEWER_VERSION.as_str(), version);
                    div().mt_1().child(text).named(name).into_any_element()
                });
                let versions: Vec<_> = versions.collect();
                let message = message.filter(|text| !text.is_empty());
                let message = message.and_then(|text| said(text, cx));
                versions.into_iter().chain(message).collect()
            }
            // Never as if it were the newest.
            Answer::Told(Some(Newer::Unknown(why))) => failed_check(why, said, cx),
            Answer::Failed(why) => failed_check(Some(why), said, cx),
        };
        let texts = Texts {
            title: Some(title.into()),
            note: (!below.is_empty()).then(|| div().children(below).into_any_element()),
            ..Texts::default()
        };
        let theme = cx.theme();
        let row = match button {
            Some(button) => {
                let control = (button.into_any_element(), Room::Own);
                row(texts, control, sizing, theme, window)
            }
            None => telling_row(texts, sizing, theme, window),
        };
        Some(div().child(row.named(names::PROGRAM_UPDATES)))
    }

    /// What came of the last update. While it runs, there is only what it writes.
    fn run_row(
        &mut self,
        known: &Installation,
        sizing: Sizing,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let is_updating = self.program.is_updating();
        let refused = self.program.problem.clone().filter(|_| !is_updating);
        let last = self.program.updates.last().filter(|_| refused.is_none());
        let (stage, output, is_cut) = match (refused, last) {
            (Some(why), _) => (Stage::Failed(why), String::new(), false),
            (None, Some(last)) => (last.stage.clone(), last.output(), last.is_cut),
            (None, None) => return None,
        };
        let is_running = stage == Stage::Running;
        // While one starts, the last one is no longer to see.
        if is_updating != is_running || (is_running && output.is_empty()) {
            return None;
        }
        let has_failed = matches!(stage, Stage::Failed(_));
        let (title, message) = match stage {
            Stage::Running => (None, None),
            Stage::Done(message) => (Some("Updated"), message),
            Stage::Failed(why) => (Some("Update failed"), Some(why)),
        };
        let sizes = &cx.theme().font_sizes;
        let (base, small) = (sizes.base, sizes.sm);
        let foreground = cx.theme().colors.foreground;
        let title = title.map(|title| {
            div()
                .named(corso_ui::card::text_name(title))
                .text_size(base)
                .line_height(line(base, window))
                .text_color(foreground)
                .child(title)
        });
        let message = message.filter(|text| !text.is_empty()).map(|text| {
            let lettering = Lettering {
                size: small,
                line_height: line(small, window),
                color: cx.theme().colors.foreground_muted,
            };
            let text = self.text(MESSAGE, &text, lettering, false, cx);
            div().mt_1().child(text).named(names::UPDATE_MESSAGE)
        });
        let output = (!output.is_empty()).then(|| {
            let output = self.output(&output, is_cut, cx);
            div()
                .when(!is_running, |around| around.mt_2())
                .child(output)
        });
        let guide = known.update_page.clone().filter(|_| has_failed);
        let guide = guide.map(|page| {
            let (name, texts) = (names::FAILED_UPDATE_GUIDE, (UPDATE_GUIDE, UPDATE_GUIDE));
            let guide = outward(name, texts, page.into(), window, cx);
            div().mt_1().flex().child(guide)
        });
        let below = div()
            .children(title)
            .children(message)
            .children(output)
            .children(guide);
        let texts = Texts {
            note: Some(below.into_any_element()),
            ..Texts::default()
        };
        let row = telling_row(texts, sizing, cx.theme(), window);
        Some(div().child(row.named(names::UPDATE_RUN)))
    }

    /// What the updater wrote, with the newest to see.
    fn output(&mut self, output: &str, is_cut: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (small, muted) = (theme.font_sizes.sm, theme.colors.foreground_muted);
        let lettering = Lettering {
            size: theme.font_sizes.code,
            line_height: px(20.),
            color: theme.colors.foreground,
        };
        let back = theme.colors.surface0;
        let cut = is_cut.then(|| {
            div()
                .mb_1()
                .text_size(small)
                .text_color(muted)
                .child("Earlier output was dropped.")
        });
        let text = self.text(OUTPUT, output, lettering, true, cx);
        div()
            .named(names::UPDATE_OUTPUT)
            .max_h(px(240.))
            .rounded(radius::MD)
            .bg(back)
            .p_3()
            .overflow_y_scroll()
            .track_scroll(&self.output_at)
            .children(cut)
            .child(text)
    }

    fn code(
        &mut self,
        place: Place,
        text: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Entity<Plain> {
        let theme = cx.theme();
        let size = theme.font_sizes.code;
        let lettering = Lettering {
            size,
            line_height: line(size, window),
            color: theme.colors.foreground_muted,
        };
        self.text(place, text, lettering, true, cx)
    }

    /// Text that can be selected.
    fn text(
        &mut self,
        place: Place,
        text: &str,
        lettering: Lettering,
        is_code: bool,
        cx: &mut Context<Self>,
    ) -> Entity<Plain> {
        let choices = Choices::of(cx);
        if let Some(view) = self.texts.get(&place) {
            view.update(cx, |view, cx| {
                view.set_look(lettering, choices, cx);
                view.set_text(text, cx);
            });
            return view.clone();
        }
        let view = cx.new(|cx| {
            let view = Plain::new(text, lettering, choices);
            let view = if is_code { view.code() } else { view };
            view.selected_in(&self.selection, place, cx)
        });
        self.texts.insert(place, view.clone());
        view
    }
}

const UPDATE_GUIDE: &str = "Update instructions";

/// The texts from top to bottom.
const FIRST: Place = Place {
    message: 0,
    part: 0,
};
const NEWER: usize = 1;
const MESSAGE: Place = Place {
    message: 2,
    part: 0,
};
const OUTPUT: Place = Place {
    message: 3,
    part: 0,
};

fn failed_check(
    why: Option<String>,
    said: impl Fn(String, &App) -> Option<AnyElement>,
    cx: &App,
) -> Vec<AnyElement> {
    let first = said("Couldn't check for updates".into(), cx);
    let why = why.filter(|why| !why.is_empty());
    let why = why.and_then(|why| said(why, cx));
    first.into_iter().chain(why).collect()
}

fn button(
    name: Name,
    label: &'static str,
    is_running: bool,
    sizing: Sizing,
    window: &Window,
    cx: &App,
) -> Control {
    TextButton::new(name, label, Look::Outlined)
        .running(is_running)
        .draw(sizing, window, cx)
}

fn small(text: impl Into<SharedString>, window: &Window, cx: &App) -> Stateful<Div> {
    crate::providers::small(text, window, cx)
}

/// With a ring before it that goes round.
fn busy(text: Stateful<Div>, cx: &App) -> Div {
    let color: Color = cx.theme().colors.foreground_muted;
    let name = Name::of(names::PROGRAM.as_str(), "busy");
    let ring = spinner(name, SpinnerSize::Small, color);
    div().flex().items_center().gap_2().child(ring).child(text)
}
