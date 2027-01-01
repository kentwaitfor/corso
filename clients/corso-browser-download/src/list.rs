use std::fmt;
use std::str::FromStr;

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

/// Signed before the list, so that a signature for anything else never counts for one.
const PURPOSE: &str = "corso-browser-list/1\n";

/// The public half of the key that signs lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key([u8; 32]);

impl Key {
    #[must_use]
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The maintainer's. Without one, no list counts.
    #[must_use]
    pub fn ours() -> Vec<Self> {
        let lines = include_str!("../keys.txt").lines();
        lines.filter_map(from_hex).map(Self).collect()
    }
}

/// Why a list does not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("The list of browsers cannot be read.")]
    Unreadable,
    #[error("The list of browsers has no signature of ours.")]
    NotOurs,
}

/// Counts the lists. One with a lower number is older.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Number(u64);

/// The version of Chromium, such as 156.0.8078.149.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version([u32; 4]);

impl FromStr for Version {
    type Err = Refused;

    fn from_str(text: &str) -> Result<Self, Refused> {
        let is_plain = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        let parts = text.split('.').map(|part| {
            let part = Some(part).filter(|part| is_plain(part));
            part.and_then(|part| part.parse().ok())
        });
        let parts: Option<Vec<u32>> = parts.collect();
        let parts = parts.and_then(|parts| parts.try_into().ok());
        parts.map(Self).ok_or(Refused::Unreadable)
    }
}

impl TryFrom<String> for Version {
    type Error = Refused;

    fn try_from(text: String) -> Result<Self, Refused> {
        text.parse()
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, build, patch] = self.0;
        write!(f, "{major}.{minor}.{build}.{patch}")
    }
}

/// What a download is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    LinuxX64,
    LinuxArm64,
    MacArm64,
}

impl System {
    /// `None` where there is no browser to download.
    #[must_use]
    pub const fn here() -> Option<Self> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Self::LinuxX64)
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            Some(Self::LinuxArm64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Self::MacArm64)
        } else {
            None
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::LinuxX64 => "linux-x64",
            Self::LinuxArm64 => "linux-arm64",
            Self::MacArm64 => "darwin-arm64",
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    list: String,
    signature: String,
}

#[derive(Deserialize)]
struct Written {
    number: Number,
    builds: Vec<WrittenBuild>,
}

#[derive(Deserialize)]
struct WrittenBuild {
    system: String,
    speaks: u32,
    version: Version,
    file: String,
    size: u64,
    sha256: String,
}

/// A list that the maintainer signed.
#[derive(Debug)]
pub struct List {
    number: Number,
    builds: Vec<(String, u32, Build)>,
}

/// One download of a signed list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub(crate) version: Version,
    pub(crate) file: String,
    pub(crate) size: u64,
    pub(crate) sha256: [u8; 32],
}

impl Build {
    #[must_use]
    pub const fn version(&self) -> Version {
        self.version
    }

    /// The name of the file beside the list.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// How many bytes there are to download.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }
}

impl List {
    /// Any of the keys may have signed it, so that a new key can follow an old one.
    ///
    /// # Errors
    ///
    /// If none of them did, or if it is no list.
    pub fn open(text: &str, keys: &[Key]) -> Result<Self, Refused> {
        let envelope: Envelope = serde_json::from_str(text).map_err(|_| Refused::Unreadable)?;
        let signature = STANDARD.decode(envelope.signature);
        let signature = signature.map_err(|_| Refused::Unreadable)?;
        let signed = [PURPOSE, &envelope.list].concat();
        let is_ours = keys.iter().any(|Key(key)| {
            let key = UnparsedPublicKey::new(&ED25519, key);
            key.verify(signed.as_bytes(), &signature).is_ok()
        });
        if !is_ours {
            return Err(Refused::NotOurs);
        }
        let written = serde_json::from_str(&envelope.list).map_err(|_| Refused::Unreadable)?;
        let Written { number, builds } = written;
        let builds = builds.into_iter().map(|build| {
            let (system, speaks) = (build.system.clone(), build.speaks);
            Ok((system, speaks, build.read()?))
        });
        Ok(Self {
            number,
            builds: builds.collect::<Result<_, _>>()?,
        })
    }

    #[must_use]
    pub const fn number(&self) -> Number {
        self.number
    }

    /// The newest for this system that understands this app. `speaks` counts the changes of the messages between both.
    #[must_use]
    pub fn newest(&self, system: System, speaks: u32) -> Option<&Build> {
        let fitting = self
            .builds
            .iter()
            .filter(|(name, number, _)| name == system.name() && *number == speaks);
        fitting
            .map(|(_, _, build)| build)
            .max_by_key(|build| build.version)
    }
}

impl WrittenBuild {
    fn read(self) -> Result<Build, Refused> {
        // It becomes part of an address.
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b".-_".contains(&byte);
        if self.file.is_empty() || !self.file.bytes().all(is_plain) {
            return Err(Refused::Unreadable);
        }
        Ok(Build {
            version: self.version,
            file: self.file,
            size: self.size,
            sha256: from_hex(&self.sha256).ok_or(Refused::Unreadable)?,
        })
    }
}

fn from_hex(text: &str) -> Option<[u8; 32]> {
    let digits = text.chars().map(|digit| digit.to_digit(16));
    let digits = digits.collect::<Option<Vec<_>>>()?;
    let bytes = digits.chunks(2).map(|pair| match pair {
        [high, low] => u8::try_from(high * 16 + low).ok(),
        _ => None,
    });
    bytes.collect::<Option<Vec<_>>>()?.try_into().ok()
}
