//! Worktrees that somebody else makes, deletes and makes again. Whatever they do is checked before it counts.

use std::path::{Path, PathBuf};

use corso_core::git::managers::{ManagerId, Reason, ToMake, ToRemove, ToRestore};
use corso_core::git::{Offered, Worktree, WorktreeRequest};
use futures_util::future::BoxFuture;

use super::{
    Intent, NotMade, Plan, base_of_known, destination, first_folder, offered, prepare, read_refs,
};
use crate::command::{Failure, run};
use crate::removing::{self, Removal};
use crate::worktrees::real;
use crate::{Places, git};

/// Plugins that take care of worktrees. An error is what the user reads.
pub trait Managing: Send + Sync {
    /// Whether somebody wants to make worktrees.
    fn makes(&self) -> bool;

    fn restores(&self, manager: &ManagerId) -> bool;

    /// Returns who made it and where, or `None` if nobody wants to.
    fn make(&self, wanted: ToMake) -> BoxFuture<'_, Result<Option<(ManagerId, String)>, String>>;

    /// Returns where it is, or `None` if this one does not want to.
    fn restore<'a>(
        &'a self,
        manager: &'a ManagerId,
        gone: ToRestore,
    ) -> BoxFuture<'a, Result<Option<String>, String>>;

    /// Returns whether this one did it.
    fn remove<'a>(
        &'a self,
        manager: &'a ManagerId,
        leaving: ToRemove,
    ) -> BoxFuture<'a, Result<bool, String>>;
}

