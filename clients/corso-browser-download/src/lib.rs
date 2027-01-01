//! The browser is a download of its own, so that the app stays small and a new Chromium needs no new app.
//!
//! A signed list names the downloads. [`List::open`] is the only way to get one, and only a list gives a [`Build`]. What
//! arrives for it has to be exactly what the list says before [`Store::install`] takes it. So nothing that the maintainer
//! did not sign is ever unpacked or started, no matter who sends it.
//!
//! This fetches nothing by itself. Whoever does gives it the bytes.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod arriving;
mod list;
mod store;

pub use arriving::{Arriving, Whole, Wrong};
pub use list::{Build, Key, List, Number, Refused, System, Version};
pub use store::{Installed, Store};
