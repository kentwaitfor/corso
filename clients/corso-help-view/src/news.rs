//! What is new in each release, in a sheet over the app.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use corso_changelog::{Release, Section, read};
use corso_content::markdown::prepare::{Destinations, Options};
use corso_ui::alert::{Alert, Kind, Size};
use corso_ui::button::{Place as Around, icon_button};
use corso_ui::card::{line, text_name};
use corso_ui::content::{Choices, Density, Followed, Markdown, Picture, Place, Press, Selection};
use corso_ui::content::{Lines, selectable};
use corso_ui::control::{Control, Tooltip};
use corso_ui::floating::Side;
use corso_ui::icon::Icon;
use corso_ui::layout::{Sizing, Viewport};
use corso_ui::loader::{SpinnerSize, spinner};
use corso_ui::names::Named;
use corso_ui::sheet::{Done, Filling};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::{ActiveTheme, radius};
use gpui::prelude::*;
use gpui::{
    App, Context, Div, Entity, EventEmitter, FontWeight, SharedString, Stateful, Subscription,
    Task, Window, div, px,
};

use crate::names;

const PAGE: &str = "https://paseo.sh/changelog";
/// How many releases are there at first, and how many come with each press.
const FIRST: usize = 5;
const MORE: usize = 10;
/// It comes from outside, so nothing in it leads to files.
const OPTIONS: Options<'static> = Options {
    workspace: None,
    commands: &[],
    sigils: &[],
    destinations: Destinations::Https,
    hides_svg: false,
};

/// Loads the changelog. `None` if that fails.
pub type LoadNews = Rc<dyn Fn(&mut App) -> Task<Option<String>>>;

enum Known {
    /// It is being loaded for the first time.
    Loading,
    Ready {
        text: String,
        releases: Rc<[Release]>,
    },
    Failed,
}

/// The notes about all releases. The app keeps them, so that they are there at once when the sheet
/// opens again.
pub struct ReleaseNotes {
    load: LoadNews,
    known: Known,
    _loading: Option<Task<()>>,
}

impl ReleaseNotes {
    pub const fn new(load: LoadNews) -> Self {
        Self {
            load,
            known: Known::Loading,
            _loading: None,
        }
    }

    /// Loads them again, because there may be a newer release than this app. What is known stays
    /// until then, and also if it fails.
    fn look(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.known, Known::Ready { .. }) {
            self.known = Known::Loading;
            cx.notify();
        }
        let loading = (self.load)(cx);
        self._loading = Some(cx.spawn(async move |notes, cx| {
            let text = loading.await;
            let _ = notes.update(cx, |notes, cx| notes.take(text, cx));
        }));
    }

    fn take(&mut self, loaded: Option<String>, cx: &mut Context<Self>) {
        if let (Known::Ready { text, .. }, Some(loaded)) = (&self.known, &loaded)
            && text == loaded
        {
            return;
        }
        let releases = loaded.as_deref().map(read).unwrap_or_default();
        match loaded {
            Some(text) if !releases.is_empty() => {
                let releases = releases.into();
                self.known = Known::Ready { text, releases };
            }
            _ if matches!(self.known, Known::Ready { .. }) => return,
            _ => self.known = Known::Failed,
        }
        cx.notify();
    }
}

/// A text by its release and its part of it. The highlights come first.
type At = (usize, usize);

struct Text {
    view: Entity<Markdown>,
    _heard: Subscription,
}

/// The sheet.
pub struct News {
    notes: Entity<ReleaseNotes>,
    /// Such as "0.22.4". The release with this version is marked.
    installed: SharedString,
    /// What the texts were made of.
    releases: Rc<[Release]>,
    shown: usize,
    /// The releases with highlights that show all changes too.
    opened: HashSet<usize>,
    texts: HashMap<At, Text>,
    selection: Entity<Selection>,
    _changed: Subscription,
}

impl EventEmitter<Done> for News {}

