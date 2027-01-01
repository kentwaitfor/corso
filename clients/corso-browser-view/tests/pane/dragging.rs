//! Files that are dragged over a page, and what the pointer carries of one.

use std::io::Cursor;
use std::path::PathBuf;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use corso_browser_link::{Button, DragPicture, FileDrag, Held, PageAsk, PageTell, Point};
use image::{ImageFormat, Rgba, RgbaImage};

use crate::{BAR, Person, at};

fn files() -> Vec<PathBuf> {
    vec!["/files/one.txt".into(), "/files/two".into()]
}

fn drags(person: &Person) -> Vec<FileDrag> {
    let of_files = |ask| match ask {
        PageAsk::DragFiles { drag } => Some(drag),
        PageAsk::PointerMoved { .. } => panic!("the pointer has the files"),
        _ => None,
    };
    person
        .asked_of_page()
        .into_iter()
        .filter_map(of_files)
        .collect()
}

#[test]
fn files_are_dropped_on_the_page() {
    let mut person = Person::at(Some("localhost:3000"));
    // After a key, GPUI takes nothing to be under the mouse.
    person.driver.press("a");
    person.asked();
    person.driver.drag_files(files(), at(100., BAR + 50.));
    person.driver.move_files(at(120., BAR + 50.));
    person.driver.drop_files(at(120., BAR + 60.));
    let moved = Point { x: 120., y: 50. };
    let drags = drags(&person);
    let entered = FileDrag::Enter {
        at: Point { x: 100., y: 50. },
        files: files(),
    };
    assert_eq!(drags.first(), Some(&entered));
    assert!(drags.contains(&FileDrag::Move { at: moved }));
    let dropped = FileDrag::Drop {
        at: Point { x: 120., y: 60. },
    };
    assert_eq!(drags.last(), Some(&dropped));
}

#[test]
fn files_over_the_bar_or_out_of_the_window_are_not_for_the_page() {
    let mut person = Person::at(Some("localhost:3000"));
    person.asked();
    person.driver.drag_files(files(), at(100., BAR / 2.));
    person.driver.move_files(at(101., BAR / 2.));
    assert_eq!(drags(&person), []);
    person.driver.move_files(at(100., BAR + 50.));
    person.driver.move_files(at(100., BAR / 2.));
    assert_eq!(drags(&person).last(), Some(&FileDrag::Leave));
    person.driver.drop_files(at(100., BAR / 2.));
    assert_eq!(drags(&person), []);
    person.driver.drag_files(files(), at(100., BAR + 50.));
    person.driver.take_files_away();
    assert_eq!(drags(&person).last(), Some(&FileDrag::Leave));
}

#[test]
fn the_page_follows_the_pointer_while_it_carries_something() {
    let mut person = Person::at(Some("localhost:3000"));
    let bar = at(100., BAR / 2.);
    person
        .driver
        .carry(at(100., BAR + 50.), at(110., BAR + 50.));
    let png = BASE64_STANDARD.encode(png());
    let picture = DragPicture {
        png,
        width: 2.,
        height: 1.,
        at: Point { x: 1., y: 0. },
    };
    person.tells(PageTell::Carries {
        picture: Some(picture),
    });
    person.asked();
    person.driver.carry_on(bar);
    person.driver.let_go(bar);
    let outside = Point {
        x: 100.,
        y: -BAR / 2.,
    };
    let asked = person.asked_of_page();
    let moved = |ask: &PageAsk| matches!(ask, PageAsk::PointerMoved { at, .. } if *at == outside);
    assert!(asked.iter().any(moved), "{asked:?}");
    let let_go = PageAsk::Button {
        at: outside,
        button: Button::Left,
        pressed: false,
        clicks: 1,
        held: Held::default(),
    };
    assert_eq!(asked.last(), Some(&let_go));
}

fn png() -> Vec<u8> {
    let mut png = Cursor::new(Vec::new());
    let picture = RgbaImage::from_pixel(2, 1, Rgba([255, 0, 0, 255]));
    picture.write_to(&mut png, ImageFormat::Png).unwrap();
    png.into_inner()
}
