//! The skills that come with Paseo: whether a host has them, and which.

use std::rc::Rc;

use corso_settings::skills::{Saved, Selection, Skills};
use corso_ui::card::{Beside, Room, card, line, row, rows, section, section_with, text_name};
use corso_ui::icon::Icon;
use corso_ui::layout::Sizing;
use corso_ui::names::Named;
use corso_ui::question::{Question, ask};
use corso_ui::sheet::{Done, Filling};
use corso_ui::shell::Shell;
use corso_ui::switch::switch;
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::ActiveTheme;
use corso_ui::toast::{self, Toast};
use gpui::prelude::*;
use gpui::{
    AnyView, App, Context, Entity, EventEmitter, SharedString, Task, WeakEntity, Window, div,
};

use crate::heading::link;
use crate::names;
use crate::tools::HostStore;

const PAGE: &str = "https://paseo.sh/docs/skills";
const TITLE: &str = "Paseo skills";

/// The row in the first setup. Its switch only tells what the person wants, until it is applied.
#[derive(Debug, Clone, Copy)]
struct Setup {
    wants: bool,
    is_applying: bool,
}

/// The part of the page about them, or its row in the first setup.
pub(crate) struct SkillsCard {
    setup: Option<Setup>,
    shell: WeakEntity<Shell>,
    store: Option<Rc<dyn HostStore>>,
    is_online: bool,
    /// Whether the daemon can do it.
    has_skills: bool,
    is_shown: bool,
    skills: Option<Skills>,
    reading: Option<Task<()>>,
    /// Something changes them now.
    is_working: bool,
    /// Counts the hosts, so that the answer of one is never taken for another's.
    round: usize,
    sizing: Sizing,
}

impl SkillsCard {
    pub(crate) fn new(shell: &Entity<Shell>) -> Self {
        Self {
            setup: None,
            shell: shell.downgrade(),
            store: None,
            is_online: false,
            has_skills: false,
            is_shown: false,
            skills: None,
            reading: None,
            is_working: false,
            round: 0,
            sizing: Sizing::Pointer,
        }
    }

    fn for_setup(shell: &Entity<Shell>) -> Self {
        Self {
            setup: Some(Setup {
                wants: true,
                is_applying: false,
            }),
            ..Self::new(shell)
        }
    }

    pub(crate) fn set_store(&mut self, store: Option<Rc<dyn HostStore>>, cx: &mut Context<Self>) {
        self.store = store;
        self.skills = None;
        self.reading = None;
        self.is_working = false;
        self.round += 1;
        self.read(cx);
        cx.notify();
    }

