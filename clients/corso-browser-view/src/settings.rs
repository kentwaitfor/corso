//! The profiles in the settings of the app.

use corso_browser::{Profile, ProfileSlug};
use corso_ui::card::{
    Beside, Density, Room, Texts, line, opening_row, round, row_with, rows, section_with,
};
use corso_ui::control::{Control, Ring};
use corso_ui::icon::Icon;
use corso_ui::identity::{Identity, large_badge};
use corso_ui::layout::Sizing;
use corso_ui::loader::spinner_of;
use corso_ui::menu::{Entry, Item, Menu, MenuEvent, Opens};
use corso_ui::names::{Name, Named};
use corso_ui::question::{Question, ask};
use corso_ui::shell::Shell;
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, icon, radius};
use corso_ui::toast::{self, Toast};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Role, SharedString, Task, WeakEntity, Window, div, px};

use crate::names;
use crate::profile_sheet::ProfileSheet;
use crate::profiles::{DEFAULT, identity};
use crate::tabs::{BrowserEvent, BrowserTabs};

const ABOUT: &str = "Tabs using the same profile share sign-ins and site data";
const CLEAR: &str = "Clear data";
const CLEARING: &str = "Clearing...";

/// What an item of the menu of a profile does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Edit,
    Clear,
    Remove,
}

/// What is done with a profile, from the question about it on. There is only one at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Busy {
    Clears(ProfileSlug),
    Removes,
}

/// All profiles, with what can be done with them.
pub struct ProfileSettings {
    shell: WeakEntity<Shell>,
    tabs: Entity<BrowserTabs>,
    menu: Entity<Menu<Act>>,
    /// The profile that the menu belongs to.
    menu_of: Option<ProfileSlug>,
    busy: Option<Busy>,
    _doing: Task<()>,
}

impl ProfileSettings {
    pub fn new(
        shell: WeakEntity<Shell>,
        tabs: Entity<BrowserTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let menu = cx.new(|cx| Menu::new(names::ROW_MENU, Opens::BelowAtEnd, cx));
        cx.subscribe_in(&menu, window, Self::hear_menu).detach();
        cx.subscribe(&tabs, |_, _, event, cx| {
            // How many tabs there are, and the profiles.
            if let BrowserEvent::Changed(_) | BrowserEvent::Profiles = event {
                cx.notify();
            }
        })
        .detach();
        tabs.update(cx, |tabs, cx| tabs.read_profiles(cx));
        Self {
            shell,
            tabs,
            menu,
            menu_of: None,
            busy: None,
            _doing: Task::ready(()),
        }
    }

    fn hear_menu(
        &mut self,
        _: &Entity<Menu<Act>>,
        event: &MenuEvent<Act>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let MenuEvent::Chosen(act) = event else {
            return;
        };
        let Some(slug) = self.menu_of.clone() else {
            return;
        };
        match act {
            Act::Edit => {
                let tabs = self.tabs.read(cx);
                if let Some(profile) = tabs.profiles().get(&slug).cloned() {
                    self.open_sheet(Some(&profile), window, cx);
                }
            }
            Act::Clear => self.clear(slug, window, cx),
            Act::Remove => self.remove(slug, window, cx),
        }
    }

