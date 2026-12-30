//! Others can change a new worktree before it is made, and do something in it before anybody works there.

use std::path::Path;

use corso_core::git::{NewName, Offered, RequestKind, WorktreeRequest};
use futures_util::future::BoxFuture;

use super::{Intent, NotMade, current, first_folder, folder_for, offered, read_refs, start};
use crate::Places;

/// A worktree that is there, but does not belong to a workspace yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh {
    pub path: String,
    pub branch: String,
    /// The checkout that somebody asked in.
    pub source_checkout: String,
    /// Its files are from somebody that the user does not trust.
    pub is_untrusted: bool,
}

/// Copying the ignored files that a project names is a plugin in Paseo, and all plugins have an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    BeforeIncludes,
    AfterIncludes,
}

/// Is asked about new worktrees. An error says why there must not be one.
pub trait Changing: Send + Sync {
    /// Whether somebody wants to change them. It takes time to find out what they will be.
    fn is_wanted(&self) -> bool;

    fn before(&self, request: WorktreeRequest) -> BoxFuture<'_, Result<WorktreeRequest, String>>;

    fn after(&self, fresh: Fresh, moment: Moment) -> BoxFuture<'_, Result<(), String>>;
}

/// What will be made after others had their say, in the form for plugins too. `changing` is left out if nobody wants
/// to change anything.
pub(super) async fn change(
    changing: Option<&dyn Changing>,
    repository: &str,
    source: &str,
    all: &Path,
    name: &NewName,
    intent: Intent,
) -> Result<(NewName, Intent, WorktreeRequest), NotMade> {
    let checkout = Places::of(source).await.ok_or(NotMade::NoRepository)?;
    let (branch, kind) = describe(repository, &intent).await?;
    let path = folder_for(&first_folder(repository).await, name, all);
    let request = WorktreeRequest {
        repo_root: repository.to_owned(),
        source_checkout: checkout.root,
        branch,
        slug: name.as_str().to_owned(),
        path: path.to_string_lossy().into_owned(),
        kind,
    };
    let Some(changing) = changing else {
        return Ok((name.clone(), intent, request));
    };
    let changed = changing.before(request).await.map_err(NotMade::Refused)?;
    let name = NewName::new(&changed.slug)?;
    let intent = intent.changed(changed.branch.clone(), changed.kind.clone());
    Ok((name, intent, changed))
}

/// The branch, and the rest.
async fn describe(repository: &str, intent: &Intent) -> Result<(String, RequestKind), NotMade> {
    Ok(match intent {
        Intent::New {
            branch,
            base,
            start: from,
            ..
        } => {
            let refs = read_refs(repository).await?;
            let base_ref = match base {
                Some(asked) => start(repository, &refs, asked).await?,
                None => {
                    let current = current(repository).await;
                    let base = refs.base(current.as_deref()).ok_or(NotMade::NoBase)?;
                    base.reference
                }
            };
            let start_point = from.clone();
            let kind = RequestKind::BranchOff {
                base_ref,
                start_point,
            };
            (branch.clone(), kind)
        }
        Intent::Known { branch, .. } => (branch.clone(), RequestKind::CheckoutBranch),
        Intent::Offered { branch, offered } => {
            let base = offered::base_name(repository, &offered.base).await?;
            (branch.clone(), RequestKind::offered(offered, base))
        }
    })
}

impl Intent {
    fn changed(self, branch: String, kind: RequestKind) -> Self {
        // Nobody can say that the user trusts somebody.
        let (from, untrusted, before) = match self {
            Self::New {
                start, untrusted, ..
            } => (start, untrusted, None),
            Self::Known { untrusted, .. } => (None, untrusted, None),
            Self::Offered { offered, .. } => (None, offered.untrusted.clone(), Some(offered)),
        };
        let offered = |offered: Offered| Self::Offered {
            branch: branch.clone(),
            offered: Box::new(Offered {
                untrusted: untrusted.clone(),
                ..offered
            }),
        };
        let before = before.map(|before| *before);
        match kind {
            RequestKind::BranchOff { base_ref, .. } => Self::New {
                branch,
                base: Some(base_ref),
                start: from,
                is_fresh: false,
                untrusted,
            },
            RequestKind::CheckoutBranch => Self::Known { branch, untrusted },
            RequestKind::CheckoutChangeRequest {
                change_request_number: number,
                head_repository,
                facts,
                ..
            } => offered(facts.into_offered(number, head_repository.as_deref(), before)),
            RequestKind::CheckoutGithubPr {
                github_pr_number: number,
                facts,
            } => offered(facts.into_offered(number, None, before)),
        }
    }
}
