//! From a signed list to a browser that can be started.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use corso_browser_download::{Build, Key, List, Refused, Store, System, Wrong};
use serde_json::{Value, json};

const SPEAKS: u32 = 3;
const SYSTEM: System = System::LinuxX64;

/// A key that is good for nothing but these tests.
fn pair(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("a key")
}

fn key(seed: u8) -> Key {
    let public = pair(seed).public_key().as_ref().try_into();
    Key::new(public.expect("32 bytes"))
}

fn signed(list: &str, purpose: &str) -> String {
    let signature = pair(1).sign(format!("{purpose}{list}").as_bytes());
    json!({ "list": list, "signature": STANDARD.encode(signature) }).to_string()
}

fn open(list: &Value) -> Result<List, Refused> {
    let text = signed(&list.to_string(), "corso-browser-list/1\n");
    List::open(&text, &[key(1)])
}

fn build(version: &str, archive: &[u8]) -> Value {
    let sum = digest(&SHA256, archive);
    let sum: String = sum
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    json!({
        "system": "linux-x64", "speaks": SPEAKS, "version": version,
        "file": format!("corso-browser-{version}-linux-x64.tar.gz"), "size": archive.len(), "sha256": sum,
    })
}

fn list(number: u64, builds: &[Value]) -> List {
    open(&json!({ "number": number, "builds": builds })).expect("a list")
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let own = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(format!("corso-browser-{}-{}", own.0, own.1));
        fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }

    fn store(&self) -> Store {
        Store::new(self.0.join("store"))
    }

    /// An archive with one file, which says this.
    fn archive(&self, says: &str) -> Vec<u8> {
        fs::write(self.0.join("program"), says).expect("a file");
        let archive = self.0.join("archive.tar.gz");
        let mut tar = Command::new("tar");
        tar.arg("-czf").arg(&archive);
        let done = tar.arg("-C").arg(&self.0).arg("program").status();
        assert!(done.expect("tar").success());
        fs::read(archive).expect("the archive")
    }

    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(self.0.join("store")).expect("the store");
        let names = entries.map(|entry| entry.expect("an entry").file_name());
        let mut names: Vec<_> = names
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn offered(store: &Store, list: &List) -> Option<Build> {
    store.offered(list, SYSTEM, SPEAKS).expect("the store")
}

/// What the program in it says.
fn bring(store: &Store, build: Build, archive: &[u8]) -> String {
    let mut arriving = store.receive(build).expect("a place");
    for piece in archive.chunks(7) {
        arriving.take(piece).expect("a piece");
    }
    let whole = arriving.finish().expect("all of it");
    let installed = store.install(&whole, SPEAKS).expect("a browser");
    said(&installed.folder)
}

fn said(folder: &Path) -> String {
    fs::read_to_string(folder.join("program")).expect("the program")
}

#[test]
fn only_a_list_with_our_signature_counts() {
    let text = json!({ "number": 1, "builds": [] }).to_string();
    let good = signed(&text, "corso-browser-list/1\n");
    assert!(List::open(&good, &[key(1)]).is_ok());
    assert!(List::open(&good, &[key(2), key(1)]).is_ok());
    let refused = |text: &str, keys: &[Key]| List::open(text, keys).expect_err("it counts");
    assert_eq!(refused(&good, &[key(2)]), Refused::NotOurs);
    assert_eq!(refused(&good, &[]), Refused::NotOurs);
    assert_eq!(
        refused(&good.replace("[]", "[ ]"), &[key(1)]),
        Refused::NotOurs
    );
    assert_eq!(refused(&signed(&text, ""), &[key(1)]), Refused::NotOurs);
    assert_eq!(refused("<html>", &[key(1)]), Refused::Unreadable);
}

/// `scripts/browser-list.mjs` signs the real ones.
#[test]
fn a_list_that_our_script_signed_counts() {
    let list = List::open(include_str!("signed.json"), &[key(1)]).expect("a list");
    let build = list.newest(SYSTEM, SPEAKS).expect("a browser");
    assert_eq!(
        build.file(),
        "corso-browser-156.0.8078.149-linux-x64.tar.xz"
    );
}

/// A line that is no key would be left out without a word.
#[test]
fn every_key_of_ours_can_be_read() {
    let lines = include_str!("../keys.txt").lines();
    let keys = lines.filter(|line| !line.is_empty() && !line.starts_with('#'));
    assert_eq!(Key::ours().len(), keys.count());
}

#[test]
fn a_signed_list_still_has_to_make_sense() {
    let with = |name: &str, value: Value| {
        let mut build = build("156.0.1.2", b"");
        build[name] = value;
        open(&json!({ "number": 1, "builds": [build] })).err()
    };
    assert_eq!(with("size", json!(4)), None);
    for (name, value) in [
        ("file", json!("../elsewhere")),
        ("file", json!("")),
        ("version", json!("156.0.1")),
        ("version", json!("156.0.1.+2")),
        ("sha256", json!("abc")),
        ("size", json!(-1)),
    ] {
        assert_eq!(
            with(name, value.clone()),
            Some(Refused::Unreadable),
            "{name} {value}"
        );
    }
}

