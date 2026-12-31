//! Where web pages keep their cookies and data.
//!
//! Most share the usual place. Each [`Partition`] is a profile of Chromium in a folder of its own beside that. A page that
//! nobody sees, the keeper, is open in each place as long as the program runs, because what pages may not do is refused
//! only that long: see [`refused::refuse_rest`].
//!
//! The places of other hosts reach the network only through a [`proxy`].
//!
//! No other page opens in a place before its keeper has seen that all of it is refused. Chromium may open a profile that
//! only is in memory where it cannot open the right one, and allows more there.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::num::NonZeroU16;
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use cef::*;
use corso_browser_link::{Partition, PartitionName};
use serde_json::{Value, json};

use crate::page::Page;
use crate::unseen::{self, FromHere, Unseen};
use crate::{pages, proxy, quiet, refused};

/// `None` is the usual place.
type Place = Option<PartitionName>;

/// Only a page with an address that counts as safe is told what it may do. No request for it leaves this program.
const ADDRESS: &str = "https://keeper.invalid/";
const PAGE: &str = "<!doctype html>";

/// The number of the message that asks what pages may do.
const QUESTION: c_int = 1;

thread_local! {
    static FOLDER: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
    static KNOWN: RefCell<BTreeMap<Place, State>> = const { RefCell::new(BTreeMap::new()) };
}

enum State {
    /// Chromium still reads what is in the folder, or the keeper looks around.
    Opening {
        waiting: Vec<(Rc<Page>, String)>,
        /// What the last page asked for.
        proxy: Option<NonZeroU16>,
        /// So that it stays.
        kept: Option<RequestContext>,
        keeper: Option<(Browser, Option<Registration>)>,
    },
    Ready {
        context: RequestContext,
        keeper: Browser,
        proxy: Option<NonZeroU16>,
    },
    /// Its keeper closes. After that, it can be tried again.
    Unusable,
}

/// All of them are in this folder. Call it before the first page opens.
pub fn are_in(folder: PathBuf) {
    FOLDER.set(folder);
}

fn name(place: &Place) -> &str {
    place.as_ref().map_or(refused::USUAL, PartitionName::as_str)
}

wrap_request_context_handler! {
    struct Prepared {
        place: Place,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, request_context: Option<&mut RequestContext>) {
            match request_context {
                Some(profile) => {
                    quiet::set_profile(profile);
                    refused::refuse(profile);
                    match opening_proxy(&self.place) {
                        Some(port) if !proxy::set(profile, port) => {
                            fails(&self.place, "it takes no proxy");
                        }
                        _ => open_keeper(&self.place, Some(profile)),
                    }
                }
                None => fails(&self.place, "it has no profile"),
            }
        }
    }
}

fn open_keeper(place: &Place, profile: Option<&mut RequestContext>) {
    let opened = browser_host_create_browser(
        Some(&unseen::window()),
        Some(&mut Keeper::new(place.clone())),
        Some(&ADDRESS.into()),
        Some(&unseen::settings()),
        None,
        profile,
    );
    if opened != 1 {
        fails(place, "it has no page");
    }
}

wrap_client! {
    struct Keeper {
        place: Place,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.place.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loading::new(self.place.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Unseen::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(FromHere::new(PAGE))
        }
    }
}

wrap_life_span_handler! {
    struct Life {
        place: Place,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let answers = browser.host().and_then(|host| {
                refused::refuse_rest(&host, name(&self.place));
                host.add_dev_tools_message_observer(Some(&mut Answers::new(self.place.clone())))
            });
            KNOWN.with_borrow_mut(|known| {
                if let Some(State::Opening { keeper, .. }) = known.get_mut(&self.place) {
                    *keeper = Some((browser.clone(), answers));
                }
            });
            pages::leave_soon_if_asked();
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            fails(&self.place, "its page closed");
            KNOWN.with_borrow_mut(|known| known.remove(&self.place));
            pages::leave_if_empty();
        }
    }
}

wrap_load_handler! {
    struct Loading {
        place: Place,
    }

    impl LoadHandler {
        fn on_loading_state_change(&self, browser: Option<&mut Browser>, is_loading: c_int, _can_go_back: c_int, _can_go_forward: c_int) {
            let Some(browser) = browser.filter(|_| is_loading == 0) else { return };
            let message = json!({
                "id": QUESTION,
                "method": "Runtime.evaluate",
                "params": { "expression": refused::question(), "awaitPromise": true, "returnByValue": true },
            });
            let sent = browser.host().is_some_and(|host| {
                host.send_dev_tools_message(Some(message.to_string().as_bytes())) == 1
            });
            if !sent {
                fails(&self.place, "its page cannot be asked");
            }
        }
    }
}

wrap_dev_tools_message_observer! {
    struct Answers {
        place: Place,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: c_int,
            _success: c_int,
            result: Option<&[u8]>,
        ) {
            if message_id != QUESTION {
                return;
            }
            let answer: Value = serde_json::from_slice(result.unwrap_or_default()).unwrap_or_default();
            // Nothing else counts as a yes.
            if answer["result"] == json!({ "type": "object", "subtype": "null", "value": null }) {
                is_ready(&self.place);
            } else {
                fails(&self.place, &format!("pages may do too much there: {answer}"));
            }
        }
    }
}

/// Makes the usual place ready before somebody needs it.
pub fn prepare_usual() {
    if KNOWN.with_borrow(|known| known.contains_key(&None)) {
        return;
    }
    KNOWN.with_borrow_mut(|known| known.insert(None, opening(None)));
    open_keeper(&None, None);
}