    pub(crate) fn set_online(&mut self, is_online: bool, has_skills: bool, cx: &mut Context<Self>) {
        if (self.is_online, self.has_skills) != (is_online, has_skills) {
            (self.is_online, self.has_skills) = (is_online, has_skills);
            self.read(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_shown(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        self.is_shown = is_shown;
        self.read(cx);
    }

    pub(crate) const fn fit(&mut self, sizing: Sizing) {
        self.sizing = sizing;
    }

    /// Asks the daemon each time that somebody comes to the page.
    fn read(&mut self, cx: &mut Context<Self>) {
        if !(self.is_shown && self.is_online && self.has_skills) {
            self.reading = None;
            return;
        }
        let Some(store) = &self.store else { return };
        let skills = store.skills(cx);
        self.reading = Some(cx.spawn(async move |card, cx| {
            let skills = skills.await;
            let _ = card.update(cx, |card, cx| match skills {
                Ok(skills) => card.take(skills, cx),
                Err(_) => fail("Unable to check orchestration skills status.", cx),
            });
        }));
    }

    pub(crate) fn take(&mut self, skills: Skills, cx: &mut Context<Self>) {
        self.skills = Some(skills);
        cx.notify();
    }

    /// Installs or updates what is selected, or removes all. Tells whether the host has them then.
    fn work(&mut self, installs: bool, cx: &mut Context<Self>) -> Task<Option<bool>> {
        let Some(store) = &self.store else {
            return Task::ready(None);
        };
        let (done, problem) = if installs {
            let problem = "Unable to update orchestration skills.";
            (store.install_skills(cx), problem)
        } else {
            let problem = "Unable to uninstall orchestration skills.";
            (store.uninstall_skills(cx), problem)
        };
        self.is_working = true;
        cx.notify();
        let round = self.round;
        cx.spawn(async move |card, cx| {
            let done = done.await;
            let told = card.update(cx, |card, cx| {
                if card.round != round {
                    return None;
                }
                card.is_working = false;
                cx.notify();
                match done {
                    Ok(skills) => {
                        let are_installed = skills.are_installed();
                        card.take(skills, cx);
                        Some(are_installed)
                    }
                    Err(_) => {
                        fail(problem, cx);
                        None
                    }
                }
            });
            told.ok().flatten()
        })
    }

    fn work_if(question: Question, installs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let answer = ask(question, window, cx);
        cx.spawn(async move |card, cx| {
            if answer.await {
                let _ = card.update(cx, |card, cx| {
                    if !card.is_working {
                        card.work(installs, cx).detach();
                    }
                });
            }
        })
        .detach();
    }

    fn turn(&mut self, are_installed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if are_installed {
            Self::work_if(removal(), false, window, cx);
        } else {
            self.work(true, cx).detach();
        }
    }

    /// Brings the host in line with the switch of the first setup. Ends with whether that worked,
    /// or was not needed.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        let Some(setup) = self.setup.filter(|_| self.is_offered()) else {
            return Task::ready(true);
        };
        let wants = setup.wants && self.skills.as_ref().is_none_or(Skills::has_wanted);
        if self.skills.as_ref().map(Skills::are_installed) == Some(wants) {
            return Task::ready(true);
        }
        self.setup = Some(Setup {
            is_applying: true,
            ..setup
        });
        cx.notify();
        let agreed = (!wants).then(|| ask(removal(), window, cx));
        cx.spawn(async move |card, cx| {
            let may_go_on = match agreed {
                Some(answer) => answer.await,
                None => true,
            };
            let has_them = if may_go_on {
                match card.update(cx, |card, cx| card.work(wants, cx)) {
                    Ok(done) => done.await,
                    Err(_) => None,
                }
            } else {
                None
            };
            let _ = card.update(cx, |card, cx| {
                if let Some(setup) = &mut card.setup {
                    setup.is_applying = false;
                }
                cx.notify();
            });
            has_them == Some(wants)
        })
    }

    const fn is_offered(&self) -> bool {
        self.is_online && self.has_skills
    }

    fn choose(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(store), Some(skills)) = (self.store.clone(), self.skills.clone()) else {
            return;
        };
        let card = cx.weak_entity();
        let sheet = cx.new(|_| SkillSheet {
            draft: skills.selection.clone(),
            skills,
            store,
            card,
            is_saving: false,
            has_failed: false,
        });
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_sheet(names::SKILLS_SHEET, sheet, window, cx);
        });
    }

    fn row(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_working = self.is_working;
        let is_applying = self.setup.is_some_and(|setup| setup.is_applying);
        let may_work = !is_working && !is_applying && self.skills.is_some();
        let skills = self.skills.as_ref();
        let are_installed = skills.is_some_and(Skills::are_installed);
        let has_wanted = skills.is_some_and(Skills::has_wanted);
        let update = skills.and_then(Skills::update);
        let hint = match update {
            Some(_) => "Update available",
            None => "Install bundled help, plugin, and orchestration skills",
        };
        let update = update.map(|update| {
            let label = if is_working { "Working..." } else { "Update" };
            TextButton::new(names::UPDATE_SKILLS, label, Look::Outlined)
                .disabled(is_working || is_applying)
                .draw(self.sizing, window, cx)
                .on_click(Box::new(cx.listener(move |_, _, window, cx| {
                    let question = Question::new("Update Paseo skills?", update.clone(), "Update");
                    Self::work_if(question, true, window, cx);
                })))
        });
        let choose = TextButton::of_icon(names::CHOOSE_SKILLS, "Choose skills", Icon::Sliders)
            .disabled(!may_work)
            .draw(self.sizing, window, cx)
            .on_click(Box::new(cx.listener(|this, _, window, cx| {
                this.choose(window, cx);
            })));
        // With nothing chosen there is nothing to install.
        let is_on = match self.setup {
            Some(setup) => setup.wants && (skills.is_none() || has_wanted),
            None => are_installed,
        };
        let turn = cx.listener(move |this, _, window, cx| match &mut this.setup {
            Some(setup) => {
                setup.wants = !is_on;
                cx.notify();
            }
            None => this.turn(are_installed, window, cx),
        });
        let may_turn = may_work && (is_on || has_wanted);
        let turn = switch(
            names::SKILLS_SWITCH,
            TITLE,
            is_on,
            may_turn.then(|| Box::new(turn) as _),
            self.sizing,
            window,
            cx,
        );
        let controls = div().flex().items_center().gap_2();
        let controls = controls.children(update).child(choose).child(turn);
        row(
            (TITLE.into(), Some(hint.into())),
            (controls.into_any_element(), Room::Own),
            self.sizing,
            cx.theme(),
            window,
        )
    }

    fn unavailable(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let text = if self.is_online {
            "Update this host to manage orchestration skills"
        } else {
            "Connect to this host to manage orchestration skills"
        };
        let theme = cx.theme();
        let size = theme.font_sizes.sm;
        let text = div()
            .named(text_name(text))
            .text_size(size)
            .line_height(line(size, window))
            .text_color(theme.colors.foreground_muted)
            .child(text);
        card(theme)
            .p_4()
            .child(text)
            .named(names::SKILLS_UNAVAILABLE)
    }
}

