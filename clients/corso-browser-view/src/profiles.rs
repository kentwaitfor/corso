//! The menu that chooses whose cookies and data the page uses, and makes a new place for them.

use std::rc::Rc;

use corso_browser::{ProfileColor, ProfileProblem, ProfileSlug, Profiles};
use corso_ui::icon::Icon;
use corso_ui::identity::{Choose, Identity, swatches};
use corso_ui::layout::Sizing;
use corso_ui::menu::{Entry, Item, Menu, MenuEvent, OpenedSubmenu, Opens, field_frame};
use corso_ui::text_field::{Kind, TextField, TextFieldEvent};
use corso_ui::theme::{ActiveTheme, icon};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, Keystroke, Subscription, WeakEntity, Window, div, px, size,
};
use uuid::Uuid;

use crate::names;
use crate::pane::BrowserPane;

const DEFAULT: &str = "Default";

pub(crate) const fn identity(color: ProfileColor) -> Identity {
    match color {
        ProfileColor::Violet => Identity::Violet,
        ProfileColor::Sky => Identity::Sky,
        ProfileColor::Emerald => Identity::Emerald,
        ProfileColor::Orange => Identity::Orange,
        ProfileColor::Pink => Identity::Pink,
        ProfileColor::Indigo => Identity::Indigo,
        ProfileColor::Teal => Identity::Teal,
        ProfileColor::Red => Identity::Red,
        ProfileColor::Amber => Identity::Amber,
        ProfileColor::Blue => Identity::Blue,
    }
}

const fn color(identity: Identity) -> ProfileColor {
    match identity {
        Identity::Violet => ProfileColor::Violet,
        Identity::Sky => ProfileColor::Sky,
        Identity::Emerald => ProfileColor::Emerald,
        Identity::Orange => ProfileColor::Orange,
        Identity::Pink => ProfileColor::Pink,
        Identity::Indigo => ProfileColor::Indigo,
        Identity::Teal => ProfileColor::Teal,
        Identity::Red => ProfileColor::Red,
        Identity::Amber => ProfileColor::Amber,
        Identity::Blue => ProfileColor::Blue,
    }
}

/// What people see of a profile. One that is not there any more looks like the default one.
pub(crate) fn look(slug: &ProfileSlug, profiles: &Profiles) -> (String, Option<Identity>) {
    match profiles.get(slug) {
        Some(profile) => (profile.name().into(), Some(identity(profile.color))),
        None => (DEFAULT.into(), None),
    }
}

/// What an item of the menu does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Does {
    Choose(ProfileSlug),
    Create,
}

pub(crate) struct ProfileMenu {
    pub(crate) menu: Entity<Menu<Does>>,
    form: Entity<Form>,
    _subscriptions: [Subscription; 3],
}

impl ProfileMenu {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<BrowserPane>) -> Self {
        let menu = cx.new(|cx| {
            Menu::new(names::PROFILE_MENU, Opens::BelowAtEnd, cx).most(size(px(f32::MAX), px(360.)))
        });
        let of_field = menu.downgrade();
        let form = cx.new(|cx| Form::new(of_field, window, cx));
        Self {
            _subscriptions: [
                cx.subscribe_in(&menu, window, BrowserPane::hear_profiles),
                cx.subscribe_in(
                    &menu,
                    window,
                    |pane, _, OpenedSubmenu(name): &OpenedSubmenu, window, cx| {
                        if *name == names::NEW_PROFILE {
                            pane.start_profile(window, cx);
                        }
                    },
                ),
                cx.subscribe_in(&form, window, |pane, _, event, window, cx| match event {
                    FormEvent::Changed => pane.fill_profiles(cx),
                    FormEvent::Submit => pane.create_profile(window, cx),
                }),
            ],
            menu,
            form,
        }
    }
}

