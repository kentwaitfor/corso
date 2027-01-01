//! The dialog and the sheet around the steps.

use std::collections::HashMap;

use corso_devices_view::{Devices, ways_for_setup};
use corso_settings_view::{Choices, SkillsForSetup, command_row, theme_tiles};
use corso_setup::{Failure, Host, Open, Setup, State, Step, Steps, Suggestion, Suggestions, Visit};
use corso_ui::ago::ago;
use corso_ui::card::rows;
use corso_ui::content::Picture;
use corso_ui::layout::{Sizing, Viewport};
use corso_ui::names::Named;
use corso_ui::sheet::{self, Done, Filling};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::ActiveTheme;
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, Context, Div, Entity, EventEmitter, Pixels, ScrollHandle,
    SharedString, Task, Window, div, px,
};
use jiff::{Timestamp, Zoned};

use crate::rail::rail;
use crate::steps::Icons;
use crate::suggested::suggested;
use crate::{names, steps};

/// What the setup needs from the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupEvent {
    /// To be shown in a sheet with the name [`names::SETUP`].
    Opened,
    /// The user wants to add a project, in a sheet over this one.
    AddProject,
    /// The user wants these folders as projects, one after the other. [`FirstSetup::folders_added`]
    /// hears how that went.
    AddFolders { roots: Vec<String>, visit: Visit },
    /// The person made these choices. [`FirstSetup::applied`] hears how that went.
    Apply { wanted: Wanted, visit: Visit },
    /// The user is done with it, and wants to see it no more.
    Completed,
}

/// What the last step asks. All of it is on at first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    /// Agents should get Paseo's tools.
    pub tools: bool,
    /// The command `corso` should be in the terminals of this computer. None if the app has none.
    pub command: Option<bool>,
}

/// The setup of this start of the app.
pub struct FirstSetup {
    setup: Setup,
    choices: Entity<Choices>,
    /// The list of them, which opens each in a sheet over this one.
    providers: AnyView,
    skills: SkillsForSetup,
    /// The folders of the daemon's projects.
    projects: Vec<SharedString>,
    /// None as long as the daemon is not known to have any.
    suggestions: Option<Suggestions>,
    icons: Icons,
    /// Draws the times of the suggestions again.
    tick: Option<Task<()>>,
    wanted: Wanted,
    is_applying: bool,
    /// How a phone gets to the host.
    devices: Entity<Devices>,
    /// Whether the window is as narrow as a phone.
    is_narrow: bool,
    /// The last step that was open. It is still to see while the sheet leaves.
    shown: Option<Open>,
    /// It did not open by itself.
    was_asked_for: bool,
    /// From its opening until the app hears of its end.
    is_running: bool,
    scroll: ScrollHandle,
}

impl EventEmitter<SetupEvent> for FirstSetup {}
impl EventEmitter<Done> for FirstSetup {}

impl FirstSetup {
    /// `was_completed` tells whether the user was done with it at an earlier start.
    pub fn new(
        was_completed: bool,
        choices: Entity<Choices>,
        providers: AnyView,
        (skills, devices): (SkillsForSetup, Entity<Devices>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_window_bounds(window, |this, window, _| {
            this.is_narrow = is_compact(window);
        })
        .detach();
        Self {
            setup: Setup::new(was_completed),
            choices,
            providers,
            skills,
            projects: vec![],
            suggestions: None,
            icons: Icons::new(),
            tick: None,
            wanted: Wanted {
                tools: true,
                command: None,
            },
            is_applying: false,
            devices,
            is_narrow: is_compact(window),
            shown: None,
            was_asked_for: false,
            is_running: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self.setup.state(), State::Open(_))
    }

    /// Whether it may still open by itself.
    pub fn is_deciding(&self) -> bool {
        self.setup.state() == State::Deciding
    }

    /// Hears what is known of the daemon, and opens if it is new.
    pub fn look_at(&mut self, host: Host, cx: &mut Context<Self>) {
        let was_open = self.is_open();
        self.setup.look_at(host, self.steps());
        if !was_open && self.is_open() {
            self.begin(cx);
        }
    }

    /// Opens it at its first step.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        self.setup.reopen(self.steps());
        self.was_asked_for = true;
        self.begin(cx);
    }

