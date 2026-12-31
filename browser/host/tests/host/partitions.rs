//! Pages that keep their cookies and data apart from others.

use corso_browser_link::{Ask, PageAsk, PageId, PageTell};
use serde_json::json;

use crate::program::{Program, serve};

const ONE: PageId = PageId(1);
const TWO: PageId = PageId(2);
const THREE: PageId = PageId(3);

const WORK: Option<&str> = Some("profile-work");
const HOME: Option<&str> = Some("profile-home");

const KEEP: &str = "document.cookie = 'who=work; max-age=9999'; localStorage.who = 'work'; 0";
const KEPT: &str = "[document.cookie, localStorage.who ?? null]";

fn open(program: &mut Program, partition: Option<&str>, page: PageId, address: &str) {
    program.open_in(partition, page, address);
    program.loaded(page);
}

#[test]
fn each_has_its_own_cookies_and_data() {
    let mut program = Program::start(&[]);
    let at = format!(
        "http://127.0.0.1:{}/",
        serve("<!doctype html><title>Who</title>")
    );
    open(&mut program, WORK, ONE, &at);
    program.run(ONE, KEEP).unwrap();
    for (page, partition) in [(TWO, None), (THREE, HOME)] {
        open(&mut program, partition, page, &at);
        assert_eq!(program.run(page, KEPT), Ok(json!(["", null])));
    }
    let another = PageId(4);
    open(&mut program, WORK, another, &at);
    assert_eq!(program.run(another, KEPT), Ok(json!(["who=work", "work"])));
    assert!(program.data.join("data/profile-work").is_dir());
}

#[test]
fn they_are_kept_when_the_program_starts_again() {
    let mut program = Program::start(&[]);
    let at = format!(
        "http://127.0.0.1:{}/",
        serve("<!doctype html><title>Who</title>")
    );
    open(&mut program, WORK, ONE, &at);
    program.run(ONE, KEEP).unwrap();
    let mut program = program.start_again();
    open(&mut program, WORK, ONE, &at);
    assert_eq!(program.run(ONE, KEPT), Ok(json!(["who=work", "work"])));
    open(&mut program, None, TWO, &at);
    assert_eq!(program.run(TWO, KEPT), Ok(json!(["", null])));
}

#[test]
fn a_window_of_a_page_shares_its_place() {
    let mut program = Program::start(&[]);
    let at = format!(
        "http://127.0.0.1:{}/",
        serve("<!doctype html><title>Who</title>")
    );
    open(&mut program, WORK, ONE, &at);
    program.run(ONE, KEEP).unwrap();
    program
        .run(
            ONE,
            &format!("open('{at}', 'other', 'width=300,height=200'); 0"),
        )
        .unwrap();
    let popup = program.wait_of(ONE, "a window", |tell| match tell {
        PageTell::Popup { page, .. } => Some(*page),
        _ => None,
    });
    program.becomes(popup, "document.title", "Who");
    assert_eq!(program.run(popup, KEPT), Ok(json!(["who=work", "work"])));
}

#[test]
fn it_leaves_while_a_place_is_made_ready() {
    let mut program = Program::start(&[]);
    program.open_in(WORK, ONE, "about:blank");
    program.open_in(WORK, TWO, "about:blank");
    program.of(ONE, PageAsk::Close);
    program.ask(&Ask::Quit);
    let programs = program.programs();
    assert_eq!(program.is_gone(&programs).to_string(), "exit status: 0");
}