impl BrowserPane {
    fn hear_profiles(
        &mut self,
        _: &Entity<Menu<Does>>,
        event: &MenuEvent<Does>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MenuEvent::Chosen(Does::Choose(slug)) => self.choose_profile(slug.clone(), cx),
            MenuEvent::Chosen(Does::Create) => self.create_profile(window, cx),
            MenuEvent::Opened => self.read_profiles(cx),
            MenuEvent::Closed => cx.notify(),
        }
    }

    pub(crate) fn read_profiles(&self, cx: &mut Context<Self>) {
        self.tabs.update(cx, |tabs, cx| tabs.read_profiles(cx));
        self.fill_profiles(cx);
        cx.notify();
    }

    fn choose_profile(&self, slug: ProfileSlug, cx: &mut Context<Self>) {
        self.tabs
            .update(cx, |tabs, cx| tabs.choose_profile(&self.id, slug, cx));
    }

    fn start_profile(&self, window: &mut Window, cx: &mut Context<Self>) {
        let color = identity(self.tabs.read(cx).profiles().next_color());
        self.profiles
            .form
            .update(cx, |form, cx| form.start(color, window, cx));
        self.fill_profiles(cx);
    }

    fn create_profile(&self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.profiles.form.read(cx);
        if !form.has_name(cx) {
            return;
        }
        let (name, color) = (form.field.read(cx).text().to_owned(), color(form.color));
        let random = Uuid::new_v4().simple().to_string()[..8].to_owned();
        let made = self.tabs.update(cx, |tabs, cx| {
            tabs.create_profile(&name, color, &random, cx)
        });
        match made {
            Ok(slug) => {
                self.choose_profile(slug, cx);
                self.profiles
                    .menu
                    .update(cx, |menu, cx| menu.close(window, cx));
            }
            Err(problem) => {
                self.profiles
                    .form
                    .update(cx, |form, _| form.problem = Some(problem));
            }
        }
        self.fill_profiles(cx);
    }

    /// Shows in the menu what there is now.
    pub(crate) fn fill_profiles(&self, cx: &mut Context<Self>) {
        let tabs = self.tabs.read(cx);
        let Some(browser) = tabs.get(&self.id) else {
            return;
        };
        let profiles = tabs.profiles();
        let chosen = profiles
            .get(browser.profile())
            .map(|profile| profile.slug());
        let default = ProfileSlug::default();
        let named = profiles.all().iter().map(|profile| profile.slug());
        let item = |slug: &ProfileSlug| {
            let (name, identity) = look(slug, profiles);
            let item = Item::new(names::profile(slug), name, Does::Choose(slug.clone()));
            let item = item.badge(Icon::UserRound, identity);
            item.chosen(chosen.unwrap_or(&default) == slug).into()
        };
        let mut entries: Vec<_> = std::iter::once(&default).chain(named).map(item).collect();
        entries.push(Entry::Separator);
        let new = Item::submenu(names::NEW_PROFILE, "New profile", self.new_profile(cx));
        entries.push(new.icon_of(Icon::Plus, icon::SM).only_by_press().into());
        self.profiles
            .menu
            .update(cx, |menu, cx| menu.show(entries, cx));
    }

    fn new_profile(&self, cx: &App) -> Vec<Entry<Does>> {
        let form = self.profiles.form.read(cx);
        let create = Item::new(names::CREATE_PROFILE, "Create profile", Does::Create);
        let create = create.stays_open().disabled(!form.has_name(cx));
        let mut entries = vec![
            Entry::Content(self.profiles.form.clone().into()),
            Entry::Separator,
            create.into(),
        ];
        let problem = form.problem.map(ProfileProblem::text);
        entries.extend(problem.map(|text| Entry::Problem(names::PROFILE_PROBLEM, text.into())));
        entries
    }
}

enum FormEvent {
    Changed,
    /// Return in the field.
    Submit,
}

/// The name and the color of a new profile.
struct Form {
    field: Entity<TextField>,
    color: Identity,
    problem: Option<ProfileProblem>,
    _heard: Subscription,
}

impl EventEmitter<FormEvent> for Form {}

impl Form {
    fn new(menu: WeakEntity<Menu<Does>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let on_key = move |key: &Keystroke, window: &mut Window, cx: &mut App| {
            let heard = menu.update(cx, |menu, cx| menu.hear_from_content(key, window, cx));
            heard.unwrap_or(false)
        };
        let field = cx.new(|cx| {
            let name = names::PROFILE_NAME;
            let field = TextField::new(name, "Profile name", Kind::Line, window, cx);
            let mut field = field.clear_placeholder().on_key(on_key);
            field.set_placeholder("Profile name", cx);
            field
        });
        Self {
            _heard: cx.subscribe(&field, Self::hear),
            field,
            color: Identity::Violet,
            problem: None,
        }
    }

    fn hear(&mut self, _: Entity<TextField>, event: &TextFieldEvent, cx: &mut Context<Self>) {
        match event {
            TextFieldEvent::Changed => {
                self.problem = None;
                cx.emit(FormEvent::Changed);
            }
            TextFieldEvent::Return => cx.emit(FormEvent::Submit),
            TextFieldEvent::Focused | TextFieldEvent::Blurred => cx.notify(),
            TextFieldEvent::Moved | TextFieldEvent::Pasted(_) => {}
        }
    }

    fn has_name(&self, cx: &App) -> bool {
        !self.field.read(cx).text().trim().is_empty()
    }

    /// Nothing is written there yet, and the keyboard goes there.
    fn start(&mut self, color: Identity, window: &mut Window, cx: &mut Context<Self>) {
        self.color = color;
        self.problem = None;
        self.field.update(cx, |field, cx| {
            field.set_text("", window, cx);
            field.focus(window, cx);
        });
        cx.notify();
    }
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = cx.weak_entity();
        let choose: Choose = Rc::new(move |color, _, cx| {
            // It is there, because somebody pressed something in it.
            let _ = form.update(cx, |form, cx| {
                form.color = color;
                cx.notify();
            });
        });
        let name = names::PROFILE_COLORS;
        let colors = swatches(
            name,
            self.color,
            false,
            &choose,
            Sizing::Pointer,
            cx.theme(),
        );
        div()
            .flex()
            .flex_col()
            .child(field_frame(&self.field, Sizing::Pointer, window, cx))
            // Where the texts of the rows begin.
            .child(div().px(px(13.)).py_2().child(colors))
    }
}