impl News {
    pub fn new(
        notes: Entity<ReleaseNotes>,
        installed: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        notes.update(cx, ReleaseNotes::look);
        let changed = cx.observe(&notes, |news, _, cx| news.take(cx));
        let mut news = Self {
            notes,
            installed: installed.into(),
            releases: Rc::new([]),
            shown: FIRST,
            opened: HashSet::new(),
            texts: HashMap::new(),
            selection: cx.new(Selection::new),
            _changed: changed,
        };
        news.take(cx);
        news
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        if let Known::Ready { releases, .. } = &self.notes.read(cx).known
            && !Rc::ptr_eq(releases, &self.releases)
        {
            self.releases = releases.clone();
            // The numbers are of other releases now.
            self.opened.clear();
            self.texts.clear();
        }
        cx.notify();
    }

    fn turn(&mut self, release: usize, cx: &mut Context<Self>) {
        if !self.opened.remove(&release) {
            self.opened.insert(release);
        }
        cx.notify();
    }

    fn markdown(
        &mut self,
        at: At,
        written: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Entity<Markdown> {
        let size = window.viewport_size();
        let density = Density {
            is_small: true,
            is_muted: false,
            is_narrow: Viewport::new(size.width.into(), size.height.into()).is_compact(),
        };
        let choices = Choices::of(cx);
        let selection = self.selection.clone();
        let text = self.texts.entry(at).or_insert_with(|| {
            let place = Place {
                message: at.0,
                part: at.1,
            };
            let view = cx.new(|cx| {
                let mut view = Markdown::new(written, OPTIONS, choices.clone(), density)
                    .lines(Lines::Joined)
                    .selected_in(&selection, place, cx);
                for picture in view.missing_pictures() {
                    // Its text stands for it. The changelog has had none so far.
                    view.set_picture(&picture, Picture::Unavailable, cx);
                }
                view
            });
            let heard = cx.subscribe(&view, |_, _, (link, press): &(Followed, Press), cx| {
                if matches!(press, Press::Click { .. }) {
                    cx.open_url(&link.url);
                }
            });
            Text {
                view,
                _heard: heard,
            }
        });
        text.view
            .update(cx, |view, cx| view.set_look(choices, density, cx));
        text.view.clone()
    }

    fn release(
        &mut self,
        at: usize,
        release: &Release,
        sizing: Sizing,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_open = self.opened.contains(&at);
        let has_highlights = !release.highlights.is_empty();
        let highlights =
            has_highlights.then(|| self.markdown((at, 0), &release.highlights, window, cx));
        let toggle = (has_highlights && !release.sections.is_empty()).then(|| {
            let label = if is_open {
                "Hide all changes"
            } else {
                "Show all changes"
            };
            let button = TextButton::new(names::all_changes(&release.version), label, Look::Bare);
            let button = button
                .draw(sizing, window, cx)
                .expanded(is_open)
                .on_click(Box::new(
                    cx.listener(move |news, _, _, cx| news.turn(at, cx)),
                ));
            // Its text begins where the highlights do.
            let room = match sizing {
                Sizing::Pointer => px(17.),
                Sizing::Touch => px(25.),
            };
            div().flex().ml(-room).child(button)
        });
        let sections = (!has_highlights || is_open).then(|| {
            let sections = release.sections.iter().enumerate();
            let sections =
                sections.map(|(part, own)| self.section((at, part + 1), own, window, cx));
            sections.collect::<Vec<_>>()
        });
        div()
            .named(names::release(&release.version))
            .flex()
            .flex_col()
            .gap_4()
            .child(self.heading(release, window, cx))
            .children(highlights)
            .children(toggle)
            .children(sections.into_iter().flatten())
    }

    fn heading(&self, release: &Release, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let (large, small) = (theme.font_sizes.lg, theme.font_sizes.sm);
        let muted = theme.colors.foreground_muted;
        let badge = (*release.version == *self.installed).then(|| {
            div()
                .named(text_name("Installed"))
                .flex_none()
                .px_2()
                .py(px(3.))
                .rounded(radius::FULL)
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.surface3)
                .text_size(small)
                .line_height(line(small, window))
                .text_color(muted)
                .child("Installed")
        });
        let day = release.day();
        let day = (!day.is_empty()).then(|| {
            div()
                .named(text_name(&day))
                .flex_none()
                .text_size(small)
                .line_height(line(small, window))
                .text_color(muted)
                .child(day)
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .min_w_0()
                    .text_size(large)
                    .line_height(line(large, window))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.colors.foreground)
                    .child(release.version.clone()),
            )
            .children(badge)
            .child(div().flex_1())
            .children(day)
    }

