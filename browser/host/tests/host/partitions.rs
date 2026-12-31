//! Pages that keep their cookies and data apart from others.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use corso_browser_link::{Ask, PageAsk, PageId, PageTell};
use serde_json::json;

use crate::program::{Folder, Program, folder, path, serve};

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

/// Whether the cookie of [`KEEP`] is written down in this profile.
fn has_cookie(profile: &Path) -> bool {
    let places = ["Cookies", "Network/Cookies"].map(|name| profile.join(name));
    let kept = places.iter().find_map(|place| fs::read(place).ok());
    kept.is_some_and(|kept| kept.windows(9).any(|part| part == b"127.0.0.1"))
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
    assert!(has_cookie(&program.data.join("data/profile-work")));
    assert!(!has_cookie(&program.data.join("data/Default")));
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

/// A Mac's own folder for temporary files is behind one.
#[test]
fn they_are_kept_behind_a_link() {
    let own = folder();
    fs::create_dir(own.join("real")).unwrap();
    symlink(own.join("real"), own.join("data")).unwrap();
    let mut program = Program::start_in(own, &path(), &[]).ready();
    let at = format!(
        "http://127.0.0.1:{}/",
        serve("<!doctype html><title>Who</title>")
    );
    open(&mut program, WORK, ONE, &at);
    program.run(ONE, KEEP).unwrap();
    let mut program = program.start_again();
    assert!(has_cookie(&program.data.join("real/profile-work")));
    open(&mut program, WORK, ONE, &at);
    assert_eq!(program.run(ONE, KEPT), Ok(json!(["who=work", "work"])));
}

fn is_refused(program: &mut Program, page: PageId) {
    let mut next = || {
        program.wait_of(page, "its end", |tell| match tell {
            PageTell::LoadFailed { .. } | PageTell::Closed => Some(tell.clone()),
            tell => panic!("it opened: {tell:?}"),
        })
    };
    let (address, reason) = (String::new(), "Unable to open browser profile".into());
    assert_eq!(
        next(),
        PageTell::LoadFailed {
            address,
            reason,
            number: -2
        }
    );
    assert_eq!(next(), PageTell::Closed);
}

/// What pages there may do would not be refused, and nothing would be kept.
#[test]
fn no_page_opens_where_there_can_be_no_profile() {
    let at = format!(
        "http://127.0.0.1:{}/",
        serve("<!doctype html><title>Who</title>")
    );
    let spoil: [fn(&Path); 2] = [
        |place| fs::write(place, "not a folder").unwrap(),
        |place| {
            fs::create_dir(place).unwrap();
            fs::set_permissions(place, Permissions::from_mode(0o500)).unwrap();
        },
    ];
    let repair: [fn(&Path); 2] = [
        |place| fs::remove_file(place).unwrap(),
        |place| fs::set_permissions(place, Permissions::from_mode(0o700)).unwrap(),
    ];
    for (spoil, repair) in spoil.into_iter().zip(repair) {
        let own: Folder = folder();
        let place = own.join("data/profile-work");
        fs::create_dir(own.join("data")).unwrap();
        spoil(&place);
        let mut program = Program::start_in(own, &path(), &[]).ready();
        for page in [ONE, TWO] {
            program.open_in(WORK, page, &at);
            is_refused(&mut program, page);
        }
        // The others are not concerned.
        open(&mut program, None, THREE, &at);
        repair(&place);
        open(&mut program, WORK, ONE, &at);
        assert_eq!(program.run(ONE, "document.title"), Ok("Who".into()));
        let programs = program.programs();
        program.ask(&Ask::Quit);
        assert_eq!(program.is_gone(&programs).to_string(), "exit status: 0");
    }
}

#[test]
fn it_does_not_start_where_nothing_can_be_kept() {
    let own = folder();
    fs::write(own.join("data"), "not a folder").unwrap();
    let mut program = Program::start_in(own, &path(), &[]);
    assert_eq!(program.child.wait().unwrap().code(), Some(1));
}
