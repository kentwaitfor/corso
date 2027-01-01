//! What the page asks a daemon for.

use std::rc::Rc;

use corso_devices::{Asked, Connected, Failed, Squares};
use gpui::{App, Task};

/// How another device gets to the daemon through its relay.
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub is_relay_enabled: bool,
    /// Whoever has it can connect. Without one there is nothing to offer.
    pub link: String,
    /// The link as a code to scan, if the daemon drew one.
    pub code: Option<Squares>,
}

/// Hears which devices are connected, or why nobody can tell.
pub type Tell = Rc<dyn Fn(Result<Vec<Connected>, String>, &mut App)>;

/// Reaches a daemon to see who is connected, and to let others in. An error is what a person reads.
pub trait DeviceStore {
    /// Tells about the devices for as long as the task is kept.
    fn follow_devices(&self, tell: Tell, cx: &App) -> Task<()>;

    fn offer(&self, cx: &App) -> Task<Result<Offer, String>>;

    fn enable_relay(&self, cx: &App) -> Task<Result<(), String>>;

    /// Ends with how many other connections the daemon ended.
    fn set_password(&self, asked: Asked, cx: &App) -> Task<Result<u64, Failed>>;
}