    fn section(
        &mut self,
        at: At,
        section: &Section,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = (!section.body.is_empty()).then(|| self.markdown(at, &section.body, window, cx));
        let theme = cx.theme();
        let small = theme.font_sizes.sm;
        let title = (!section.title.is_empty()).then(|| {
            div()
                .text_size(small)
                .line_height(line(small, window))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.colors.foreground_muted)
                .child(section.title.to_uppercase())
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(title)
            .children(body)
    }

    fn releases(&mut self, sizing: Sizing, window: &Window, cx: &mut Context<Self>) -> Div {
        let all = self.releases.clone();
        let shown = all.iter().enumerate().take(self.shown);
        let shown: Vec<_> = shown
            .map(|(at, release)| self.release(at, release, sizing, window, cx))
            .collect();
        let more = (all.len() > self.shown).then(|| {
            let more = TextButton::new(names::MORE_NEWS, "Show more", Look::Bare);
            let more = more.draw(sizing, window, cx);
            div()
                .flex()
                .justify_center()
                .child(more.on_click(Box::new(cx.listener(|news, _, _, cx| {
                    news.shown += MORE;
                    cx.notify();
                }))))
        });
        let list = div().flex().flex_col().gap_8().pb_4();
        let list = list.children(shown).children(more);
        div().child(selectable(&self.selection, list, cx))
    }

    fn failed(&self, sizing: Sizing, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let retry = TextButton::new(names::RETRY_NEWS, "Retry", Look::Outlined);
        let retry = retry.draw(sizing, window, cx);
        let retry = retry.on_click(Box::new(cx.listener(|news, _, _, cx| {
            news.notes.update(cx, ReleaseNotes::look);
        })));
        let alert = Alert::new(
            names::NO_NEWS,
            (Kind::Error, Size::Medium),
            "Unable to load the changelog",
            "Check your connection and try again.",
        );
        alert
            .actions(vec![retry.into_any_element()])
            .draw(window, cx)
    }
}

/// Takes all the room there is.
fn centered(child: impl IntoElement) -> Div {
    div()
        .flex_grow(1.)
        .min_h(px(160.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(child)
}

impl Filling for News {
    const COVERS: [f32; 2] = [0.85, 0.95];
    const WIDTH: gpui::Pixels = px(620.);
    const IS_TALL: bool = true;

    fn title(&self) -> SharedString {
        "What's new".into()
    }

    fn icon(&self) -> Option<Icon> {
        Some(Icon::Gift)
    }

    fn has_pale_icon(&self) -> bool {
        true
    }

    fn has_footer(&self) -> bool {
        false
    }

    fn header_actions(
        &mut self,
        sizing: Sizing,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Control> {
        let theme = cx.theme();
        let label = "Full changelog";
        let name = (names::NEWS_PAGE, label);
        let muted = theme.colors.foreground_muted;
        let open = icon_button(
            name,
            Icon::ExternalLink,
            muted,
            Around::Sheet,
            sizing,
            theme,
        )
        .tooltip(Tooltip::new(label, Side::Bottom))
        .on_click(Box::new(|_, _, cx| cx.open_url(PAGE)));
        vec![open]
    }

    fn body(
        &mut self,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        match self.notes.read(cx).known {
            Known::Loading => {
                let muted = cx.theme().colors.foreground_muted;
                centered(spinner(names::NEWS_LOADING, SpinnerSize::Large, muted))
            }
            Known::Failed => centered(self.failed(sizing, window, cx)),
            Known::Ready { .. } => self.releases(sizing, window, cx),
        }
    }
}