/// Why a worktree of a plugin does not count. The texts are Paseo's.
#[derive(Debug, thiserror::Error)]
pub enum NotAdopted {
    #[error("worktree.{during} failed: {why}")]
    BadPlace { during: &'static str, why: String },
    #[error("returned an already-existing worktree: {0}")]
    Known(String),
    #[error("did not create a Git worktree at: {0}")]
    NoWorktree(String),
    #[error("created a worktree whose root is not the returned path: {0}")]
    NotTheRoot(String),
    #[error("created a worktree outside the repository: {0}")]
    OtherRepository(String),
    #[error("created a worktree enclosing an existing worktree ({inner}): {path}")]
    Around { inner: String, path: String },
    #[error("created a worktree nested inside an existing worktree ({outer}): {path}")]
    Within { outer: String, path: String },
    #[error("created a worktree with a detached HEAD: {0}")]
    Detached(String),
    #[error("checked out {found}, expected change request head {wanted}")]
    OtherCommit { found: String, wanted: String },
    #[error("restored worktree to {found}, expected {wanted}")]
    Elsewhere { found: String, wanted: String },
    #[error("restored {found}, expected branch {wanted}")]
    OtherBranch { found: String, wanted: String },
    #[error("did not restore the expected {what} {wanted}")]
    NotRestored { what: &'static str, wanted: String },
}

impl NotAdopted {
    pub(super) fn by(self, manager: &ManagerId) -> NotMade {
        NotMade::NotAdopted(manager.clone(), Box::new(self))
    }
}

/// A worktree that a plugin says it made.
pub(super) struct Claim<'a> {
    pub repository: &'a str,
    pub manager: &'a ManagerId,
    /// As the plugin says it.
    pub path: &'a str,
    /// All that were there before.
    pub known: &'a [PathBuf],
    pub during: &'static str,
    pub is_untrusted: bool,
}

/// One that is as the plugin says.
pub(super) struct Found {
    pub root: String,
    /// `None` for a commit alone.
    pub branch: Option<String>,
}

/// The worktrees that Git knows, with those whose folder is gone. `None` if it cannot say exactly, as before version
/// 2.36. Then nobody else can make one.
pub(super) async fn known(repository: &str) -> Option<Vec<PathBuf>> {
    let list = ["worktree", "list", "--porcelain", "-z"];
    let list = run(repository, &list).await.ok()?.text();
    let known = Worktree::read(&list).into_iter();
    Some(known.map(|one| real(&one.path).into()).collect())
}

impl Claim<'_> {
    /// Checks everything that Paseo expects of a new worktree.
    pub async fn check(&self, may_be_detached: bool) -> Result<Found, NotMade> {
        let bad = |what: NotAdopted| what.by(self.manager);
        let root = self.place()?;
        let path = Path::new(&root);
        if self.known.iter().any(|known| known == path) {
            return Err(bad(NotAdopted::Known(root)));
        }
        let top = top(&root).await;
        let top = top.ok_or_else(|| bad(NotAdopted::NoWorktree(root.clone())))?;
        if real(&top) != real(&root) {
            return Err(bad(NotAdopted::NotTheRoot(root)));
        }
        if !self.is_ours(&root).await {
            return Err(bad(NotAdopted::OtherRepository(root)));
        }
        let first = real(&first_folder(self.repository).await);
        for known in self.known {
            let shown = known.to_string_lossy().into_owned();
            if known.starts_with(path) {
                let (inner, path) = (shown, root);
                return Err(bad(NotAdopted::Around { inner, path }));
            }
            if known != Path::new(&first) && path.starts_with(known) {
                let (outer, path) = (shown, root);
                return Err(bad(NotAdopted::Within { outer, path }));
            }
        }
        let head = run(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
        let branch = Some(head.text().trim().to_owned());
        let branch = branch.filter(|branch| !branch.is_empty() && branch != "HEAD");
        if branch.is_none() && !may_be_detached {
            return Err(bad(NotAdopted::Detached(root)));
        }
        Ok(Found { root, branch })
    }

    pub fn place(&self) -> Result<String, NotMade> {
        let home = std::env::home_dir();
        let place = destination::place(self.path, self.repository, home.as_deref());
        place.map_err(|why| {
            let during = self.during;
            NotAdopted::BadPlace { during, why }.by(self.manager)
        })
    }

    async fn is_ours(&self, root: &str) -> bool {
        let (ours, there) = tokio::join!(Places::of(self.repository), Places::of(root));
        matches!((ours, there), (Some(ours), Some(there)) if real(&ours.common) == real(&there.common))
    }

    /// Deletes what the plugin made, because of `why`. Whatever was there before stays, and so does what is not
    /// certain.
    pub async fn give_back(&self, managing: &dyn Managing, why: NotMade) -> NotMade {
        let Some(top) = top(self.path).await else {
            return why;
        };
        let top = real(&top);
        let is_old = self.known.iter().any(|known| known.starts_with(&top));
        if top != real(self.path) || is_old || !self.is_ours(&top).await {
            return why;
        }
        let gone = removing::roll_back(Removal {
            repository: self.repository,
            root: &top,
            manager: Some(self.manager),
            managing: Some(managing),
            reason: Reason::Rollback,
            force: true,
            is_untrusted: self.is_untrusted,
        });
        why.after(gone.await)
    }
}

async fn top(folder: &str) -> Option<String> {
    let top = run(folder, &["rev-parse", "--show-toplevel"]).await.ok()?;
    let top = top.text();
    Some(top.trim_end_matches('\n').to_owned())
}

/// The commit of a name.
pub(super) async fn commit_of(folder: &str, name: &str) -> Result<String, Failure> {
    let name = format!("{name}^{{commit}}");
    let found = run(folder, &["rev-parse", "--verify", &name]).await?;
    Ok(found.text().trim().to_owned())
}

/// What became of a worktree that somebody else could make.
pub(super) enum Asked {
    Made {
        root: String,
        manager: ManagerId,
        plan: Box<Plan>,
    },
    /// Nobody wants to, so Git has to do it.
    Declined(Intent),
}

/// Asks the plugins to make a worktree.
pub(super) async fn ask(
    managing: &dyn Managing,
    repository: &str,
    mut request: WorktreeRequest,
    intent: Intent,
) -> Result<Asked, NotMade> {
    let Some(known) = known(repository).await else {
        return Ok(Asked::Declined(intent));
    };
    let intent = prepare(repository, intent).await?;
    let untrusted = match &intent {
        Intent::New { untrusted, .. } | Intent::Known { untrusted, .. } => untrusted.clone(),
        Intent::Offered { offered, .. } => offered.untrusted.clone(),
    };
    let mut head = None;
    match &intent {
        Intent::New {
            base: Some(base), ..
        } => request.kind = request.kind.with_base(base),
        Intent::Offered { offered, .. } => {
            let aside = offered.aside();
            let remote = offered::fetch(repository, offered, &aside).await?;
            head = Some((commit_of(repository, &aside).await?, remote));
        }
        _ => {}
    }
    let wanted = ToMake {
        request,
        is_untrusted: untrusted.is_some(),
        head: head.as_ref().map(|(commit, _)| commit.clone()),
    };
    let made = managing.make(wanted).await.map_err(NotMade::Refused)?;
    let Some((manager, path)) = made else {
        return Ok(Asked::Declined(intent));
    };
    let claim = Claim {
        repository,
        manager: &manager,
        path: &path,
        known: &known,
        during: "create",
        is_untrusted: untrusted.is_some(),
    };
    let checked = async {
        let Found { root, branch } = claim.check(false).await?;
        let branch = branch.unwrap_or_default();
        let plan = match &intent {
            Intent::Offered { offered, .. } => {
                offered_plan(&claim, &root, &branch, offered, head).await?
            }
            Intent::New { base, .. } => Plan::there(branch, base.clone().unwrap_or_default()),
            Intent::Known { .. } => {
                let refs = read_refs(repository).await?;
                let base = base_of_known(repository, &refs, &branch).await;
                Plan::there(branch, base)
            }
        };
        Ok((root, plan))
    };
    match checked.await {
        Ok((root, plan)) => Ok(Asked::Made {
            root,
            plan: Box::new(Plan { untrusted, ..plan }),
            manager,
        }),
        Err(why) => Err(claim.give_back(managing, why).await),
    }
}

async fn offered_plan(
    claim: &Claim<'_>,
    root: &str,
    branch: &str,
    offered: &Offered,
    head: Option<(String, String)>,
) -> Result<Plan, NotMade> {
    let (wanted, remote) = head.unwrap_or_default();
    let found = commit_of(root, "HEAD").await?;
    if found != wanted {
        return Err(NotAdopted::OtherCommit { found, wanted }.by(claim.manager));
    }
    offered::finish_plan(claim.repository, offered, branch, &remote).await
}

/// The branch of a worktree for a plugin to read.
pub(crate) async fn shown_branch(root: &str) -> Option<String> {
    let own = git(root, &["rev-parse", "--absolute-git-dir"]).await?;
    crate::branch(root, &own).await
}

#[cfg(test)]
mod tests {
    use corso_core::git::managers::Target;
    use corso_system::files::TestFolder;

