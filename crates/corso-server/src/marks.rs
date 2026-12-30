//! What the log says about a connection in each line about it, with the names that Paseo uses.

use std::net::IpAddr;

use axum::http::{HeaderMap, HeaderName, header};
use corso_system::log_values::Shared;
use uuid::Uuid;

/// A connection that came to this daemon's own address.
pub fn direct(address: Option<IpAddr>, headers: &HeaderMap) -> Shared {
    let peer = match address {
        None => "local_ipc",
        Some(address) if address.to_canonical().is_loopback() => "loopback",
        Some(_) => "external",
    };
    let header = |name: HeaderName| headers.get(name).and_then(|value| value.to_str().ok());
    connection("direct", peer)
        .with("host", header(header::HOST))
        .with("origin", header(header::ORIGIN))
        .with("userAgent", header(header::USER_AGENT))
        .with("remoteAddress", address.map(|it| it.to_string()).as_deref())
}

/// One over the relay. `client` is the name that the relay gave it.
pub fn relayed(client: &str) -> Shared {
    connection("relay", "external")
        .with("relayConnectionId", client)
        .with("securityMode", SECURED)
}

/// One that another daemon brings. It has no address of its own.
pub fn channel() -> Shared {
    connection("direct", "local_ipc")
}

/// The daemon takes no client that cannot do this.
const SECURED: &str = "protected";

fn connection(transport: &str, peer: &str) -> Shared {
    let id = format!("conn_{}", Uuid::new_v4().simple());
    Shared::default()
        .with("connectionId", &*id)
        .with("transport", transport)
        .with("peer", peer)
}
