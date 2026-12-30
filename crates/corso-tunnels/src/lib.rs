//! Tunnels that make a local port reachable from the internet. Cloudflare's and Tailscale's are built in. Whoever
//! opens others comes in through the port.
//!
//! The [network tunnel](network) goes the other way: through it a client reaches what this computer reaches.

use std::path::Path;
use std::sync::Arc;

mod cloudflare;
pub mod network;
mod port;
mod programs;
mod services;
mod tailscale;
mod target;
mod tunnels;

pub use port::{About, Broken, Hold, News, Report, Stop, TunnelProvider};
pub use services::{Place, Service};
pub use target::{Host, Target};
pub use tunnels::{TunnelError, Tunnels, Wish};

/// The tunnels that the daemon brings along. `home` is its folder, which has their settings.
pub fn built_in(home: &Path) -> Vec<Arc<dyn TunnelProvider>> {
    vec![
        Arc::new(cloudflare::Cloudflare::new(home)),
        Arc::new(tailscale::Tailscale::default()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_tunnels_are_built_in() {
        let all = built_in(Path::new("/"));
        let all = all
            .iter()
            .map(|one| (&*one.about().id, &*one.about().plugin));
        let expected = [
            ("cloudflared", "cloudflared-tunnel"),
            ("tailscale-funnel", "tailscale-funnel"),
        ];
        assert!(all.eq(expected));
    }
}
