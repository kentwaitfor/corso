//! Draws the devices of a daemon, as Paseo's app does: which ones are connected, the password of the
//! daemon, and the code that a phone scans.
//!
//! [`Devices`] is the page of the settings. It asks the daemon through a [`DeviceStore`].
//! [`pair_button`] stands in the title of the page, and [`ways_for_setup`] in the first setup.

mod daemon;
mod devices;
mod form;
pub mod names;
mod pairing;
mod sheets;
mod store;
mod ways;

pub use daemon::Reach;
pub use devices::{Devices, pair_button, ways_for_setup};
pub use store::{DeviceStore, Offer, Tell};
