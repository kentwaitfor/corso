//! Texts with room for a few lines.

use corso_ui::clamped::clamped;
use corso_ui::content::{Choices, Lettering, Place, Plain, Selection, selectable};
use corso_ui::driver::Driver;
use corso_ui::names::{Name, Named};
use corso_ui::theme::{ActiveTheme, Preference};
use gpui::prelude::*;
use gpui::{Context, Entity, Pixels, Point, Render, SharedString, Window, div, point, px, size};

const TEXT: Name = Name::new("text");

struct Page(SharedString);

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = div().named(TEXT).w_full().line_height(px(20.));
        div()
            .w(px(200.))
            .child(text.child(clamped(self.0.clone(), 2)))
    }
}

fn height(text: &str) -> Pixels {
    let page = Page(text.to_owned().into());
    let area = size(px(400.), px(400.));
    let mut driver = Driver::open(area, Preference::Auto, |_, _| page);
    driver.find(&TEXT).expect("a text").size.height
}

#[test]
fn a_text_is_as_high_as_its_lines_up_to_the_most() {
    assert_eq!(height("short"), px(20.));
    assert_eq!(height("two\nlines"), px(40.));
    assert_eq!(height("and\nnow\nthree"), px(40.));
    let words = "words ".repeat(8);
    assert_eq!(height(&words), px(40.));
    assert_eq!(height(&words.repeat(9)), px(40.));
    assert_eq!(height(&"W".repeat(200)), px(40.));
}

struct Selected(Entity<Plain>, Entity<Selection>);

impl Render for Selected {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = div().named(TEXT).w_full().child(self.0.clone());
        let text = div().w(px(200.)).child(text);
        div().size_full().child(selectable(&self.1, text, cx))
    }
}

#[test]
fn a_shortened_text_gives_only_what_was_selected_of_it() {
    let whole = "words ".repeat(40);
    let text = whole.clone();
    let area = size(px(400.), px(400.));
    let mut driver = Driver::open(area, Preference::Auto, move |_, cx| {
        let lettering = Lettering {
            size: px(14.),
            line_height: px(20.),
            color: cx.theme().colors.foreground,
        };
        let selection = cx.new(Selection::new);
        let plain = cx.new(|cx| {
            Plain::new(&text, lettering, Choices::of(cx))
                .at_most(2)
                .selected_in(&selection, Place::default(), cx)
        });
        Selected(plain, selection)
    });
    let place = driver.find(&TEXT).expect("a text");
    assert_eq!(place.size.height, px(40.));
    let mut copied = |from: Point<Pixels>, to: Point<Pixels>| {
        driver.carry(from, to);
        driver.let_go(to);
        driver.press("secondary-c");
        let now = driver.update(|_, cx| cx.read_from_clipboard());
        now.and_then(|item| item.text())
            .expect("something was copied")
    };
    let start = place.origin + point(px(0.), px(10.));
    let first = copied(start, start + point(px(60.), px(0.)));
    assert!(first.len() > 3 && first.len() < 20 && whole.starts_with(&first));
    // To before the "…" and to after it.
    let second = copied(start, start + point(px(100.), px(20.)));
    assert!(second.len() > first.len() && second.len() < 70 && whole.starts_with(&second));
    let end = place.bottom_right() - point(px(0.), px(10.));
    assert_eq!(copied(start, end), whole);
}
