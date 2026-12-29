//! What the providers offer in a folder.

use std::sync::Arc;

use corso_core::agents::{About, Catalog};

/// `None` stands for what belongs to no folder.
pub type Folder = Option<String>;

/// What is known of a provider's offer.
#[derive(Debug, Clone, PartialEq)]
pub enum Offered {
    /// It was not asked yet, or has not answered.
    Loading,
    /// It is not installed, or switched off.
    Missing,
    Broken(String),
    Ready {
        catalog: Arc<Catalog>,
        at: String,
    },
}

impl Offered {
    pub fn is_like(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ready { catalog, .. }, Self::Ready { catalog: other, .. }) => catalog == other,
            _ => self == other,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub provider: String,
    pub about: About,
    /// Whether another program can run the provider's.
    pub takes_wrap: bool,
    pub offered: Offered,
}

/// The offers of all providers in a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub cwd: Folder,
    pub entries: Vec<Entry>,
}
