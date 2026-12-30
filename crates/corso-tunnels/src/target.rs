//! What a tunnel leads to.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::num::NonZeroU16;

/// The longest name of a host.
const LONGEST: usize = 253;
/// The longest part of one between two dots.
const LONGEST_PART: usize = 63;

/// A host name or an IP address, without a port or anything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host(String);

impl Host {
    pub fn read(text: &str) -> Option<Self> {
        let is_right = match text.strip_prefix('[') {
            Some(rest) => rest.strip_suffix(']').is_some_and(is_ipv6),
            None => text.parse::<Ipv4Addr>().is_ok() || is_ipv6(text) || is_name(text),
        };
        (text.len() <= LONGEST && is_right).then(|| Self(text.to_owned()))
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_ipv6(text: &str) -> bool {
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    let is_zone = |zone: &str| {
        let fits = |letter: u8| letter.is_ascii_alphanumeric() || b"-.:".contains(&letter);
        !zone.is_empty() && zone.bytes().all(fits)
    };
    address.parse::<Ipv6Addr>().is_ok() && zone.is_none_or(is_zone)
}

fn is_name(text: &str) -> bool {
    let is_part = |part: &str| {
        let inside = |letter: u8| letter.is_ascii_alphanumeric() || letter == b'-';
        (1..=LONGEST_PART).contains(&part.len())
            && part.bytes().all(inside)
            && !part.starts_with('-')
            && !part.ends_with('-')
    };
    text.strip_suffix('.')
        .unwrap_or(text)
        .split('.')
        .all(is_part)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The name of the tunnel that leads there.
    pub id: String,
    pub host: Host,
    pub port: NonZeroU16,
    pub label: Option<String>,
    /// What the address of the tunnel should have in it, if the provider can do that.
    pub slug: Option<String>,
}

impl Target {
    /// Its address for a program that opens tunnels.
    pub fn url(&self) -> String {
        let Self { host, port, .. } = self;
        match host.0.contains(':') && !host.0.starts_with('[') {
            true => format!("http://[{host}]:{port}"),
            false => format!("http://{host}:{port}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_host_is_a_host() {
        let part = "a".repeat(63);
        for right in [
            "127.0.0.1",
            "::1",
            "[::1]",
            "fe80::1%en0",
            "localhost",
            "Dev-Box.example.",
            &part,
        ] {
            assert!(Host::read(right).is_some(), "{right}");
        }
        let long_part = "a".repeat(64);
        let long = format!("{part}.{part}.{part}.{part}");
        for wrong in [
            "",
            "127.0.0.1:8080",
            "localhost:3000",
            "http://127.0.0.1",
            "127.0.0.1/path",
            "127.0.0.1?q=1",
            "127.0.0.1#frag",
            "user@127.0.0.1",
            "local host",
            "[::1]:8080",
            "[not-an-ip]",
            "[127.0.0.1]",
            "::1]",
            "fe80::1%",
            "-a",
            "a..b",
            ".",
            &long_part,
            &long,
        ] {
            assert_eq!(Host::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn an_ipv6_address_gets_brackets() {
        for (host, url) in [
            ("::1", "http://[::1]:80"),
            ("[::1]", "http://[::1]:80"),
            ("127.0.0.1", "http://127.0.0.1:80"),
        ] {
            let host = Host::read(host).unwrap();
            let port = NonZeroU16::new(80).unwrap();
            assert_eq!(
                Target {
                    id: "a".into(),
                    host,
                    port,
                    label: None,
                    slug: None,
                }
                .url(),
                url
            );
        }
    }
}
