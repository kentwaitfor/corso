//! What a new worktree is going to be, in the form in which plugins read and change it.

use serde::{Deserialize, Serialize};

use super::offered::{Fork, Offered, OfferedAt};
use crate::remotes::HostKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRequest {
    /// The folder of the repository.
    pub repo_root: String,
    /// The checkout that somebody asked in.
    pub source_checkout: String,
    pub branch: String,
    /// The name of the worktree.
    pub slug: String,
    /// Where it will be.
    pub path: String,
    #[serde(flatten)]
    pub kind: RequestKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum RequestKind {
    /// A new branch.
    BranchOff {
        base_ref: String,
        /// Where it starts if that is not its base.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_point: Option<String>,
    },
    /// A branch that is there already.
    CheckoutBranch,
    /// The branch of a pull request.
    CheckoutChangeRequest {
        forge: String,
        change_request_number: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_repository: Option<String>,
        #[serde(flatten)]
        facts: ChangeRequestFacts,
    },
    /// The same in the words of older plugins.
    CheckoutGithubPr {
        github_pr_number: u64,
        #[serde(flatten)]
        facts: ChangeRequestFacts,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestFacts {
    pub head_ref: String,
    pub base_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_repository_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_refs: Option<Vec<CheckoutRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_remote_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_origin_head: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_name: Option<String>,
    pub remote_ref: String,
}

impl RequestKind {
    /// The same new branch with the full name of its base.
    #[must_use]
    pub fn with_base(self, base: &str) -> Self {
        match self {
            Self::BranchOff { start_point, .. } => Self::BranchOff {
                base_ref: base.to_owned(),
                start_point,
            },
            other => other,
        }
    }

    /// `base` is the branch that shall get the commits of the pull request.
    pub fn offered(offered: &Offered, base: String) -> Self {
        let fork = offered.fork.as_ref();
        let owner = fork.and_then(|fork| fork.owner.clone());
        let address = fork.and_then(|fork| fork.address.clone());
        let places = offered.at.iter().map(|place| CheckoutRef {
            remote_name: Some(place.remote.clone()),
            remote_ref: place.reference.clone(),
        });
        Self::CheckoutChangeRequest {
            forge: offered.host.id().to_owned(),
            change_request_number: offered.number,
            head_repository: fork.map(|_| Fork::shown(owner.as_deref(), address.as_deref())),
            facts: ChangeRequestFacts {
                head_ref: offered.head.clone(),
                base_ref: base,
                head_repository_owner: owner,
                checkout_refs: Some(places.collect()),
                push_remote_url: address,
                track_origin_head: offered.is_here().then_some(true),
            },
        }
    }
}

impl ChangeRequestFacts {
    /// `before` is what the pull request was before somebody changed it, if this was one at all.
    pub fn into_offered(
        self,
        number: u64,
        head_repository: Option<&str>,
        before: Option<Offered>,
    ) -> Offered {
        let is_here = self.track_origin_head == Some(true);
        let is_fork = self.push_remote_url.is_some()
            || self.head_repository_owner.is_some()
            || head_repository.is_some();
        let places = self.checkout_refs.unwrap_or_else(|| {
            vec![CheckoutRef {
                remote_name: None,
                remote_ref: format!("refs/pull/{number}/head"),
            }]
        });
        let at = places.into_iter().map(|place| OfferedAt {
            remote: place.remote_name.unwrap_or_else(|| "origin".to_owned()),
            reference: place.remote_ref,
        });
        Offered {
            number,
            head: self.head_ref,
            base: self.base_ref,
            at: at.collect(),
            fork: is_fork.then_some(Fork {
                owner: self.head_repository_owner,
                address: self.push_remote_url,
                keeps_name: false,
            }),
            has_branch: is_fork || is_here,
            host: before
                .as_ref()
                .map_or(HostKind::GitHub, |before| before.host),
            untrusted: before.and_then(|before| before.untrusted),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json, to_value};

    use super::*;
    use crate::git::Source;

    fn request(kind: RequestKind) -> WorktreeRequest {
        WorktreeRequest {
            repo_root: "/repo".into(),
            source_checkout: "/repo".into(),
            branch: "ann/fix".into(),
            slug: "ann-fix".into(),
            path: "/all/ann-fix".into(),
            kind,
        }
    }

    #[test]
    fn a_pull_request_of_a_fork_is_the_same_after_a_plugin_saw_it() {
        let offered = Offered {
            number: 7,
            head: "fix".into(),
            base: "main".into(),
            at: vec![OfferedAt {
                remote: "origin".into(),
                reference: "refs/pull/7/head".into(),
            }],
            fork: Some(Fork {
                owner: Some("ann".into()),
                address: Some("git@github.com:ann/app.git".into()),
                keeps_name: false,
            }),
            has_branch: true,
            host: HostKind::GitHub,
            untrusted: Source::of_pull_request("github", 7, "ann/app"),
        };
        let asked = request(RequestKind::offered(&offered, "main".into()));
        let shown = to_value(&asked).unwrap();
        let expected = json!({
            "repoRoot": "/repo", "sourceCheckout": "/repo", "branch": "ann/fix",
            "slug": "ann-fix", "path": "/all/ann-fix",
            "kind": "checkout-change-request", "forge": "github", "changeRequestNumber": 7,
            "headRepository": "ann/app", "headRef": "fix", "baseRef": "main",
            "headRepositoryOwner": "ann",
            "checkoutRefs": [{ "remoteName": "origin", "remoteRef": "refs/pull/7/head" }],
            "pushRemoteUrl": "git@github.com:ann/app.git",
        });
        assert_eq!(shown, expected);
        let back: WorktreeRequest = from_value(shown).unwrap();
        assert_eq!(back, asked);
        let RequestKind::CheckoutChangeRequest {
            facts,
            head_repository,
            ..
        } = back.kind
        else {
            panic!("another kind");
        };
        let same = facts.into_offered(7, head_repository.as_deref(), Some(offered.clone()));
        assert_eq!(same, offered);
    }

    #[test]
    fn other_kinds_have_only_what_they_need() {
        let new = request(RequestKind::BranchOff {
            base_ref: "refs/heads/main".into(),
            start_point: None,
        });
        let shown = to_value(&new).unwrap();
        assert_eq!(shown["kind"], "branch-off");
        assert_eq!(shown.get("startPoint"), None);
        assert_eq!(from_value::<WorktreeRequest>(shown).unwrap(), new);
        let old = json!({
            "repoRoot": "/repo", "sourceCheckout": "/repo", "branch": "fix", "slug": "fix",
            "path": "/all/fix", "kind": "checkout-github-pr", "githubPrNumber": 3,
            "headRef": "fix", "baseRef": "main", "trackOriginHead": true,
        });
        let old: WorktreeRequest = from_value(old).unwrap();
        let RequestKind::CheckoutGithubPr {
            facts,
            github_pr_number,
        } = old.kind
        else {
            panic!("another kind");
        };
        let offered = facts.into_offered(github_pr_number, None, None);
        assert!(offered.is_here());
        assert_eq!(offered.at[0].reference, "refs/pull/3/head");
    }
}