const fn opening(proxy: Option<NonZeroU16>) -> State {
    State::Opening {
        waiting: Vec::new(),
        proxy,
        kept: None,
        keeper: None,
    }
}

fn opening_proxy(place: &Place) -> Option<NonZeroU16> {
    KNOWN.with_borrow(|known| match known.get(place) {
        Some(State::Opening { proxy, .. }) => *proxy,
        _ => None,
    })
}

/// Opens the page there, now or once the place is ready. Gives whether it may work.
pub fn open(partition: Option<Partition>, page: &Rc<Page>, address: &str) -> bool {
    let wanted = partition.as_ref().and_then(Partition::proxy);
    let place = partition.map(|partition| partition.name().clone());
    let is_new = KNOWN.with_borrow(|known| !known.contains_key(&place));
    if is_new {
        KNOWN.with_borrow_mut(|known| known.insert(place.clone(), opening(wanted)));
    }
    let ready = KNOWN.with_borrow_mut(|known| match known.get_mut(&place) {
        Some(State::Ready { context, proxy, .. }) => {
            // The proxy listens somewhere else now, and nothing may go to the old port.
            let is_right = *proxy == wanted || wanted.is_some_and(|port| proxy::set(context, port));
            if is_right {
                *proxy = wanted;
            }
            Some(is_right.then(|| context.clone()))
        }
        Some(State::Opening { waiting, proxy, .. }) => {
            *proxy = wanted;
            waiting.push((page.clone(), address.into()));
            None
        }
        Some(State::Unusable) | None => Some(None),
    });
    match ready {
        Some(Some(context)) => return page.open_in(address, Some(context)),
        Some(None) => pages::has_no_place(page.id),
        None => {}
    }
    if is_new {
        match &place {
            Some(name) => prepare(name),
            None => open_keeper(&None, None),
        }
    }
    true
}

fn prepare(name: &PartitionName) {
    let place = Some(name.clone());
    let folder = FOLDER.with_borrow(|folder| folder.join(name.as_str()));
    if let Err(error) = can_keep(&folder) {
        return fails(&place, &format!("its folder cannot be used: {error}"));
    }
    let settings = RequestContextSettings {
        cache_path: folder.to_string_lossy().as_ref().into(),
        ..Default::default()
    };
    // Chromium may call back at once, so what is known may not be held.
    let created =
        request_context_create_context(Some(&settings), Some(&mut Prepared::new(place.clone())));
    if created.is_none() {
        return fails(&place, "there is no profile");
    }
    KNOWN.with_borrow_mut(|known| {
        if let Some(State::Opening { kept, .. }) = known.get_mut(&place) {
            *kept = created;
        }
    });
}

/// Fails if nothing can be written in the folder. Chromium goes on then, and forgets everything at the end.
fn can_keep(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let trial = folder.join("corso-trial");
    File::create(&trial)?;
    fs::remove_file(trial)
}

fn is_ready(place: &Place) {
    let keeper = KNOWN.with_borrow(|known| match known.get(place) {
        Some(State::Opening { keeper, .. }) => keeper.as_ref().map(|(keeper, _)| keeper.clone()),
        _ => None,
    });
    let Some(keeper) = keeper else { return };
    let Some(context) = keeper.host().and_then(|host| host.request_context()) else {
        return fails(place, "its page has no profile");
    };
    let proxy = opening_proxy(place);
    // It may have moved meanwhile.
    if proxy.is_some_and(|port| !proxy::set(&context, port)) {
        return fails(place, "it takes no proxy");
    }
    let ready = State::Ready {
        context: context.clone(),
        keeper,
        proxy,
    };
    let before = KNOWN.with_borrow_mut(|known| known.insert(place.clone(), ready));
    if let Some(State::Opening { waiting, .. }) = before {
        for (page, address) in waiting {
            if !page.open_in(&address, Some(context.clone())) {
                pages::closed(page.id);
            }
        }
    }
    pages::leave_soon_if_asked();
}

/// Closes the pages that wait for the place, and its keeper. Does nothing if it was ready.
fn fails(place: &Place, why: &str) {
    let before = KNOWN.with_borrow_mut(|known| match known.get(place) {
        Some(State::Opening { .. }) => known.insert(place.clone(), State::Unusable),
        _ => None,
    });
    let Some(State::Opening {
        waiting, keeper, ..
    }) = before
    else {
        return;
    };
    eprintln!("No page opens in {}: {why}.", name(place));
    match keeper.and_then(|(keeper, _)| keeper.host()) {
        // Chromium is still busy with it.
        Some(keeper) => unseen::close_soon(&keeper),
        None => KNOWN.with_borrow_mut(|known| drop(known.remove(place))),
    }
    for (page, _) in waiting {
        pages::has_no_place(page.id);
    }
    pages::leave_soon_if_asked();
}

/// Closes the keepers. Gives whether there was one. Those that still open close later.
pub fn close() -> bool {
    // Chromium may close them at once, and calls back then.
    let known: Vec<_> = KNOWN.with_borrow(|known| {
        let keeper = |state: &State| match state {
            State::Opening { keeper, .. } => keeper.as_ref().map(|(keeper, _)| keeper.clone()),
            State::Ready { keeper, .. } => Some(keeper.clone()),
            State::Unusable => None,
        };
        known.values().map(keeper).collect()
    });
    for host in known.iter().flatten().filter_map(Browser::host) {
        host.close_browser(1);
    }
    !known.is_empty()
}

pub fn forget() {
    KNOWN.take();
}