    /// Without a profile, it makes a new one.
    fn open_sheet(&self, profile: Option<&Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.tabs.clone();
        let sheet = cx.new(|cx| ProfileSheet::new(profile, tabs, window, cx));
        // Without a shell nobody sees this.
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_sheet(names::PROFILE_SHEET, sheet, window, cx);
        });
    }

    fn clear(&mut self, slug: ProfileSlug, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let profiles = self.tabs.read(cx).profiles();
        let question = match profiles.get(&slug).map(Profile::name) {
            Some(name) => Question::new(
                format!("Clear data for {name}?"),
                format!("Sites will be signed out and open tabs using {name} will reload."),
                CLEAR,
            ),
            None => Question::new(
                "Clear browser data?",
                "Sites will be signed out and open browser tabs will reload.",
                CLEAR,
            ),
        };
        let answer = ask(question, window, cx);
        self.busy = Some(Busy::Clears(slug.clone()));
        cx.notify();
        self._doing = cx.spawn(async move |own, cx| {
            if answer.await {
                let cleared = own.update(cx, |own, cx| {
                    own.tabs
                        .update(cx, |tabs, cx| tabs.clear_profile(&slug, cx))
                });
                // The window may be closed.
                let Ok(cleared) = cleared else { return };
                let toast = match cleared.recv().await {
                    Ok(true) => Toast::success("Browser data cleared"),
                    Ok(false) | Err(_) => Toast::error("Unable to clear browser data"),
                };
                cx.update(|cx| toast::show(toast, cx));
            }
            let _ = own.update(cx, Self::is_done);
        });
    }

    fn remove(&mut self, slug: ProfileSlug, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.tabs.read(cx);
        let name = tabs.profiles().get(&slug).map(Profile::name);
        let Some(name) = name.filter(|_| self.busy.is_none()).map(str::to_owned) else {
            return;
        };
        let text = "This permanently deletes its cookies, cache, and site data from disk.";
        let text = match tabs.count_with(&slug) {
            0 => text.to_owned(),
            count => format!("{text} {count} open browser tabs using this profile will close."),
        };
        let question = Question::new(format!("Remove profile {name}?"), text, "Remove");
        let answer = ask(question, window, cx);
        self.busy = Some(Busy::Removes);
        cx.notify();
        self._doing = cx.spawn(async move |own, cx| {
            if answer.await {
                let removed = own.update(cx, |own, cx| {
                    own.tabs
                        .update(cx, |tabs, cx| tabs.remove_profile(&slug, cx))
                });
                let Ok(removed) = removed else { return };
                let toast = match removed {
                    Ok(cleared) => {
                        // As in Paseo, the profile is gone, whatever is left of it.
                        let _ = cleared.recv().await;
                        Toast::success(format!("Removed {name}"))
                    }
                    Err(_) => Toast::error("Unable to remove browser profile"),
                };
                cx.update(|cx| toast::show(toast, cx));
            }
            let _ = own.update(cx, Self::is_done);
        });
    }

    fn is_done(&mut self, cx: &mut Context<Self>) {
        self.busy = None;
        cx.notify();
    }

    fn default_row(&self, sizing: Sizing, window: &Window, cx: &Context<Self>) -> AnyElement {
        let slug = ProfileSlug::default();
        let hint = match self.tabs.read(cx).count_with(&slug) {
            0 => "Used by new browser tabs".to_owned(),
            count => format!("Used by new browser tabs · {count} open"),
        };
        let clears = self.busy == Some(Busy::Clears(slug.clone()));
        let label = if clears { CLEARING } else { CLEAR };
        let button = TextButton::new(names::CLEAR_DEFAULT, label, Look::Outlined)
            .running(clears)
            .disabled(self.busy.is_some())
            .draw(sizing, window, cx)
            .on_click(Box::new(cx.listener(move |own, _, window, cx| {
                own.clear(slug.clone(), window, cx);
            })));
        let texts = Texts::new(DEFAULT, hint);
        let row = self.row(None, texts, button.into_any_element(), sizing, window, cx);
        row.named(names::row(&ProfileSlug::default()))
            .into_any_element()
    }

    fn named_row(
        &self,
        profile: &Profile,
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let slug = profile.slug();
        let clears = self.busy == Some(Busy::Clears(slug.clone()));
        let count = self.tabs.read(cx).count_with(slug);
        let texts = Texts {
            title: Some(profile.name().to_owned().into()),
            hint: (count > 0 && !clears).then(|| format!("{count} open").into()),
            note: clears.then(|| clearing(slug, window, cx)),
            ..Texts::default()
        };
        let menu = self.menu_button(profile, sizing, cx);
        let color = Some(identity(profile.color));
        let row = self.row(color, texts, menu, sizing, window, cx);
        row.named(names::row(slug)).into_any_element()
    }

    fn row(
        &self,
        color: Option<Identity>,
        texts: Texts,
        control: AnyElement,
        sizing: Sizing,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        // The texts start where the one of the last row does, whose icon is smaller.
        let badge = div().w(icon::MD).flex().justify_center().child(large_badge(
            Icon::UserRound,
            color,
            sizing,
            theme,
        ));
        let (badge, control) = (Some(badge.into_any_element()), (control, Room::Own));
        row_with(badge, texts, control, sizing, theme, window)
    }

    fn menu_button(&self, profile: &Profile, sizing: Sizing, cx: &Context<Self>) -> AnyElement {
        let (slug, colors) = (profile.slug().clone(), &cx.theme().colors);
        let is_own = self.menu_of.as_ref() == Some(&slug);
        let name = names::row_menu(&slug);
        let highlight = colors.interaction_highlight;
        let dots = Icon::EllipsisVertical.draw(icon::SM, sizing);
        let button = div()
            .named(name.clone())
            .role(Role::Button)
            .aria_label(format!("Actions for {}", profile.name()))
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::MD)
            .hover(move |button| button.bg(highlight))
            .child(dots.text_color(colors.foreground_muted));
        let button = Control::new(name, button, Ring::Inside(radius::MD))
            .inert(self.busy.is_some())
            .on_click(Box::new(cx.listener(move |own, _, window, cx| {
                own.menu_of = Some(slug.clone());
                own.menu.update(cx, |menu, cx| {
                    menu.show(entries(&slug), cx);
                    menu.toggle(window, cx);
                });
                cx.notify();
            })));
        div()
            .relative()
            // The dots stand at the edge, and what is around them hangs over.
            .mr(px(-6.))
            .child(button)
            .children(is_own.then(|| self.menu.clone()))
            .into_any_element()
    }

    fn add_row(&self, sizing: Sizing, window: &Window, cx: &Context<Self>) -> AnyElement {
        const LABEL: &str = "New profile";
        let theme = cx.theme();
        let (size, muted) = (theme.font_sizes.base, theme.colors.foreground_muted);
        let plus = Icon::Plus.draw(icon::MD, sizing).text_color(muted);
        let label = div()
            .text_size(size)
            .line_height(line(size, window))
            .text_color(muted)
            .child(LABEL);
        let add = cx.listener(|own, _, window, cx| own.open_sheet(None, window, cx));
        let row = opening_row(
            names::ADD_PROFILE,
            LABEL.into(),
            Some(plus.into_any_element()),
            Some(Box::new(add)),
            Density::Page(sizing),
            theme,
        );
        round(row(vec![label.into_any_element()]), (false, true)).into_any_element()
    }
}

