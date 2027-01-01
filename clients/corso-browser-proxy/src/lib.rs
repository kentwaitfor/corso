//! Pages that open as if the browser ran on another computer, so that they reach what only that one reaches.
//!
//! For each host there is a [`Proxy`] at a port of this computer. Chromium sends all connections of the host's pages
//! there. Each one goes through the [`tunnel`] to the daemon of the host, which makes the real connection and decides
//! where it may go. Only programs of the same user may use the port.
#![cfg(any(target_os = "linux", target_os = "macos"))]

pub mod owner;
mod proxy;
pub mod socks;
pub mod tunnel;

pub use proxy::{Proxy, Status};