    /// Goes to a step of the open setup.
    pub fn go_to(&mut self, step: Step, cx: &mut Context<Self>) {
        self.change(|setup| setup.go_to(step), cx);
    }

    const fn steps(&self) -> Steps {
        if self.is_narrow {
            Steps::WithoutPhone
        } else {
            Steps::All
        }
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.wanted = Wanted {
            tools: true,
            command: self.wanted.command.map(|_| true),
        };
        self.is_applying = false;
        self.suggestions = None;
        self.skills.begin(cx);
        self.scroll = ScrollHandle::new();
        self.moved(cx);
        cx.emit(SetupEvent::Opened);
    }

    /// The app has a command to put into the terminals of this computer.
    pub fn offer_command(&mut self) {
        self.wanted.command = Some(true);
    }

    pub fn set_projects(&mut self, projects: Vec<SharedString>, cx: &mut Context<Self>) {
        if self.projects != projects {
            self.projects = projects;
            self.tell_projects();
            cx.notify();
        }
    }

    fn tell_projects(&mut self) {
        if let Some(suggestions) = &mut self.suggestions {
            suggestions.set_projects(self.projects.iter().map(ToString::to_string));
        }
    }

    /// The daemon knows in which folders the user worked. `now` decides which of them are recent.
    /// Nothing happens if it did that already since the setup opened.
    pub fn suggest(&mut self, now: Timestamp, cx: &mut Context<Self>) {
        if self.suggestions.is_none() {
            self.suggestions = Some(Suggestions::new(now));
            self.tell_projects();
            cx.notify();
        }
    }

    /// Takes the providers of the daemon, and tells which of them are to be asked for folders.
    pub fn set_suggesting(
        &mut self,
        providers: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        cx.notify();
        let suggestions = self.suggestions.as_mut();
        suggestions.map_or_else(Vec::new, |own| own.set_providers(providers))
    }

    /// What one of them answered.
    pub fn suggested(&mut self, provider: &str, found: Vec<Suggestion>, cx: &mut Context<Self>) {
        if let Some(suggestions) = &mut self.suggestions {
            suggestions.answer(provider, found);
            cx.notify();
        }
    }

    /// The icon that the daemon found in a folder.
    pub fn set_icon(&mut self, root: String, icon: Picture, cx: &mut Context<Self>) {
        self.icons.insert(root, icon);
        cx.notify();
    }

    /// What came of [`SetupEvent::AddFolders`]: those that could not be added. It goes on if that
    /// worked for all.
    pub fn folders_added(
        &mut self,
        visit: Visit,
        failures: HashMap<String, Failure>,
        cx: &mut Context<Self>,
    ) {
        // The setup may have been closed and opened again meanwhile.
        let own = self.suggestions.as_mut().filter(|own| own.is_adding());
        if own.is_some_and(|own| own.added(failures)) {
            self.setup.next(visit);
        }
        self.moved(cx);
    }

    /// What came of [`SetupEvent::Apply`]. It goes on if that worked.
    pub fn applied(&mut self, visit: Visit, has_worked: bool, cx: &mut Context<Self>) {
        self.is_applying = false;
        if has_worked {
            self.setup.next(visit);
        }
        self.moved(cx);
    }

