//! Throwing away what the pages of a profile have kept.

use std::fs;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use corso_browser_link::{Ask, ClearId, PageAsk, PageId, PageTell, Partition, Tell};
use serde_json::{Value, json};

use crate::program::{Program, serve};

const ONE: PageId = PageId(1);
const TWO: PageId = PageId(2);
const THREE: PageId = PageId(3);

const WORK: Option<&str> = Some("profile-work");
const HOME: Option<&str> = Some("profile-home");

/// Writes the same into everything that a page has to keep something.
const KEEP: &str = "(async () => {
    document.cookie = 'who=work; max-age=9999';
    localStorage.who = 'work';
    const base = await new Promise((done, fail) => {
        const open = indexedDB.open('who', 1);
        open.onupgradeneeded = () => open.result.createObjectStore('all').put('work', 'who');
        open.onsuccess = () => done(open.result);
        open.onerror = () => fail(open.error);
    });
    base.close();
    await (await caches.open('who')).put('/kept', new Response('work'));
    const folder = await navigator.storage.getDirectory();
    await folder.getFileHandle('who', { create: true });
    window.isOld = true;
    return 0;
})()";

const KEPT: &str = "(async () => {
    const files = [];
    for await (const name of (await navigator.storage.getDirectory()).keys()) files.push(name);
    return [document.cookie, localStorage.who ?? null, (await indexedDB.databases()).length,
        (await caches.keys()).length, files.length];
})()";

fn all() -> Value {
    json!(["who=work", "work", 1, 1, 1])
}

fn nothing() -> Value {
    json!(["", null, 0, 0, 0])
}

fn page() -> String {
    format!(
        "http://127.0.0.1:{}/",
        serve("<!doctype html><title>Who</title>")
    )
}

fn fill(program: &mut Program, partition: Option<Partition>, page: PageId, address: &str) {
    program.open_as(partition, page, address);
    program.loaded(page);
    assert_eq!(program.run(page, KEEP), Ok(json!(0)));
    assert_eq!(program.run(page, KEPT), Ok(all()));
}

fn of(name: Option<&str>) -> Option<Partition> {
    name.map(|name| Partition::new(name.into()).unwrap())
}

fn clear(program: &mut Program, id: u32, profile: Option<&str>) {
    let (id, profile) = (ClearId(id), profile.map(str::to_owned));
    program.ask(&Ask::Clear { id, profile });
}

fn remove(program: &mut Program, id: u32, profile: &str) {
    let (id, profile) = (ClearId(id), profile.into());
    program.ask(&Ask::Remove { id, profile });
}

/// Waits for the end, and gives whether everything is gone.
fn cleared(program: &mut Program, wanted: u32) -> bool {
    program.wait("the end of clearing", |tell| match tell {
        Tell::Cleared { id, done } if *id == ClearId(wanted) => Some(*done),
        _ => None,
    })
}

