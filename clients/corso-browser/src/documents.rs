//! Pages that show a document of the app, such as an HTML file, and not the web. Nothing of them is kept.

use std::collections::BTreeMap;

use crate::browser::{Browser, BrowserId};

struct Shown {
    browser: Browser,
    /// All of the document, as `data:`.
    address: String,
}

#[derive(Default)]
pub struct Documents {
    all: BTreeMap<BrowserId, Shown>,
    /// How many there were.
    count: u32,
}

impl Documents {
    /// One without anything in it yet.
    pub fn add(&mut self) -> BrowserId {
        self.count += 1;
        let id = BrowserId(format!("document-{}", self.count));
        let shown = Shown {
            browser: Browser::new(id.clone(), None, 0),
            address: String::new(),
        };
        self.all.insert(id.clone(), shown);
        id
    }

    pub fn has(&self, id: &BrowserId) -> bool {
        self.all.contains_key(id)
    }

    pub fn get(&self, id: &BrowserId) -> Option<&Browser> {
        self.all.get(id).map(|shown| &shown.browser)
    }

    pub fn get_mut(&mut self, id: &BrowserId) -> Option<&mut Browser> {
        self.all.get_mut(id).map(|shown| &mut shown.browser)
    }

    pub fn address(&self, id: &BrowserId) -> Option<&str> {
        self.all.get(id).map(|shown| &*shown.address)
    }

    /// Gives whether there is such a page.
    pub fn show(&mut self, id: &BrowserId, address: String) -> bool {
        let shown = self.all.get_mut(id);
        shown.map(|shown| shown.address = address).is_some()
    }

    pub fn remove(&mut self, id: &BrowserId) {
        self.all.remove(id);
    }
}