fn fail(text: &'static str, cx: &mut gpui::App) {
    toast::show(Toast::error(text), cx);
}

impl Render for SkillsCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.setup.is_some() {
            return self.row(window, cx).into_any_element();
        }
        let content = if self.is_offered() {
            let row = self.row(window, cx);
            let card = rows([row], cx.theme()).named(names::SKILLS_CARD);
            card.into_any_element()
        } else {
            self.unavailable(window, cx).into_any_element()
        };
        let beside = Beside {
            end: Some(link(names::SKILLS_PAGE, "Skills", PAGE, None, window, cx)),
            ..Beside::default()
        };
        section_with("Skills", beside, content, cx.theme(), window).into_any_element()
    }
}

fn removal() -> Question {
    let text = "Removes all Paseo orchestration skills from ~/.agents, ~/.claude, ~/.codex, and ~/.gemini/config on this host.";
    Question::new("Uninstall Paseo skills?", text, "Uninstall")
}

/// The skills in the last step of the first setup.
#[derive(Clone)]
pub struct SkillsForSetup(pub(crate) Entity<SkillsCard>);

impl SkillsForSetup {
    pub fn new(shell: &Entity<Shell>, cx: &mut App) -> Self {
        Self(cx.new(|_| SkillsCard::for_setup(shell)))
    }

    pub(crate) fn set_store(&self, store: Option<Rc<dyn HostStore>>, cx: &mut App) {
        self.0.update(cx, |card, cx| card.set_store(store, cx));
    }

    pub(crate) fn set_online(&self, is_online: bool, has_skills: bool, cx: &mut App) {
        self.0
            .update(cx, |card, cx| card.set_online(is_online, has_skills, cx));
    }

    /// Whether the host lets clients manage its skills. Until then there is no row.
    pub fn are_offered(&self, cx: &App) -> bool {
        self.0.read(cx).is_offered()
    }

    /// The setup starts from its first step.
    pub fn begin(&self, cx: &mut App) {
        self.0.update(cx, |card, cx| {
            card.setup = Some(Setup {
                wants: true,
                is_applying: false,
            });
            card.set_shown(true, cx);
            cx.notify();
        });
    }

    /// Nothing more is asked of the host.
    pub fn end(&self, cx: &mut App) {
        self.0.update(cx, |card, cx| card.set_shown(false, cx));
    }

    pub fn row(&self, sizing: Sizing, cx: &mut App) -> AnyView {
        self.0.update(cx, |card, _| card.fit(sizing));
        self.0.clone().into()
    }

    /// Brings the host in line with the switch. Ends with whether that worked.
    pub fn apply(&self, window: &mut Window, cx: &mut App) -> Task<bool> {
        self.0.update(cx, |card, cx| card.apply(window, cx))
    }
}

/// Where a person chooses which skills a host has.
struct SkillSheet {
    /// As they were when it opened.
    skills: Skills,
    draft: Selection,
    store: Rc<dyn HostStore>,
    card: WeakEntity<SkillsCard>,
    is_saving: bool,
    has_failed: bool,
}

impl EventEmitter<Done> for SkillSheet {}