/// Waits until the page is there again. In between, it can run nothing.
fn is_new(program: &mut Program, page: PageId) {
    let end = Instant::now() + Duration::from_secs(20);
    let script = "document.title === 'Who' && !window.isOld";
    while program.run(page, script) != Ok(true.into()) {
        assert!(Instant::now() < end, "the page did not load again");
        sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_profile_loses_everything_and_its_pages_load_again() {
    for (profile, own, other) in [(Some("work"), WORK, None), (None, None, HOME)] {
        let mut program = Program::start(&[]);
        let at = page();
        fill(&mut program, of(own), ONE, &at);
        fill(&mut program, of(other), TWO, &at);
        clear(&mut program, 1, profile);
        assert!(cleared(&mut program, 1));
        is_new(&mut program, ONE);
        assert_eq!(program.run(ONE, KEPT), Ok(nothing()));
        // The others notice nothing.
        assert_eq!(program.run(TWO, "window.isOld"), Ok(true.into()));
        assert_eq!(program.run(TWO, KEPT), Ok(all()));
        // It works as before.
        fill(&mut program, of(own), THREE, &at);
    }
}

/// Nothing listens at that port, which is no matter for what is kept.
fn of_host(name: &str) -> Option<Partition> {
    Partition::of_host(name, NonZeroU16::new(9).unwrap())
}

#[test]
fn places_that_no_page_has_used_are_cleared_too() {
    let mut program = Program::start(&[]);
    let at = page();
    fill(&mut program, of(WORK), ONE, &at);
    let mut program = program.start_again();
    let data = program.data.join("data");
    for folder in ["host-a1", "host-a1-profile-work", "host-a1-profile-home"] {
        fs::create_dir(data.join(folder)).unwrap();
    }
    clear(&mut program, 1, Some("work"));
    assert!(cleared(&mut program, 1));
    assert!(!data.join("profile-work").exists());
    assert!(!data.join("host-a1-profile-work").exists());
    assert!(data.join("host-a1").exists());
    assert!(data.join("host-a1-profile-home").exists());
    program.open_as(of(WORK), ONE, &at);
    program.loaded(ONE);
    assert_eq!(program.run(ONE, KEPT), Ok(nothing()));

    clear(&mut program, 2, None);
    assert!(cleared(&mut program, 2));
    assert!(!data.join("host-a1").exists());
    assert!(data.join("Default").exists());
}

#[test]
fn a_profile_that_is_gone_leaves_nothing() {
    let mut program = Program::start(&[]);
    let at = page();
    fill(&mut program, of(WORK), ONE, &at);
    fill(&mut program, of(HOME), TWO, &at);
    // It fails to load, and has a place all the same.
    program.open_as(of_host("a1-profile-work"), THREE, "http://there.test/");
    let fails = |tell: &PageTell| matches!(tell, PageTell::LoadFailed { .. }).then_some(());
    program.wait_of(THREE, "no connection", fails);
    remove(&mut program, 1, "work");
    for page in [ONE, THREE] {
        let closes = |tell: &PageTell| (*tell == PageTell::Closed).then_some(());
        program.wait_of(page, "its end", closes);
    }
    assert!(cleared(&mut program, 1));
    assert_eq!(program.run(TWO, KEPT), Ok(all()));
    let program = program.start_again();
    for folder in ["profile-work", "host-a1-profile-work"] {
        assert!(!program.data.join("data").join(folder).exists(), "{folder}");
    }
}

#[test]
fn it_may_be_asked_while_a_place_is_made_ready() {
    let mut program = Program::start(&[]);
    let at = page();
    program.open_as(of(WORK), ONE, &at);
    clear(&mut program, 1, Some("work"));
    program.open_as(of(HOME), TWO, &at);
    remove(&mut program, 2, "home");
    assert!(cleared(&mut program, 1));
    assert!(cleared(&mut program, 2));
    is_new(&mut program, ONE);
    remove(&mut program, 3, "work");
    program.ask(&Ask::Quit);
    let programs = program.programs();
    assert_eq!(program.is_gone(&programs).to_string(), "exit status: 0");
}

#[test]
fn nothing_to_clear_is_soon_done() {
    let mut program = Program::start(&[]);
    clear(&mut program, 1, Some("nobody"));
    remove(&mut program, 2, "nobody");
    assert!(cleared(&mut program, 1));
    assert!(cleared(&mut program, 2));
}

/// The files that name this site, whatever for.
fn naming(site: &str, folder: &Path) -> Vec<PathBuf> {
    let files = fs::read_dir(folder).unwrap();
    let files = files
        .map(|file| file.unwrap().path())
        .filter(|path| path.is_file());
    let names = |path: &PathBuf| {
        // Chromium writes meanwhile, and renames what it has written.
        let bytes = fs::read(path).unwrap_or_default();
        bytes
            .windows(site.len())
            .any(|part| part == site.as_bytes())
    };
    let mut found: Vec<_> = files.filter(names).collect();
    found.sort();
    found
}

#[test]
fn nothing_says_where_pages_were() {
    for (profile, own, folder) in [
        (Some("work"), WORK, "profile-work"),
        (None, None, "Default"),
    ] {
        let mut program = Program::start(&[]);
        let at = page().replace("127.0.0.1", "localhost");
        fill(&mut program, of(own), ONE, &at);
        // While a page is open there, it counts again.
        program.of(ONE, PageAsk::Close);
        program.wait_of(ONE, "its end", |tell| {
            (*tell == PageTell::Closed).then_some(())
        });
        let mut program = program.start_again();
        let of_profile = program.data.join("data").join(folder);
        // No history at all, but these two.
        assert_eq!(
            naming("localhost", &of_profile),
            ["Cookies", "Preferences"].map(|name| of_profile.join(name))
        );
        // Without a page there, only the folder would be deleted.
        program.open_as(of(own), TWO, "about:blank");
        program.loaded(TWO);
        clear(&mut program, 1, profile);
        assert!(cleared(&mut program, 1));
        let program = program.start_again();
        assert_eq!(
            naming("localhost", &program.data.join("data").join(folder)),
            [] as [PathBuf; 0]
        );
    }
}