#[test]
fn the_newest_for_this_system_and_this_app_is_taken() {
    let mut mac = build("158.0.0.0", b"");
    mac["system"] = json!("darwin-arm64");
    let mut other = build("157.0.0.0", b"");
    other["speaks"] = json!(SPEAKS + 1);
    let builds = [
        build("156.0.9.0", b""),
        mac,
        build("156.0.10.0", b""),
        other,
    ];
    let list = list(1, &builds);
    let newest = |system, speaks| Some(list.newest(system, speaks)?.version().to_string());
    assert_eq!(newest(SYSTEM, SPEAKS).as_deref(), Some("156.0.10.0"));
    assert_eq!(newest(SYSTEM, SPEAKS + 1).as_deref(), Some("157.0.0.0"));
    assert_eq!(
        newest(System::MacArm64, SPEAKS).as_deref(),
        Some("158.0.0.0")
    );
    assert_eq!(newest(System::LinuxArm64, SPEAKS), None);
}

#[test]
fn a_browser_is_installed_and_replaced_by_a_newer_one() {
    let folder = Folder::new();
    let store = folder.store();
    store.clean().expect("nothing to clean");
    assert_eq!(store.installed(SPEAKS), None);

    let old = folder.archive("old");
    let first = list(1, &[build("156.0.1.0", &old)]);
    let found = offered(&store, &first).expect("a browser");
    assert_eq!(found.size(), old.len() as u64);
    assert_eq!(bring(&store, found, &old), "old");
    assert_eq!(offered(&store, &first), None);
    assert_eq!(store.installed(SPEAKS + 1), None);
    let running = store.installed(SPEAKS).expect("the browser").folder;

    let new = folder.archive("new");
    let second = list(2, &[build("156.0.2.0", &new)]);
    let found = offered(&store, &second).expect("a newer one");
    assert_eq!(bring(&store, found, &new), "new");
    // It may still run.
    assert_eq!(said(&running), "old");

    store.clean().expect("a clean store");
    let installed = store.installed(SPEAKS).expect("the browser");
    assert_eq!(said(&installed.folder), "new");
    assert_eq!(folder.names().len(), 2, "{:?}", folder.names());
}

#[test]
fn an_older_list_offers_nothing() {
    let folder = Folder::new();
    let store = folder.store();
    let build = build("156.0.1.0", b"");
    assert!(offered(&store, &list(5, &[])).is_none());
    assert!(offered(&store, &list(4, std::slice::from_ref(&build))).is_none());
    assert!(offered(&store, &list(5, &[build])).is_some());
}

#[test]
fn nothing_stays_of_a_wrong_download() {
    let folder = Folder::new();
    let store = folder.store();
    let archive = folder.archive("good");
    let list = list(1, &[build("156.0.1.0", &archive)]);
    let receive = || {
        let build = offered(&store, &list).expect("a browser");
        store.receive(build).expect("a place")
    };

    let mut changed = archive.clone();
    changed[20] ^= 1;
    for wrong in [&changed[..], &archive[1..]] {
        let mut arriving = receive();
        arriving.take(wrong).expect("a piece");
        assert!(matches!(arriving.finish(), Err(Wrong::NotIt)));
    }
    let mut arriving = receive();
    arriving.take(&archive).expect("a piece");
    assert!(matches!(arriving.take(b"more"), Err(Wrong::NotIt)));
    drop(arriving);
    drop(receive());
    assert_eq!(store.installed(SPEAKS), None);
    assert_eq!(folder.names(), ["installed.json"]);
}

#[test]
fn one_that_cannot_be_unpacked_leaves_the_one_before() {
    let folder = Folder::new();
    let store = folder.store();
    let good = folder.archive("good");
    let found = offered(&store, &list(1, &[build("156.0.1.0", &good)]));
    bring(&store, found.expect("a browser"), &good);

    let broken = b"no archive";
    let found = offered(&store, &list(2, &[build("156.0.2.0", broken)]));
    let mut arriving = store.receive(found.expect("a browser")).expect("a place");
    arriving.take(broken).expect("a piece");
    let whole = arriving.finish().expect("all of it");
    let why = store.install(&whole, SPEAKS).expect_err("it is installed");
    assert!(why.to_string().starts_with("tar says: "), "{why}");
    drop(whole);
    let installed = store.installed(SPEAKS).expect("the one before");
    assert_eq!(said(&installed.folder), "good");
    assert_eq!(folder.names().len(), 2, "{:?}", folder.names());
}
