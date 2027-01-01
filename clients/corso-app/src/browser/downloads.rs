//! Downloads the program with Chromium from our releases.

use std::rc::Rc;

use async_channel::{Receiver, Sender, unbounded};
use corso_browser_download::{Build, Installed, Key, List, Store, System};
use corso_browser_link::SPEAKS;
use corso_browser_view::{Arrives, Download, Supply};
use corso_network::{LoadError, Pieces, stream};
use gpui::{App, Task};

/// The browsers have a release of their own, and it stays at the same address. `scripts/browser-version.mjs` looks there too.
const RELEASE: &str = "https://github.com/kentwaitfor/corso/releases/download/browser/";
const LIST: &str = "browser-list.json";
/// Much more than any list needs.
const LARGEST_LIST: usize = 1024 * 1024;
/// How many bytes are between two messages about them.
const STEP: u64 = 1_000_000;

/// A place with a list and the browsers that it names.
#[derive(Clone)]
pub(super) struct Downloads {
    store: Store,
    release: String,
    keys: Vec<Key>,
    system: System,
}

impl Downloads {
    /// `None` if there are none for this system.
    pub(super) fn ours(store: Store) -> Option<Self> {
        Some(Self {
            store,
            release: RELEASE.into(),
            keys: Key::ours(),
            system: System::here()?,
        })
    }

    async fn newest(self, list: Pieces) -> Result<Option<Build>, String> {
        let Some(text) = text(list).await.map_err(|why| why.to_string())? else {
            return Ok(None);
        };
        let list = List::open(&text, &self.keys).map_err(|why| why.to_string())?;
        let offered = self.store.offered(&list, self.system, SPEAKS);
        offered.map_err(|why| why.to_string())
    }
}

/// `None` if nobody published it.
async fn text(mut pieces: Pieces) -> Result<Option<String>, LoadError> {
    let mut all = Vec::new();
    loop {
        match pieces.next().await {
            Ok(Some(piece)) => all.extend(piece),
            Ok(None) => break,
            Err(LoadError::Status(404)) => return Ok(None),
            Err(why) => return Err(why),
        }
        if all.len() > LARGEST_LIST {
            return Err(LoadError::TooLarge);
        }
    }
    // What is no text is no list either.
    Ok(Some(String::from_utf8_lossy(&all).into_owned()))
}

/// Gives nothing if nobody waits for it any more.
async fn fetch(
    store: Store,
    build: Build,
    mut pieces: Pieces,
    tells: &Sender<Arrives>,
) -> Result<Option<Installed>, String> {
    let mut arriving = store.receive(build).map_err(|why| why.to_string())?;
    let mut told = 0;
    while let Some(piece) = pieces.next().await.map_err(|why| why.to_string())? {
        arriving.take(&piece).map_err(|why| why.to_string())?;
        if tells.is_closed() {
            return Ok(None);
        }
        if arriving.arrived() - told >= STEP {
            told = arriving.arrived();
            let _ = tells.try_send(Arrives::Bytes(told));
        }
    }
    let _ = tells.try_send(Arrives::Unpacks);
    let whole = arriving.finish().map_err(|why| why.to_string())?;
    let installed = store.install(&whole, SPEAKS);
    installed.map(Some).map_err(|why| why.to_string())
}

impl Supply for Downloads {
    fn look(&self, cx: &mut App) -> Task<Result<Option<Rc<dyn Download>>, String>> {
        let list = stream(&format!("{}{LIST}", self.release));
        let newest = cx.background_executor().spawn(self.clone().newest(list));
        let from = self.clone();
        cx.spawn(async move |_| {
            let build = newest.await?;
            Ok(build.map(|build| Rc::new(Offered { from, build }) as Rc<dyn Download>))
        })
    }
}

struct Offered {
    from: Downloads,
    build: Build,
}

impl Download for Offered {
    fn bytes(&self) -> u64 {
        self.build.size()
    }

    fn start(&self, cx: &mut App) -> Receiver<Arrives> {
        let (tells, arrives) = unbounded();
        let pieces = stream(&format!("{}{}", self.from.release, self.build.file()));
        let (store, build) = (self.from.store.clone(), self.build.clone());
        let fetching = async move {
            let last = match fetch(store, build, pieces, &tells).await {
                Ok(Some(_)) => Arrives::Ready,
                Ok(None) => return,
                Err(why) => Arrives::Failed(why),
            };
            // Nobody may want to hear it any more.
            let _ = tells.try_send(last);
        };
        cx.background_executor().spawn(fetching).detach();
        arrives
    }
}

#[cfg(test)]
#[path = "downloads_tests.rs"]
mod tests;
