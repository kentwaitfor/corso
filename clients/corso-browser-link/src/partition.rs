use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};

/// The name of a [`Partition`], and of its folder. So it has only small letters of English, digits and `-`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartitionName(String);

/// A place of its own for the cookies and data of pages.
///
/// What belongs to another host has a name of its own kind, and is there only together with a proxy. So its pages can
/// never go out from this computer by mistake.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Kept", into = "Kept")]
pub struct Partition {
    name: PartitionName,
    proxy: Option<NonZeroU16>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy: Option<NonZeroU16>,
}

const LONGEST: usize = 128;
const OF_HOST: &str = "host-";

impl PartitionName {
    /// `None` if no folder should have this name.
    fn new(name: String) -> Option<Self> {
        let is_part = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        let is_name = !name.is_empty() && name.len() <= LONGEST && name.bytes().all(is_part);
        is_name.then_some(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Partition {
    /// Its pages go out from this computer. `None` if the name is of another host, or of no folder.
    pub fn new(name: String) -> Option<Self> {
        let name = PartitionName::new(name).filter(|name| !name.0.starts_with(OF_HOST))?;
        Some(Self { name, proxy: None })
    }

    /// Its pages reach the network only through the SOCKS5 proxy at this port of this computer. The name gets a start
    /// that no other partition has.
    pub fn of_host(name: &str, proxy: NonZeroU16) -> Option<Self> {
        let name = PartitionName::new(format!("{OF_HOST}{name}"))?;
        let proxy = Some(proxy);
        Some(Self { name, proxy })
    }

    pub fn name(&self) -> &PartitionName {
        &self.name
    }

    pub fn proxy(&self) -> Option<NonZeroU16> {
        self.proxy
    }
}

impl From<Partition> for Kept {
    fn from(Partition { name, proxy }: Partition) -> Self {
        let name = name.0;
        Self { name, proxy }
    }
}

impl TryFrom<Kept> for Partition {
    type Error = &'static str;

    fn try_from(Kept { name, proxy }: Kept) -> Result<Self, Self::Error> {
        let partition = match (proxy, name.strip_prefix(OF_HOST)) {
            (Some(proxy), Some(name)) => Self::of_host(name, proxy),
            (Some(_), None) => None,
            (None, _) => Self::new(name),
        };
        partition.ok_or("not a partition")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_are_taken() {
        let work = Partition::new("profile-work-2".into()).unwrap();
        assert_eq!(work.name().as_str(), "profile-work-2");
        for name in ["", "..", "a/b", "Work", "a b", "é", &"a".repeat(129)] {
            assert_eq!(Partition::new(name.into()), None, "{name}");
        }
        assert!(serde_json::from_str::<Partition>(r#"{"name":"../work"}"#).is_err());
    }

    #[test]
    fn a_host_never_goes_without_its_proxy() {
        let port = NonZeroU16::new(5000).unwrap();
        let host = Partition::of_host("a1-profile-work", port).unwrap();
        assert_eq!(host.name().as_str(), "host-a1-profile-work");
        assert_eq!(host.proxy(), Some(port));
        assert_eq!(Partition::new("host-a1".into()), None);
        let text = serde_json::to_string(&host).unwrap();
        assert_eq!(serde_json::from_str::<Partition>(&text).unwrap(), host);
        for wrong in [
            r#"{"name":"host-a1"}"#,
            r#"{"name":"profile-work","proxy":5000}"#,
            r#"{"name":"host-a1","proxy":0}"#,
        ] {
            assert!(serde_json::from_str::<Partition>(wrong).is_err(), "{wrong}");
        }
    }
}