impl SkillSheet {
    fn save(&mut self, agreed: Vec<String>, window: &Window, cx: &mut Context<Self>) {
        let was_asked = !agreed.is_empty();
        let saved = self.store.select_skills(self.draft.clone(), agreed, cx);
        (self.is_saving, self.has_failed) = (true, false);
        cx.spawn_in(window, async move |sheet, cx| {
            let saved = saved.await;
            let _ = sheet.update_in(cx, |sheet, window, cx| {
                sheet.is_saving = false;
                match saved {
                    Ok(Saved::Done(skills)) => {
                        let _ = sheet.card.update(cx, |card, cx| card.take(skills, cx));
                        cx.emit(Done);
                    }
                    Ok(Saved::Deletes(skills)) if !was_asked => {
                        Self::ask_to_delete(skills, window, cx);
                    }
                    // Something else changed them again while the question was there.
                    Ok(Saved::Deletes(_)) => sheet.has_failed = true,
                    Err(_) => {
                        sheet.has_failed = true;
                        fail("Unable to save the orchestration skills selection.", cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ask_to_delete(skills: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!(
            "{} will be deleted from ~/.agents, ~/.claude, ~/.codex, and ~/.gemini/config on this host. Anything you added inside those skill folders is deleted too.",
            skills.join(", ")
        );
        let answer = ask(
            Question::new("Remove deselected skills?", text, "Remove"),
            window,
            cx,
        );
        cx.spawn_in(window, async move |sheet, cx| {
            if answer.await {
                let _ = sheet.update_in(cx, |sheet, window, cx| sheet.save(skills, window, cx));
            }
        })
        .detach();
    }

    fn all(&self, sizing: Sizing, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        const TITLE: &str = "All skills";
        let takes_all = self.draft == Selection::All;
        let turn = cx.listener(move |this, _, _, cx| {
            this.draft = if takes_all {
                this.skills.each()
            } else {
                Selection::All
            };
            cx.notify();
        });
        let turn = switch(
            names::ALL_SKILLS,
            TITLE,
            takes_all,
            (!self.is_saving).then(|| Box::new(turn) as _),
            sizing,
            window,
            cx,
        );
        let hint = "Keep every bundled skill installed, including ones added later.";
        row(
            (TITLE.into(), Some(hint.into())),
            (turn.into_any_element(), Room::Own),
            sizing,
            cx.theme(),
            window,
        )
    }

    fn skill(
        &self,
        name: &str,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let may_turn = self.draft != Selection::All && !self.is_saving;
        let own = name.to_owned();
        let turn = cx.listener(move |this, _, _, cx| {
            this.draft.turn(&own);
            cx.notify();
        });
        let title: SharedString = name.to_owned().into();
        let turn = switch(
            names::skill(name),
            title.clone(),
            self.draft.has(name),
            may_turn.then(|| Box::new(turn) as _),
            sizing,
            window,
            cx,
        );
        let turn = (turn.into_any_element(), Room::Own);
        row((title, None), turn, sizing, cx.theme(), window)
    }
}

impl Filling for SkillSheet {
    fn title(&self) -> SharedString {
        "Choose skills".into()
    }

    fn body(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let all = self.all(sizing, window, cx);
        let names = &self.skills.available;
        let each: Vec<_> = names
            .iter()
            .map(|name| self.skill(name, sizing, window, cx))
            .collect();
        let theme = cx.theme();
        let size = theme.font_sizes.sm;
        let text = |text: &'static str| {
            div()
                .named(text_name(text))
                .text_size(size)
                .line_height(line(size, window))
                .child(text)
        };
        let all = rows([all], theme).named(names::ALL_SKILLS_CARD);
        let each = if each.is_empty() {
            let none = text("This host bundles no skills.");
            let none = none.text_color(theme.colors.foreground_muted);
            card(theme).p_4().child(none)
        } else {
            rows(each, theme)
        };
        let each = each.named(names::EACH_SKILL_CARD);
        let problem = self.has_failed.then(|| {
            text("Could not save your skill selection.")
                .mt_1()
                .text_color(theme.colors.signals.status_danger)
        });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(all)
            .child(section("Bundled skills", each, theme, window).mb_0())
            .children(problem)
    }

    fn footer(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cancel = TextButton::new(names::CANCEL_SKILLS, "Cancel", Look::Second)
            .disabled(self.is_saving)
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(|_, _, _, cx| cx.emit(Done))));
        let label = if self.is_saving { "Saving..." } else { "Save" };
        let save = TextButton::new(names::SAVE_SKILLS, label, Look::Main)
            .running(self.is_saving)
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(|this, _, window, cx| {
                this.save(vec![], window, cx);
            })));
        div()
            .flex()
            .gap_3()
            .child(cancel.flex_1())
            .child(save.flex_1())
    }

    fn may_close(&self) -> bool {
        !self.is_saving
    }
}