    use super::super::{Again, Others, make_again, noted, undo};
    use super::*;
    use crate::test_helpers::commands;

    /// Does everything as asked with Git, and notes what it was asked to restore and remove.
    #[derive(Default)]
    struct Helpful {
        restored: std::sync::Mutex<Vec<ToRestore>>,
        removed: std::sync::Mutex<Vec<ToRemove>>,
    }

    impl Managing for Helpful {
        fn makes(&self) -> bool {
            true
        }

        fn restores(&self, _: &ManagerId) -> bool {
            true
        }

        fn make(
            &self,
            wanted: ToMake,
        ) -> BoxFuture<'_, Result<Option<(ManagerId, String)>, String>> {
            Box::pin(async move {
                let ToMake { request, .. } = wanted;
                let place = format!("{}-{}", request.repo_root, request.slug);
                let add = format!("worktree add -q -b {} {place}", request.branch);
                commands(&request.repo_root, &[&add]).await;
                Ok(ManagerId::new("helpful").map(|id| (id, place)))
            })
        }

        fn restore<'a>(
            &'a self,
            _: &'a ManagerId,
            gone: ToRestore,
        ) -> BoxFuture<'a, Result<Option<String>, String>> {
            Box::pin(async move {
                let Target::FromBase { branch, base_ref } = &gone.target else {
                    return Ok(None);
                };
                let place = gone.path.clone();
                let add = format!("worktree add -q -b {branch} {place} {base_ref}");
                commands(&gone.repo_root, &[&add]).await;
                self.restored.lock().unwrap().push(gone);
                Ok(Some(place))
            })
        }

        fn remove<'a>(
            &'a self,
            _: &'a ManagerId,
            leaving: ToRemove,
        ) -> BoxFuture<'a, Result<bool, String>> {
            Box::pin(async move {
                let remove = format!("worktree remove --force {}", leaving.path);
                commands(&leaving.repo_root, &[&remove]).await;
                self.removed.lock().unwrap().push(leaving);
                Ok(true)
            })
        }
    }

    #[tokio::test]
    async fn a_worktree_of_which_nobody_knows_the_branch_comes_back_with_a_new_one() {
        let folder = TestFolder::new();
        let base = folder.0.canonicalize().unwrap();
        let repository = base.join("repo").to_str().unwrap().to_owned();
        std::fs::create_dir(&repository).unwrap();
        let start = ["init -q -b main", "commit -q --allow-empty -m one"];
        commands(&repository, &start).await;

        let (all, helpful) = (base.join("worktrees"), Helpful::default());
        let others = Others {
            changing: None,
            managing: Some(&helpful),
        };
        let wanted = corso_core::git::Wanted::New {
            name: None,
            base: None,
        };
        let made = super::super::make(&repository, Some("one"), wanted, &all, others);
        let made = made.await.unwrap();
        assert_eq!(made.root, format!("{repository}-one"));
        let manager = made.manager.clone().unwrap();
        undo(&made, Some(&helpful)).await.unwrap();
        assert!(!Path::new(&made.root).exists());
        let removed = helpful.removed.lock().unwrap().pop().unwrap();
        assert_eq!((removed.reason, removed.force), (Reason::Rollback, true));
        assert_eq!(removed.branch.as_deref(), Some("one"));

        let gone = Again {
            repository: &repository,
            root: Some(&made.root),
            cwd: &made.root,
            tip: None,
            base: Some("main"),
            untrusted: None,
            is_untrusted: true,
            manager: Some(&manager),
        };
        let restored = make_again(gone, &all, Some(&helpful)).await.unwrap();
        assert_eq!(restored, Some(manager.clone()));
        let asked = helpful.restored.lock().unwrap().pop().unwrap();
        assert!(asked.is_untrusted);
        assert_eq!(asked.base_ref.as_deref(), Some("refs/heads/main"));
        let noted = noted(&made.root).unwrap().unwrap();
        assert_eq!(noted.note.manager(), Some(&manager));
        let branch = shown_branch(&made.root).await.unwrap();
        assert!(branch.starts_with("restored/"), "{branch}");
    }
}
