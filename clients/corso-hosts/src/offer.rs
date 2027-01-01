//! What a daemon prints for pairing: `relay://`, `#connect=` and `#offer=`.

use serde_json::Value;
use url::Url;

use crate::address::first;
use crate::javascript::{decode_base64_url, decode_uri_component, trim};
use crate::{DaemonKey, Endpoint, Password, RelayRoute, ServerId};

const CONNECT: &str = "#connect=";
const OFFER: &str = "#offer=";

/// Whether a text looks like one. Reading it can still fail.
pub fn is_pairing_link(text: &str) -> bool {
    let text = trim(text);
    let scheme = text.get(..8).unwrap_or_default();
    scheme.eq_ignore_ascii_case("relay://") || text.contains(CONNECT) || text.contains(OFFER)
}

/// How to reach a daemon through a relay, and the key that proves it is that daemon.
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub server_id: ServerId,
    pub key: DaemonKey,
    /// Of the relay.
    pub endpoint: Endpoint,
    pub use_tls: Option<bool>,
    /// The way to the daemon in the relay, where that isn't its own id.
    pub route: Option<RelayRoute>,
    /// The daemon only accepts connections with the newer protection.
    pub needs_protected: bool,
    pub password: Option<Password>,
}

/// Whoever has the link can pair, so it stays out of logs.
impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer").finish_non_exhaustive()
    }
}

/// Why a text is no link for pairing, in the original's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotAnOffer {
    /// For a broken `#offer=`, the original shows what the browser or its own library for schemas
    /// says. That is not repeated here.
    #[error("Invalid pairing link")]
    Offer,
    #[error("URI malformed")]
    Encoding,
    #[error("Invalid relay connection URI")]
    Uri,
    #[error("Relay connection URI requires a server id and key")]
    NoDaemon,
    #[error("Invalid host:port: port must be between 1 and 65535")]
    Port,
    #[error("Relay connection URI has an unsupported security mode")]
    Security,
    #[error("Relay connection URI has duplicate route parameters")]
    TwoRoutes,
    #[error("Relay connection URI has an invalid route")]
    Route,
}

impl std::str::FromStr for Offer {
    type Err = NotAnOffer;

    fn from_str(text: &str) -> Result<Self, NotAnOffer> {
        let text = trim(text);
        if text.contains(OFFER) {
            from_offer(text).ok_or(NotAnOffer::Offer)
        } else {
            from_uri(text)
        }
    }
}

fn from_offer(text: &str) -> Option<Offer> {
    let (_, encoded) = text.split_once(OFFER)?;
    let bytes = decode_base64_url(trim(encoded))?;
    let json = std::str::from_utf8(&bytes).ok()?;
    let offer: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let relay = &offer["relay"];
    let route = match offer["v"].as_f64()? {
        2. => None,
        3. => Some(RelayRoute::new(relay["routeId"].as_str()?)?),
        _ => return None,
    };
    Some(Offer {
        server_id: ServerId::new(offer["serverId"].as_str()?)?,
        key: DaemonKey::new(offer["daemonPublicKeyB64"].as_str()?)?,
        endpoint: Endpoint::read(relay["endpoint"].as_str()?)?,
        use_tls: match relay.get("useTls") {
            None => None,
            Some(value) => Some(value.as_bool()?),
        },
        route,
        needs_protected: is_protected(offer.get("minimumSecurityMode").map(Value::as_str))?,
        password: None,
    })
}

/// What is wrong is found in the original's order.
fn from_uri(text: &str) -> Result<Offer, NotAnOffer> {
    let decoded = |text: &str| decode_uri_component(text).ok_or(NotAnOffer::Encoding);
    let url = match text.split_once(CONNECT) {
        Some((_, encoded)) => Url::parse(&decoded(encoded)?),
        None => Url::parse(text),
    };
    let url = url.ok().filter(|url| url.scheme() == "relay");
    let url = url.ok_or(NotAnOffer::Uri)?;
    let host = url.host_str().filter(|host| !host.is_empty());
    let (host, port) = host.zip(url.port()).ok_or(NotAnOffer::Uri)?;
    if !url.username().is_empty() || url.password().is_some_and(|it| !it.is_empty()) {
        return Err(NotAnOffer::Uri);
    }
    let server_id = decoded(url.path().get(1..).unwrap_or_default())?;
    let server_id = Some(server_id).filter(|id| !id.contains('/'));
    let server_id = server_id.and_then(|id| ServerId::new(&id));
    let key = first(&url, "key").and_then(|key| DaemonKey::new(&key));
    let (server_id, key) = server_id.zip(key).ok_or(NotAnOffer::NoDaemon)?;
    let endpoint = Endpoint::read(&format!("{host}:{port}")).ok_or(NotAnOffer::Port)?;
    let security = first(&url, "security");
    let needs_protected = is_protected(security.as_deref().map(Some));
    let needs_protected = needs_protected.ok_or(NotAnOffer::Security)?;
    let mut routes = url.query_pairs().filter(|(name, _)| name == "route");
    let route = routes.next();
    if routes.next().is_some() {
        return Err(NotAnOffer::TwoRoutes);
    }
    let route = route.map(|(_, route)| RelayRoute::new(&route).ok_or(NotAnOffer::Route));
    Ok(Offer {
        server_id,
        key,
        endpoint,
        use_tls: Some(first(&url, "ssl").as_deref() == Some("true")),
        route: route.transpose()?,
        needs_protected,
        password: first(&url, "password").and_then(Password::new),
    })
}

/// Nothing for a protection that isn't known.
fn is_protected(mode: Option<Option<&str>>) -> Option<bool> {
    match mode {
        None => Some(false),
        Some(Some("protected")) => Some(true),
        Some(_) => None,
    }
}