    /// The setup may be on another step, or over.
    fn moved(&mut self, cx: &mut Context<Self>) {
        match self.setup.state() {
            State::Open(open) => (self.shown, self.is_running) = (Some(open), true),
            State::Hidden if self.is_running => {
                self.is_running = false;
                self.skills.end(cx);
                cx.emit(Done);
                cx.emit(SetupEvent::Completed);
            }
            State::Hidden | State::Deciding => {}
        }
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut Setup), cx: &mut Context<Self>) {
        change(&mut self.setup);
        self.moved(cx);
    }

    fn go_on(&mut self, cx: &mut Context<Self>) {
        let State::Open(open) = self.setup.state() else {
            return;
        };
        if open.step() == Step::Orchestration {
            self.is_applying = true;
            cx.emit(SetupEvent::Apply {
                wanted: self.wanted,
                visit: open.visit(),
            });
            cx.notify();
        } else if let Some(suggestions) = self.chosen_folders(open).filter(|own| !own.is_adding()) {
            let roots = suggestions.add();
            let visit = open.visit();
            cx.emit(SetupEvent::AddFolders { roots, visit });
            cx.notify();
        } else {
            self.change(|setup| setup.next(open.visit()), cx);
        }
    }

    /// The suggestions, if the button of this step is there to add some.
    fn chosen_folders(&mut self, open: Open) -> Option<&mut Suggestions> {
        let is_there = open.step() == Step::Projects;
        let suggestions = self.suggestions.as_mut().filter(|_| is_there);
        // Rows leave as they are added, so there may be none left meanwhile.
        suggestions.filter(|own| own.is_adding() || !own.checked().is_empty())
    }

    /// Draws again as soon as one of the times is not true any more.
    fn follow_time(&mut self, cx: &Context<Self>) {
        let now = Zoned::now();
        let offers = self.suggestions.iter().flat_map(Suggestions::offers);
        let used = offers.filter_map(|offer| offer.suggestion.used_at());
        let next = used.filter_map(|used| ago(used, &now).1).min();
        self.tick = next.map(|rest| {
            let timer = cx.background_executor().timer(rest);
            cx.spawn(async move |setup, cx| {
                timer.await;
                let _ = setup.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// The open step, with its title.
    fn step(
        &self,
        open: Open,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let content = match open.step() {
            Step::Appearance => {
                theme_tiles(&self.choices, is_compact(window), window, cx).into_any_element()
            }
            Step::Providers => self.providers.clone().into_any_element(),
            Step::Projects => self.projects(sizing, window, cx),
            Step::Orchestration => self.orchestration(sizing, window, cx).into_any_element(),
            Step::Phone => ways_for_setup(&self.devices, sizing, window, cx).into_any_element(),
        };
        div()
            .named(names::PANE)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(steps::heading(open.step(), window, cx))
                    .child(content),
            )
    }

    fn orchestration(&self, sizing: Sizing, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let may_turn = !self.is_applying;
        let Wanted { tools, command } = self.wanted;
        let turn = cx.listener(move |this, _, _, cx| {
            this.wanted.tools = !tools;
            cx.notify();
        });
        let turn = may_turn.then(|| Box::new(turn) as _);
        let tools = steps::tools_row(tools, turn, sizing, window, cx);
        let command = command.map(|is_on| {
            let turn = cx.listener(move |this, _, _, cx| {
                this.wanted.command = Some(!is_on);
                cx.notify();
            });
            let turn = may_turn.then(|| Box::new(turn) as _);
            command_row(names::COMMAND_LINE, is_on, turn, sizing, window, cx)
        });
        let skills = self.skills.are_offered(cx);
        let skills = skills.then(|| div().child(self.skills.row(sizing, cx)));
        rows([tools].into_iter().chain(skills).chain(command), cx.theme())
    }

    fn projects(&self, sizing: Sizing, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let add = steps::add_project(sizing, window, cx).on_click(Box::new(
            cx.listener(|_, _, _, cx| cx.emit(SetupEvent::AddProject)),
        ));
        let has_projects = !self.projects.is_empty();
        let own = cx.weak_entity();
        let turn = |root: String| {
            let own = own.clone();
            Box::new(move |_: &_, _: &mut Window, cx: &mut App| {
                let _ = own.update(cx, |this, cx| {
                    if let Some(suggestions) = &mut this.suggestions {
                        suggestions.turn(&root);
                        cx.notify();
                    }
                });
            }) as _
        };
        let suggested = self
            .suggestions
            .as_ref()
            .map(|own| suggested(own, &self.icons, turn, sizing, window, cx));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().flex().child(add))
            .when(has_projects, |step| {
                step.child(steps::added(
                    &self.projects,
                    &self.icons,
                    sizing,
                    window,
                    cx,
                ))
            })
            .children(suggested)
            .into_any_element()
    }

    /// The row of buttons.
    fn actions(&mut self, open: Open, sizing: Sizing, window: &Window, cx: &Context<Self>) -> Div {
        let usual = if open.is_last() { "Finish" } else { "Continue" };
        let (label, is_adding) = self
            .chosen_folders(open)
            .map_or((usual.into(), false), |own| {
                let label = match own.checked().len() {
                    _ if own.is_adding() => "Adding…".into(),
                    1 => "Add 1 project".into(),
                    count => format!("Add {count} projects").into(),
                };
                (label, own.is_adding())
            });
        let button = |name, label: SharedString, look| {
            let is_busy = name == names::CONTINUE && (self.is_applying || is_adding);
            let button = TextButton::new(name, label, look).running(is_busy);
            button.draw(sizing, window, cx)
        };
        let skip = (!open.is_last()).then(|| {
            button(names::SKIP, "Skip setup".into(), Look::Outlined).on_click(Box::new(
                cx.listener(|this, _, _, cx| this.change(Setup::complete, cx)),
            ))
        });
        let back = (!open.is_first()).then(|| {
            button(names::BACK, "Back".into(), Look::Second).on_click(Box::new(
                cx.listener(|this, _, _, cx| this.change(Setup::back, cx)),
            ))
        });
        let go_on = button(names::CONTINUE, label, Look::Main)
            .on_click(Box::new(cx.listener(|this, _, _, cx| this.go_on(cx))));
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().children(skip))
            .child(div().flex().gap_2().children(back).child(go_on))
    }
}

fn is_compact(window: &Window) -> bool {
    let size = window.viewport_size();
    Viewport::new(size.width.into(), size.height.into()).is_compact()
}

impl Filling for FirstSetup {
    const COVERS: [f32; 2] = [0.92, 0.92];
    const WIDTH: Pixels = px(880.);
    const HEIGHT: Option<Pixels> = Some(px(640.));
    const IS_BARE: bool = true;
    /// Behind the ones for a provider and for adding a project.
    const STAYS_BEHIND: bool = true;
    const VANISHES: bool = true;

    fn title(&self) -> SharedString {
        "Corso".into()
    }

    fn shows_focus(&self) -> bool {
        !self.was_asked_for
    }

    fn subtitle(&self, _: Sizing, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let open = self.shown?;
        let (at, all) = (open.index() + 1, open.steps().len());
        Some(sheet::subtitle(format!("Step {at} of {all}"), window, cx))
    }

    fn body(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let around = div().flex_1().min_h_0().flex();
        let Some(open) = self.shown else {
            return around;
        };
        if open.step() == Step::Projects {
            self.follow_time(cx);
        }
        let step = self.step(open, sizing, window, cx);
        let pane = div().flex_1().min_w_0().flex().flex_col().child(step);
        if is_compact(window) {
            return around.child(pane);
        }
        let go_to = |step| {
            let go = cx.listener(move |this: &mut Self, _: &_, _: &mut Window, cx| {
                this.go_to(step, cx);
            });
            Box::new(go) as _
        };
        let rail = rail(open, go_to, window, cx);
        let actions = div()
            .flex_none()
            .px_6()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().colors.border)
            .child(self.actions(open, sizing, window, cx));
        around.child(rail).child(pane.child(actions))
    }

    fn footer(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let actions = self
            .shown
            .map(|open| self.actions(open, sizing, window, cx));
        div().children(actions)
    }

    fn scroll(&self) -> Option<ScrollHandle> {
        Some(self.scroll.clone())
    }

    /// Closing it is the same as skipping it.
    fn left(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.change(Setup::complete, cx);
    }
}
