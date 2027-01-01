//! What the user chooses in the settings counts for the terminals that are open, too.

use corso_screens::Reading;
use corso_ui::theme::{FontSizes, set_font_sizes};

use super::*;

/// Terminal "t", which is open and shows what it has.
fn with_open_terminal() -> App {
    let mut app = App::open(WIDE);
    app.tell(vec![]);
    app.driver.click(&row("one"));
    app.list("one", &["t"]);
    app.show("t", granted("t"));
    app.settle();
    app
}

#[test]
fn a_terminal_keeps_as_many_lines_as_the_user_wants() {
    let mut app = with_open_terminal();
    assert_eq!(app.asked.scrollback.get(), Some(10_000));
    app.asked.take();

    let reading = Reading {
        scrollback: 500,
        ..Reading::default()
    };
    app.driver.update(|_, cx| reading.set(cx));
    app.settle();
    assert!(app.asked.take().contains(&"attach t".into()));
    assert_eq!(app.asked.scrollback.get(), Some(500));
    app.show("t", granted("t"));
    app.driver.type_text("x");
    assert_eq!(app.asked.take(), ["type t x"]);

    app.driver.update(|_, cx| reading.set(cx));
    app.settle();
    assert_eq!(app.asked.take(), [""; 0], "nothing is new");
}

#[test]
fn a_terminal_gets_the_size_of_code() {
    let mut app = with_open_terminal();
    app.asked.take();
    let sizes = FontSizes::new(14, 14, 20);
    app.driver.update(|_, cx| set_font_sizes(sizes, cx));
    app.settle();
    let told = app.asked.take();
    assert!(
        told.iter().any(|told| told.starts_with("resize t ")),
        "fewer cells have room: {told:?}"
    );
    assert!(!told.contains(&"attach t".into()));
}
