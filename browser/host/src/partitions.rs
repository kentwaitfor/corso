//! Where web pages keep their cookies and data, for those that do not share the usual place.
//!
//! Each partition is a profile of Chromium in a folder of its own beside the usual one. An empty page that nobody sees
//! is open in it as long as the program runs, because what pages may not do is refused only that long: see
//! [`refused::refuse_rest_in`].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use cef::*;
use corso_browser_link::Partition;

use crate::page::Page;
use crate::unseen::{self, Unseen};
use crate::{pages, quiet, refused};

thread_local! {
    static FOLDER: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
    static KNOWN: RefCell<BTreeMap<Partition, State>> = const { RefCell::new(BTreeMap::new()) };
}

enum State {
    /// Chromium still reads what is in the folder, or opens the empty page. Pages would be allowed too much before it is done.
    Opening {
        waiting: Vec<(Rc<Page>, String)>,
        /// So that it stays.
        kept: Option<RequestContext>,
    },
    Ready {
        context: RequestContext,
        keeper: Browser,
    },
}

/// All of them are in this folder. Call it before the first page opens.
pub fn are_in(folder: PathBuf) {
    FOLDER.set(folder);
}

wrap_request_context_handler! {
    struct Prepared {
        partition: Partition,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, request_context: Option<&mut RequestContext>) {
            let Some(profile) = request_context else { return };
            quiet::set_profile(profile);
            refused::refuse(profile);
            let opened = browser_host_create_browser(
                Some(&unseen::window()),
                Some(&mut Keeper::new(self.partition.clone())),
                Some(&"about:blank".into()),
                Some(&unseen::settings()),
                None,
                Some(profile),
            );
            if opened != 1 {
                fails(&self.partition);
            }
        }
    }
}

wrap_client! {
    struct Keeper {
        partition: Partition,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.partition.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Unseen::new())
        }
    }
}

wrap_life_span_handler! {
    struct Life {
        partition: Partition,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            if let Some(host) = browser.host() {
                refused::refuse_rest_in(&host, self.partition.as_str());
            }
            is_ready(&self.partition, browser);
            pages::leave_soon_if_asked();
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            KNOWN.with_borrow_mut(|known| known.remove(&self.partition));
            pages::leave_if_empty();
        }
    }
}

/// Opens the page there, now or once the place is ready. Gives whether it may work.
pub fn open(partition: &Partition, page: &Rc<Page>, address: &str) -> bool {
    let ready = KNOWN.with_borrow_mut(|known| match known.get_mut(partition) {
        Some(State::Ready { context, .. }) => Some(context.clone()),
        Some(State::Opening { waiting, .. }) => {
            waiting.push((page.clone(), address.into()));
            None
        }
        None => {
            let opening = State::Opening {
                waiting: vec![(page.clone(), address.into())],
                kept: None,
            };
            known.insert(partition.clone(), opening);
            None
        }
    });
    match ready {
        Some(context) => page.open_in(address, Some(context)),
        None => prepare(partition),
    }
}

/// Does nothing if Chromium is at it already.
fn prepare(partition: &Partition) -> bool {
    let is_new = KNOWN.with_borrow(|known| {
        matches!(
            known.get(partition),
            Some(State::Opening { kept: None, .. })
        )
    });
    if !is_new {
        return true;
    }
    let folder = FOLDER.with_borrow(|folder| folder.join(partition.as_str()));
    let settings = RequestContextSettings {
        cache_path: folder.to_string_lossy().as_ref().into(),
        ..Default::default()
    };
    // Chromium may call back at once, so what is known may not be held.
    let created = request_context_create_context(
        Some(&settings),
        Some(&mut Prepared::new(partition.clone())),
    );
    let is_there = created.is_some();
    KNOWN.with_borrow_mut(|known| {
        if !is_there {
            eprintln!("Chromium does not open {}.", partition.as_str());
            known.remove(partition);
        } else if let Some(State::Opening { kept, .. }) = known.get_mut(partition) {
            *kept = created;
        }
    });
    is_there
}

fn is_ready(partition: &Partition, keeper: &Browser) {
    let Some(context) = keeper.host().and_then(|host| host.request_context()) else {
        return fails(partition);
    };
    let ready = State::Ready {
        context: context.clone(),
        keeper: keeper.clone(),
    };
    let before = KNOWN.with_borrow_mut(|known| known.insert(partition.clone(), ready));
    if let Some(State::Opening { waiting, .. }) = before {
        for (page, address) in waiting {
            if !page.open_in(&address, Some(context.clone())) {
                pages::closed(page.id);
            }
        }
    }
}

fn fails(partition: &Partition) {
    eprintln!("Chromium does not open {}.", partition.as_str());
    let before = KNOWN.with_borrow_mut(|known| known.remove(partition));
    if let Some(State::Opening { waiting, .. }) = before {
        for (page, _) in waiting {
            pages::closed(page.id);
        }
    }
}

/// Closes the empty pages. Gives whether there was one. Those that still open close later.
pub fn close() -> bool {
    // Chromium may close them at once, and calls back then.
    let known: Vec<_> = KNOWN.with_borrow(|known| {
        let keeper = |state: &State| match state {
            State::Opening { .. } => None,
            State::Ready { keeper, .. } => Some(keeper.clone()),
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
