//! What a page looks like that a text describes.

use corso_content::markdown::prepare::{Growth, Options};
use corso_files::{FrontMatter, Page, front_matter};
use corso_html_preview::HtmlPreview;
use corso_ui::content::{
    Choices, Density, Enlarged, Followed, Hovered, KnownPlace, Lettering, Listing, Markdown,
    Picture, Place, Plain, Press, Reached, Rows, Selection, selectable,
};
use corso_ui::font::line_height;
use corso_ui::names::Named;
use corso_ui::scrollbar::Over;
use corso_ui::theme::{ActiveTheme, radius};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, Pixels, ScrollHandle, SharedString,
    Subscription, Window, div, point, px,
};

use super::{FileEvent, FileView, Location};
use crate::names;

/// The parts are not wider than this.
const READABLE: gpui::Pixels = px(820.);

/// Within the border of the table.
const INNER: gpui::Pixels = px(7.);

/// After all that is in the table above it.
const BODY: Place = Place {
    message: 1,
    part: 0,
};

/// A row of the table with what the start of the file says.
struct Entry {
    key: Entity<Plain>,
    value: Entity<Plain>,
}

pub struct Preview {
    text: String,
    scroll: ScrollHandle,
    selection: Entity<Selection>,
    kind: Kind,
}

enum Kind {
    Markdown {
        header: Vec<Entry>,
        body: Entity<Markdown>,
        _events: [Subscription; 4],
    },
    Html(Entity<HtmlPreview>),
    /// A page of the system needs the window, which is only there when it is drawn.
    HtmlUnseen(Choices, String),
    /// Nothing draws HTML on this system, so the source is there, as in Paseo on GPUI.
    HtmlSource(Entity<Listing>, ScrollHandle),
}

fn options(location: &Location) -> Options<'_> {
    Options {
        workspace: location.workspace.as_deref(),
        ..Options::default()
    }
}

fn density(is_narrow: bool) -> Density {
    Density {
        is_narrow,
        ..Density::default()
    }
}

impl Preview {
    pub fn new(
        page: Page,
        text: &str,
        location: &Location,
        (choices, is_narrow): (Choices, bool),
        known: Option<KnownPlace>,
        cx: &mut Context<FileView>,
    ) -> Self {
        let selection = cx.new(Selection::new);
        let scroll = ScrollHandle::new();
        let kind = match page {
            Page::Markdown => {
                let (header, body) = front_matter(text);
                let header = entries(&header, &choices, &selection, cx);
                let body = cx.new(|cx| {
                    let text = Markdown::new(body, options(location), choices, density(is_narrow))
                        .selected_in(&selection, BODY, cx);
                    match known {
                        Some(known) => text.known_places(known),
                        None => text,
                    }
                });
                let follow = cx.subscribe(&body, |_, _, event: &(Followed, Press), cx| {
                    let (link, press) = event.clone();
                    cx.emit(FileEvent::Followed(link, press));
                });
                let hover = cx.subscribe(&body, |_, _, Hovered(link), cx| {
                    cx.emit(FileEvent::Hovered(link.clone()));
                });
                let enlarge = cx.subscribe(&body, |_, _, picture: &Enlarged, cx| {
                    cx.emit(FileEvent::Enlarged(picture.clone()));
                });
                let handle = scroll.clone();
                let reach = cx.subscribe(&body, move |_, _, Reached(place): &Reached, cx| {
                    show(*place, &handle);
                    cx.notify();
                });
                Kind::Markdown {
                    header,
                    body,
                    _events: [follow, hover, enlarge, reach],
                }
            }
            Page::Html => Kind::HtmlUnseen(choices, location.path.clone()),
        };
        Self {
            text: text.to_owned(),
            scroll,
            selection,
            kind,
        }
    }

