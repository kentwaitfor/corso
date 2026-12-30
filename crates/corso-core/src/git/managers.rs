//! Worktrees that somebody else makes and deletes for the daemon, in the form in which plugins read about them.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::WorktreeRequest;

/// The plugin that takes care of a worktree. It is not empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ManagerId(String);

impl ManagerId {
    pub fn new(id: &str) -> Option<Self> {
        (!id.is_empty()).then(|| Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManagerId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        Self::new(&id).ok_or("expected the id of a plugin")
    }
}

impl fmt::Display for ManagerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A worktree that is wanted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToMake {
    #[serde(flatten)]
    pub request: WorktreeRequest,
    /// Its files are from somebody that the user does not trust, so that nothing of its own may run.
    #[serde(rename = "untrusted")]
    pub is_untrusted: bool,
    /// The newest commit of a pull request.
    #[serde(rename = "headSha", skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// A worktree that was deleted and is wanted again, at the same place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToRestore {
    pub repo_root: String,
    pub path: String,
    pub target: Target,
    pub base_ref: Option<String>,
    #[serde(rename = "untrusted")]
    pub is_untrusted: bool,
}

/// What it has to have checked out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Target {
    Branch {
        branch: String,
    },
    Commit {
        commit: String,
    },
    /// Nobody knows what it had, so it gets a new branch.
    FromBase {
        branch: String,
        base_ref: String,
    },
}

/// A worktree that has to go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToRemove {
    pub repo_root: String,
    pub path: String,
    pub branch: Option<String>,
    pub reason: Reason,
    /// Also if something is lost with it.
    pub force: bool,
    #[serde(rename = "untrusted")]
    pub is_untrusted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Archive,
    /// It was just made, and then something went wrong.
    Rollback,
}

#[cfg(test)]
mod tests {
    use serde_json::{json, to_value};

    use super::*;
    use crate::git::RequestKind;

    #[test]
    fn plugins_read_these_in_paseos_form() {
        let request = WorktreeRequest {
            repo_root: "/repo".into(),
            source_checkout: "/repo".into(),
            branch: "a".into(),
            slug: "a".into(),
            path: "/all/a".into(),
            kind: RequestKind::CheckoutBranch,
        };
        let make = ToMake {
            request,
            is_untrusted: true,
            head: None,
        };
        let expected = json!({
            "repoRoot": "/repo", "sourceCheckout": "/repo", "branch": "a", "slug": "a", "path": "/all/a",
            "kind": "checkout-branch", "untrusted": true,
        });
        assert_eq!(to_value(make).unwrap(), expected);
        let restore = ToRestore {
            repo_root: "/repo".into(),
            path: "/all/a".into(),
            target: Target::FromBase {
                branch: "restored/1".into(),
                base_ref: "refs/heads/main".into(),
            },
            base_ref: None,
            is_untrusted: false,
        };
        let expected = json!({
            "repoRoot": "/repo", "path": "/all/a", "baseRef": null, "untrusted": false,
            "target": { "type": "from-base", "branch": "restored/1", "baseRef": "refs/heads/main" },
        });
        assert_eq!(to_value(restore).unwrap(), expected);
        assert_eq!(to_value(Reason::Rollback).unwrap(), "rollback");
        assert!(serde_json::from_str::<ManagerId>(r#""""#).is_err());
    }
}