fn clearing(slug: &ProfileSlug, window: &Window, cx: &Context<ProfileSettings>) -> AnyElement {
    let theme = cx.theme();
    let (size, muted) = (theme.font_sizes.sm, theme.colors.foreground_muted);
    div()
        .mt_1()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(size)
        .line_height(line(size, window))
        .text_color(muted)
        .child(spinner_of(names::row_spinner(slug), px(14.), muted))
        .child(CLEARING)
        .into_any_element()
}

fn entries(slug: &ProfileSlug) -> Vec<Entry<Act>> {
    let item = |act: &str, label: &'static str, drawing, does| {
        let name: Name = names::row_act(act, slug);
        Item::new(name, SharedString::from(label), does).icon_of(drawing, icon::SM)
    };
    vec![
        item("rename", "Edit", Icon::Pencil, Act::Edit).into(),
        item("clear", CLEAR, Icon::RotateCcw, Act::Clear).into(),
        Entry::Separator,
        item("remove", "Remove", Icon::Trash, Act::Remove)
            .destructive()
            .into(),
    ]
}

impl Render for ProfileSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = self.shell.upgrade();
        let sizing = shell.map_or(Sizing::Pointer, |shell| shell.read(cx).room(window).sizing);
        let profiles = self.tabs.read(cx).profiles().clone();
        let named = profiles.all().iter();
        let named = named.map(|profile| self.named_row(profile, sizing, window, cx));
        let all = [self.default_row(sizing, window, cx)];
        let all = all.into_iter().chain(named);
        let all: Vec<_> = all.chain([self.add_row(sizing, window, cx)]).collect();
        let theme = cx.theme();
        let card = rows(all, theme).named(names::PROFILES_CARD);
        let beside = Beside {
            info: Some((names::PROFILES_INFO, ABOUT)),
            ..Beside::default()
        };
        section_with("Browser profiles", beside, card, theme, window)
    }
}