    /// To be called whenever it is drawn. What draws HTML can come later, such as a browser that can be downloaded.
    pub fn start(&mut self, window: &mut Window, cx: &mut App) {
        let unseen = match &self.kind {
            Kind::HtmlUnseen(choices, path) => Some((choices, path)),
            Kind::HtmlSource(..) => None,
            Kind::Markdown { .. } | Kind::Html(_) => return,
        };
        self.kind = match (HtmlPreview::new(&self.text, window, cx), unseen) {
            (Some(page), _) => Kind::Html(cx.new(|_| page)),
            (None, None) => return,
            (None, Some((choices, path))) => {
                let rows = Rows::file(&self.text, path, None);
                let listing = cx.new(|cx| {
                    Listing::new(rows, choices.clone()).selected_in(
                        &self.selection,
                        Place::default(),
                        cx,
                    )
                });
                Kind::HtmlSource(listing, ScrollHandle::new())
            }
        };
    }

    pub fn set_text(&mut self, text: &str, location: &Location, cx: &mut App) {
        if self.text == text {
            return;
        }
        text.clone_into(&mut self.text);
        match &mut self.kind {
            Kind::Markdown { header, body, .. } => {
                let (own, rest) = front_matter(text);
                *header = entries(&own, &Choices::of(cx), &self.selection, cx);
                body.update(cx, |body, cx| {
                    body.set_source(rest, Growth::Complete, options(location), cx);
                });
            }
            Kind::Html(page) => page.update(cx, |page, cx| page.show(text, cx)),
            Kind::HtmlUnseen(..) => {}
            Kind::HtmlSource(listing, _) => {
                let rows = Rows::file(text, &location.path, None);
                listing.update(cx, |listing, cx| listing.set_rows(rows, cx));
            }
        }
    }

    /// `family` is for the names at the start of a page.
    pub fn set_look(
        &mut self,
        choices: Choices,
        family: &SharedString,
        is_narrow: bool,
        cx: &mut App,
    ) {
        match &mut self.kind {
            Kind::Markdown { header, body, .. } => {
                let (key, value) = letterings(cx);
                let mut own = choices.clone();
                own.mono = family.clone();
                for entry in header {
                    let names = own.clone();
                    entry
                        .key
                        .update(cx, |text, cx| text.set_look(key, names, cx));
                    let values = choices.clone();
                    entry
                        .value
                        .update(cx, |text, cx| text.set_look(value, values, cx));
                }
                body.update(cx, |body, cx| {
                    body.set_look(choices, density(is_narrow), cx)
                });
            }
            Kind::Html(_) => {}
            Kind::HtmlUnseen(own, _) => *own = choices,
            Kind::HtmlSource(listing, _) => {
                listing.update(cx, |listing, cx| listing.set_look(choices, cx));
            }
        }
    }

    pub fn missing_pictures(&self, cx: &App) -> Vec<String> {
        match &self.kind {
            Kind::Markdown { body, .. } => body.read(cx).missing_pictures(),
            Kind::Html(_) | Kind::HtmlUnseen(..) | Kind::HtmlSource(..) => Vec::new(),
        }
    }

    pub fn set_picture(&self, source: &str, picture: Picture, cx: &mut App) {
        if let Kind::Markdown { body, .. } = &self.kind {
            body.update(cx, |body, cx| body.set_picture(source, picture, cx));
        }
    }

    pub fn draw(&self, is_narrow: bool, window: &Window, cx: &App) -> AnyElement {
        let (name, page) = match &self.kind {
            Kind::Markdown { header, body, .. } => {
                let table = (!header.is_empty()).then(|| table(header, cx));
                let frame = div()
                    .named(names::MARKDOWN)
                    .w_full()
                    .max_w(READABLE)
                    .px_2()
                    .children(table)
                    .child(body.clone());
                let gutter = div()
                    .w_full()
                    .py_4()
                    .map(|gutter| match is_narrow {
                        true => gutter.px_3(),
                        false => gutter.px_4(),
                    })
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(frame);
                (names::MARKDOWN_SCROLL, gutter)
            }
            Kind::Html(page) => return page.clone().into_any_element(),
            Kind::HtmlUnseen(..) => return gpui::Empty.into_any_element(),
            Kind::HtmlSource(listing, sideways) => {
                (names::HTML, html(listing, sideways, window, cx))
            }
        };
        let area = div()
            .named(name)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(page);
        let bar = Over::new("file-preview-bar", self.scroll.clone());
        let page = div().relative().size_full().child(area).child(bar);
        selectable(&self.selection, page, cx).into_any_element()
    }
}

