//! Where a client may go. Everything that the daemon's computer reaches is fine, but for the addresses at which clouds
//! give the secrets of a computer to whoever asks from there.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;

use corso_tunnel_frames::Reason;

/// Where Alibaba's cloud tells secrets.
const ALIBABA: Ipv4Addr = Ipv4Addr::new(100, 100, 100, 200);
/// Where Amazon's cloud tells secrets over IPv6.
const AMAZON: Ipv6Addr = Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254);
/// Where Google's cloud does.
const GOOGLE: [&str; 2] = ["metadata.google.internal", "metadata.goog"];

/// Why there is no connection. The texts are Paseo's, because clients show them.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("Invalid destination host")]
    NoHost,
    #[error("Destination address is blocked by daemon tunnel policy: {0}")]
    Address(String),
    #[error("Destination hostname is blocked by daemon tunnel policy: {0}")]
    Name(String),
    #[error("Destination {name} resolved to blocked address {address}")]
    Resolved { name: String, address: IpAddr },
    #[error("No DNS records found for {0}")]
    Empty(String),
    #[error("Failed to resolve {0}: getaddrinfo ENOTFOUND {0}")]
    Unknown(String),
}

impl Refused {
    pub fn reason(&self) -> Reason {
        match self {
            Self::NoHost => Reason::ProtocolError,
            Self::Address(_) | Self::Name(_) | Self::Resolved { .. } => Reason::PolicyDenied,
            Self::Empty(_) | Self::Unknown(_) => Reason::DnsFailed,
        }
    }
}

/// The addresses to try, in this order. The name is looked up only here, so that it cannot lead to another address
/// after the check.
pub async fn resolve(host: &str, port: NonZeroU16) -> Result<Vec<SocketAddr>, Refused> {
    let port = port.get();
    let find = async |name: String| {
        let found = tokio::net::lookup_host((name, port)).await?;
        Ok(found.map(|address| address.ip()).collect())
    };
    let found = allowed(host, find).await?;
    Ok(found.into_iter().map(|ip| (ip, port).into()).collect())
}

async fn allowed(
    host: &str,
    find: impl AsyncFnOnce(String) -> std::io::Result<Vec<IpAddr>>,
) -> Result<Vec<IpAddr>, Refused> {
    let host = host.trim();
    if host.is_empty() || host.contains('\0') || host.contains(char::is_whitespace) {
        return Err(Refused::NoHost);
    }
    let inside = host.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
    let host = inside.unwrap_or(host);
    let literal = host.split('%').next().unwrap_or(host).parse::<IpAddr>();
    if let Ok(address) = literal {
        return match is_blocked(address) {
            true => Err(Refused::Address(host.into())),
            false => Ok(vec![address]),
        };
    }
    let name = host.to_lowercase().trim_end_matches('.').to_owned();
    let is_google = GOOGLE.iter().any(|known| {
        let before = name.strip_suffix(known);
        before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
    });
    if is_google {
        return Err(Refused::Name(name));
    }
    // These names always mean this computer, also if its own lookup does not know them.
    let is_local = name == "localhost" || name.ends_with(".localhost");
    let found = match find(name.clone()).await {
        Ok(found) if !found.is_empty() => found,
        _ if is_local => vec![Ipv4Addr::LOCALHOST.into()],
        Ok(_) => return Err(Refused::Empty(name)),
        Err(_) => return Err(Refused::Unknown(name)),
    };
    // One bad address is enough, because the name can be made to change between them.
    match found.iter().find(|address| is_blocked(**address)) {
        Some(&address) => Err(Refused::Resolved { name, address }),
        None => Ok(found),
    }
}

fn is_blocked(address: IpAddr) -> bool {
    match address.to_canonical() {
        // All clouds but one use an address of the first kind.
        IpAddr::V4(address) => address.is_link_local() || address == ALIBABA,
        IpAddr::V6(address) => address.is_unicast_link_local() || address == AMAZON,
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    async fn at(host: &str, found: &[&str]) -> Result<Vec<String>, Refused> {
        let found = found.iter().map(|one| one.parse().unwrap()).collect();
        let allowed = allowed(host, async |_| Ok(found)).await?;
        Ok(allowed.iter().map(ToString::to_string).collect())
    }

    #[tokio::test]
    async fn the_secrets_of_clouds_are_out_of_reach() {
        let addresses = [
            "169.254.169.254",
            "169.254.0.1",
            "100.100.100.200",
            "fe80::1",
            "[fe80::1%en0]",
            "febf::1",
            "fd00:ec2::254",
            "::ffff:169.254.169.254",
            "[::ffff:a9fe:a9fe]",
            "::ffff:100.100.100.200",
        ];
        for address in addresses {
            let refused = at(address, &[]).await.unwrap_err();
            assert_eq!(refused.reason(), Reason::PolicyDenied, "{address}");
        }
        let names = [
            "metadata.google.internal",
            "METADATA.google.internal.",
            "a.metadata.goog",
            "metadata.goog..",
        ];
        for name in names {
            let refused = at(name, &["1.1.1.1"]).await.unwrap_err();
            assert!(matches!(refused, Refused::Name(_)), "{name}");
        }
        let refused = at("a.test", &["1.1.1.1", "::ffff:169.254.169.254"]).await;
        assert_eq!(refused.unwrap_err().reason(), Reason::PolicyDenied);
    }

    #[tokio::test]
    async fn everything_else_is_fine() {
        let own = [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "100.100.100.201",
            "::1",
            "fd00:ec2::253",
        ];
        for address in own {
            assert_eq!(at(address, &[]).await.unwrap(), [address]);
        }
        assert_eq!(at(" [::1] ", &[]).await.unwrap(), ["::1"]);
        let names = ["Example.TEST.", "xmetadata.goog"];
        for name in names {
            assert_eq!(at(name, &["1.1.1.1"]).await.unwrap(), ["1.1.1.1"]);
        }
        for wrong in ["", " ", "a b", "a\0b", "a\nb"] {
            assert_eq!(at(wrong, &["1.1.1.1"]).await, Err(Refused::NoHost));
        }
    }

    #[tokio::test]
    async fn a_name_of_this_computer_needs_no_lookup() {
        let fails = async |_| Err(io::Error::other("no such name"));
        for name in ["localhost", "web.localhost", "Web.LocalHost."] {
            let local = [IpAddr::from(Ipv4Addr::LOCALHOST)];
            assert_eq!(allowed(name, fails).await.unwrap(), local);
            assert_eq!(at(name, &[]).await.unwrap(), ["127.0.0.1"]);
        }
        let refused = allowed("a.test", fails).await.unwrap_err();
        let expected = "Failed to resolve a.test: getaddrinfo ENOTFOUND a.test";
        assert_eq!(refused.to_string(), expected);
        assert_eq!(refused.reason(), Reason::DnsFailed);
        let empty = at("a.test", &[]).await.unwrap_err();
        assert_eq!(empty.to_string(), "No DNS records found for a.test");
    }
}
