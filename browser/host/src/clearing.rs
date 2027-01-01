//! Throws away what the pages of a profile have kept, in all places that it has.
//!
//! In a place that is open, its keeper asks Chromium for that. What is in the folder of any other one is deleted.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::raw::c_int;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use cef::*;
use corso_browser_link::{ClearId, Tell};
use serde_json::json;

use crate::partitions::{self, Place};
use crate::tell::tell;
use crate::{later, pages, quiet};

/// The same as in Paseo, in the words of Chromium's tools.
const STORED: &str =
    "cookies,file_systems,indexeddb,local_storage,service_workers,cache_storage,shader_cache";

thread_local! {
    /// The number of the last message. The first one is a question of its own.
    static LAST: Cell<c_int> = const { Cell::new(partitions::QUESTION) };
    static ASKED: RefCell<BTreeMap<c_int, Part>> = const { RefCell::new(BTreeMap::new()) };
}

/// What the app asked for. It is told once nobody has this any more.
pub struct Clearing {
    id: ClearId,
    profile: Option<String>,
    /// The places themselves go, too.
    removes: bool,
    has_failed: AtomicBool,
}

impl Clearing {
    pub fn fails(&self) {
        self.has_failed.store(true, Ordering::Relaxed);
    }
}

impl Drop for Clearing {
    fn drop(&mut self) {
        let (id, profile) = (self.id, self.profile.take());
        let done = !self.has_failed.load(Ordering::Relaxed);
        let reloads = done && !self.removes;
        later(move || {
            if reloads {
                pages::reload_all_of(profile.as_deref());
            }
            tell(&Tell::Cleared { id, done });
        });
    }
}

/// What is done in one place. After that, the place goes if it should.
struct Here {
    place: Place,
    clearing: Arc<Clearing>,
}

impl Drop for Here {
    fn drop(&mut self) {
        if self.clearing.removes {
            partitions::remove(&self.place, &self.clearing);
        }
    }
}

/// Something that Chromium does. If this goes before that is done, it has failed.
struct Part {
    here: Rc<Here>,
    is_done: bool,
}

impl Part {
    fn of(here: &Rc<Here>) -> Self {
        let here = here.clone();
        let is_done = false;
        Self { here, is_done }
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.is_done {
            self.here.clearing.fails();
        }
    }
}

/// `removes` is for a profile that is gone. Its pages are closed, and the others load again.
pub fn clear(id: ClearId, profile: Option<String>, removes: bool) {
    if removes {
        pages::close_all_of(profile.as_deref());
    }
    let places = partitions::of_profile(profile.as_deref());
    let clearing = Arc::new(Clearing {
        id,
        profile,
        removes,
        has_failed: AtomicBool::new(false),
    });
    for place in places {
        partitions::clear(&place, &clearing);
    }
}

pub fn clear_open(
    place: &Place,
    keeper: &BrowserHost,
    context: &RequestContext,
    clearing: &Arc<Clearing>,
) {
    let here = Rc::new(Here {
        place: place.clone(),
        clearing: clearing.clone(),
    });
    // Without an origin, it is for all of them.
    let stored = json!({ "origin": "", "storageTypes": STORED });
    for (method, params) in [
        ("Storage.clearDataForOrigin", stored),
        ("Network.clearBrowserCache", json!({})),
    ] {
        let number = LAST.get() + 1;
        LAST.set(number);
        ASKED.with_borrow_mut(|asked| asked.insert(number, Part::of(&here)));
        let message = json!({ "id": number, "method": method, "params": params });
        if keeper.send_dev_tools_message(Some(message.to_string().as_bytes())) != 1 {
            answered(number, false);
        }
    }
    if !quiet::forget_used_sites(context) {
        clearing.fails();
    }
    let passwords = Rc::new(Cell::new(Some(Part::of(&here))));
    context.clear_http_auth_credentials(Some(&mut Forgotten::new(passwords)));
}

/// The keeper of a place heard this from Chromium.
pub fn answered(number: c_int, is_done: bool) {
    let part = ASKED.with_borrow_mut(|asked| asked.remove(&number));
    if let Some(mut part) = part {
        part.is_done = is_done;
    }
}

/// Nothing is answered there any more.
pub fn keeper_is_gone(place: &Place) {
    let is_there = |_: &c_int, part: &mut Part| part.here.place == *place;
    let gone: Vec<_> = ASKED.with_borrow_mut(|asked| asked.extract_if(.., is_there).collect());
    drop(gone);
}

wrap_completion_callback! {
    struct Forgotten {
        passwords: Rc<Cell<Option<Part>>>,
    }

    impl CompletionCallback {
        fn on_complete(&self) {
            if let Some(mut part) = self.passwords.take() {
                part.is_done = true;
            }
        }
    }
}

/// Chromium may still write something there.
const TRIES: u32 = 5;
const BETWEEN: Duration = Duration::from_millis(100);

/// That may take long, so nothing waits for it.
pub fn delete(folder: PathBuf, clearing: Arc<Clearing>) {
    thread::spawn(move || {
        let delete = || match fs::remove_dir_all(&folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        let mut deleted = delete();
        for _ in 1..TRIES {
            if deleted.is_ok() {
                break;
            }
            thread::sleep(BETWEEN);
            deleted = delete();
        }
        if let Err(error) = deleted {
            eprintln!("What a profile kept is not deleted: {error}");
            clearing.fails();
        }
    });
}

pub fn forget() {
    drop(ASKED.take());
}
