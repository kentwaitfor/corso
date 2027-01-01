use serde::{Deserialize, Serialize};

/// A place of its own for the cookies and data of pages. It is also the name of a folder, so it has only small letters
/// of English, digits and `-`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Partition(String);

const LONGEST: usize = 128;

impl Partition {
    /// `None` if no folder should have this name.
    pub fn new(name: String) -> Option<Self> {
        let is_part = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        let is_name = !name.is_empty() && name.len() <= LONGEST && name.bytes().all(is_part);
        is_name.then_some(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<Partition> for String {
    fn from(partition: Partition) -> Self {
        partition.0
    }
}

impl TryFrom<String> for Partition {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::new(name).ok_or("not the name of a partition")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_are_taken() {
        assert_eq!(
            Partition::new("profile-work-2".into()).unwrap().as_str(),
            "profile-work-2"
        );
        for name in ["", "..", "a/b", "Work", "a b", "é", &"a".repeat(129)] {
            assert_eq!(Partition::new(name.into()), None, "{name}");
        }
        assert!(serde_json::from_str::<Partition>("\"../work\"").is_err());
    }
}