/// Scrolls just as far as needed.
fn show(place: Bounds<Pixels>, scroll: &ScrollHandle) {
    let (seen, now) = (scroll.bounds(), scroll.offset());
    let above = (seen.top() - place.top()).max(px(0.));
    let below = (place.bottom() - seen.bottom()).max(px(0.));
    let by = if above > px(0.) { above } else { -below };
    scroll.set_offset(point(now.x, now.y + by));
}

fn html(listing: &Entity<Listing>, sideways: &ScrollHandle, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let size = theme.font_sizes.sm;
    let notice = div()
        .mb_2()
        .text_size(size)
        .line_height(line_height(size, window))
        .text_color(theme.colors.foreground_muted)
        .child("HTML rendering is not available in GPUI. Showing source.");
    let source = div()
        .id("file-html-source")
        .w_full()
        .flex()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(sideways)
        .p_3()
        .rounded(radius::LG)
        .bg(theme.colors.surface2)
        .child(div().flex_none().min_w_full().child(listing.clone()));
    div().w_full().child(notice).child(source)
}

/// Names and values come before the page.
fn entries(
    all: &[FrontMatter],
    choices: &Choices,
    selection: &Entity<Selection>,
    cx: &mut App,
) -> Vec<Entry> {
    let (key, value) = letterings(cx);
    let all = all.iter().enumerate().map(|(at, entry)| Entry {
        key: cx.new(|cx| {
            let place = Place {
                message: 0,
                part: 2 * at,
            };
            Plain::new(&entry.key, key, choices.clone())
                .code()
                .selected_in(selection, place, cx)
        }),
        value: cx.new(|cx| {
            let place = Place {
                message: 0,
                part: 2 * at + 1,
            };
            Plain::new(&entry.value, value, choices.clone()).selected_in(selection, place, cx)
        }),
    });
    all.collect()
}

/// Of the names and of the values.
fn letterings(cx: &App) -> (Lettering, Lettering) {
    let theme = cx.theme();
    let value = Lettering {
        size: theme.font_sizes.base,
        line_height: px(20.),
        color: theme.colors.foreground,
    };
    let key = Lettering {
        color: theme.colors.foreground_muted,
        ..value
    };
    (key, value)
}

fn table(entries: &[Entry], cx: &App) -> impl IntoElement {
    let colors = &cx.theme().colors;
    let rows = entries.iter().enumerate().map(|(at, entry)| {
        let cell = || div().px_3().py_2();
        let key = cell()
            .flex_none()
            .w(gpui::relative(0.3))
            .max_w(px(180.))
            .bg(colors.surface2)
            // It would cover the corners, which don't cut off anything in GPUI.
            .when(at == 0, |key| key.rounded_tl(INNER))
            .when(at + 1 == entries.len(), |key| key.rounded_bl(INNER))
            .child(entry.key.clone());
        let value = cell().flex_1().min_w_0().child(entry.value.clone());
        div()
            .flex()
            .when(at > 0, |row| row.border_t_1().border_color(colors.border))
            .child(key)
            .child(value)
    });
    div()
        .named(names::FRONT_MATTER)
        .mb_6()
        .overflow_hidden()
        .border_1()
        .border_color(colors.border)
        .rounded(radius::LG)
        .children(rows)
}
