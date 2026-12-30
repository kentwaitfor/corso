//! Makes a worktree again that was deleted when its workspace was archived.

use std::path::{Path, PathBuf};

use corso_core::git::managers::{Reason, Target, ToRestore};
use corso_core::git::{ManagerId, Note, Refs, free_name};

use serde_json::Value;

use super::super::command::{Call, Failure, run};
use super::super::notes::UnreadNote;
use super::super::worktrees::real;
use super::super::{read_refs, removing};
use super::managing::{self, Claim, Found, Managing, NotAdopted, commit_of};
use super::removing::Removal;
use super::{
    NotMade, check, copy_settings, current, first_folder, folder_of, get, refresh, start,
    write_note,
};

/// What a worktree had checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tip {
    Branch(String),
    Commit(String),
}

/// A worktree that is gone, as it was saved.
#[derive(Debug, Clone, Copy)]
pub struct Again<'a> {
    /// The first folder of its repository.
    pub repository: &'a str,
    /// Older versions did not save this.
    pub root: Option<&'a str>,
    /// The folder in it that somebody worked in.
    pub cwd: &'a str,
    pub tip: Option<&'a Tip>,
    pub base: Option<&'a str>,
    /// Where its files came from, if the user does not trust them.
    pub untrusted: Option<&'a Value>,
    /// Nothing of the worktree's own may run.
    pub is_untrusted: bool,
    /// The plugin that made it.
    pub manager: Option<&'a ManagerId>,
}

struct Plan {
    args: Vec<String>,
    branch: Option<String>,
    base: String,
    known: Option<String>,
}

/// Makes the worktree at the same place. `all` has the worktrees that Paseo made. Undoes it if the folder that
/// somebody worked in is not there. Returns the plugin that did it.
pub async fn make_again(
    gone: Again<'_>,
    all: &Path,
    managing: Option<&dyn Managing>,
) -> Result<Option<ManagerId>, NotMade> {
    let repository = gone.repository;
    let managed = match (managing, gone.manager, gone.root) {
        (Some(managing), Some(manager), Some(root)) if managing.restores(manager) => {
            by_manager(&gone, managing, manager, root).await?
        }
        _ => None,
    };
    let manager = managed.is_some().then_some(gone.manager).flatten();
    let (root, made) = match (managed, gone.root) {
        (Some(made), Some(root)) => (root.to_owned(), made),
        _ => by_git(&gone, all).await?,
    };
    let below = Path::new(gone.cwd).strip_prefix(&root);
    let cwd = below.map(|below| Path::new(&made).join(below));
    let error = match cwd {
        Err(_) => NotMade::Outside(gone.cwd.to_owned()),
        Ok(cwd) if !cwd.is_dir() => NotMade::FolderGone(text(&cwd)),
        Ok(cwd) if real(gone.cwd) != real(&text(&cwd)) => NotMade::Elsewhere {
            wanted: gone.cwd.to_owned(),
            got: text(&cwd),
        },
        Ok(_) => return Ok(manager.cloned()),
    };
    let removal = Removal {
        repository,
        root: &made,
        manager,
        managing,
        reason: Reason::Rollback,
        force: true,
        is_untrusted: gone.is_untrusted,
    };
    Err(error.after(removing::roll_back(removal).await))
}

/// Lets Git make it. Returns where it was asked to, and the real path of that.
async fn by_git(gone: &Again<'_>, all: &Path) -> Result<(String, String), NotMade> {
    let repository = gone.repository;
    let plan = plan(gone).await?;
    let note = Note::again(plan.branch.as_deref(), &plan.base, plan.known.as_deref());
    let note = distrusted(note, gone)?;
    prune(repository).await;
    if let Plan {
        branch: Some(branch),
        ..
    } = &plan
        && is_used(repository, branch).await?
    {
        return Err(NotMade::InUse(branch.clone()));
    }
    let root = root(gone, all).await?;
    if let Some(above) = root.parent() {
        tokio::fs::create_dir_all(above).await?;
    }
    let root = root.to_string_lossy().into_owned();
    let args: Vec<&str> = plan.args.iter().map(String::as_str).collect();
    let add = Call::new(repository, &["worktree", "add", &root]).and(&args);
    add.changes().run().await?;
    let made = real(&root);
    write_note(&made, &note).await?;
    copy_settings(repository, &made).await?;
    Ok((root, made))
}

/// Git still has the folder in its list if somebody else deleted it.
async fn prune(repository: &str) {
    let prune = Call::new(repository, &["worktree", "prune"]).changes();
    let _ = prune.run().await;
}

fn distrusted(note: Note, gone: &Again<'_>) -> Result<Note, NotMade> {
    let Some(source) = gone.untrusted else {
        return Ok(note);
    };
    let marked = note.from_untrusted(source).map_err(UnreadNote::from);
    Ok(marked.map_err(Failure::from)?)
}

/// Lets the plugin that made the worktree do it again. `None` if it does not want to.
async fn by_manager(
    gone: &Again<'_>,
    managing: &dyn Managing,
    manager: &ManagerId,
    root: &str,
) -> Result<Option<String>, NotMade> {
    let repository = gone.repository;
    let refs = read_refs(repository).await?;
    let (target, base) = match gone.tip {
        Some(Tip::Branch(branch)) => {
            let base = match gone.base {
                Some(base) if !base.starts_with("refs/") => {
                    let known = start(repository, &refs, base).await;
                    Some(known.unwrap_or_else(|_| base.to_owned()))
                }
                base => base.map(str::to_owned),
            };
            let branch = branch.clone();
            (Target::Branch { branch }, base)
        }
        Some(Tip::Commit(commit)) => {
            let commit = commit.clone();
            (Target::Commit { commit }, Some(base(gone, &refs).await?))
        }
        None => {
            let base_ref = base(gone, &refs).await?;
            let branch = new_name();
            let base = Some(base_ref.clone());
            (Target::FromBase { branch, base_ref }, base)
        }
    };
    prune(repository).await;
    let Some(known) = managing::known(repository).await else {
        return Ok(None);
    };
    if let (Target::Commit { .. } | Target::FromBase { .. }, Some(base)) = (&target, &base) {
        refresh(repository, &refs, base).await;
    }
    let wanted = ToRestore {
        repo_root: repository.to_owned(),
        path: root.to_owned(),
        target: target.clone(),
        base_ref: base.clone(),
        is_untrusted: gone.is_untrusted,
    };
    let path = managing.restore(manager, wanted).await;
    let Some(path) = path.map_err(NotMade::Refused)? else {
        return Ok(None);
    };
    let claim = Claim {
        repository,
        manager,
        path: &path,
        known: &known,
        during: "restore",
        is_untrusted: gone.is_untrusted,
    };
    let adopted = async {
        let found = claim.place()?;
        if real(&found) != real(root) {
            let wanted = root.to_owned();
            return Err(NotAdopted::Elsewhere { found, wanted }.by(manager));
        }
        let made = claim.check(matches!(target, Target::Commit { .. })).await?;
        check_target(repository, manager, &made, &target).await?;
        let refs = read_refs(repository).await?;
        let known = match &base {
            Some(base) => start(repository, &refs, base).await.ok(),
            None => None,
        };
        let branch = match &target {
            Target::Branch { branch } => Some(&**branch),
            _ => None,
        };
        let base = base.as_deref().or(branch).unwrap_or_default();
        let note = Note::again(branch, base, known.as_deref()).managed_by(Some(manager.clone()));
        write_note(&made.root, &distrusted(note, gone)?).await?;
        copy_settings(repository, &made.root).await?;
        Ok(made.root)
    };
    match adopted.await {
        Ok(root) => Ok(Some(root)),
        Err(why) => Err(claim.give_back(managing, why).await),
    }
}

/// The plugin must have checked out what was asked for.
async fn check_target(
    repository: &str,
    manager: &ManagerId,
    made: &Found,
    target: &Target,
) -> Result<(), NotMade> {
    if let Target::Branch { branch } | Target::FromBase { branch, .. } = target
        && made.branch.as_ref() != Some(branch)
    {
        let found = made.branch.as_deref().unwrap_or("detached HEAD").to_owned();
        let wanted = branch.clone();
        return Err(NotAdopted::OtherBranch { found, wanted }.by(manager));
    }
    let (what, name) = match target {
        Target::Branch { .. } => return Ok(()),
        Target::Commit { commit } => ("detached commit", commit),
        Target::FromBase { base_ref, .. } => ("base commit", base_ref),
    };
    let wanted = commit_of(repository, name).await?;
    let is_other = commit_of(&made.root, "HEAD").await? != wanted;
    if is_other || (matches!(target, Target::Commit { .. }) && made.branch.is_some()) {
        return Err(NotAdopted::NotRestored { what, wanted }.by(manager));
    }
    Ok(())
}

/// For a worktree of which nobody knows what it had checked out.
fn new_name() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("restored/{}", &id[..8])
}

fn text(path: &Path) -> String {
    path.to_string_lossy()
        .trim_end_matches(std::path::MAIN_SEPARATOR)
        .to_owned()
}

/// Where the worktree was.
async fn root(gone: &Again<'_>, all: &Path) -> Result<PathBuf, NotMade> {
    if let Some(root) = gone.root {
        return Ok(root.into());
    }
    let mut below = Path::new(gone.cwd).strip_prefix(all).into_iter().flatten();
    if let (Some(repository), Some(name)) = (below.next(), below.next()) {
        return Ok(all.join(repository).join(name));
    }
    // Paseo would make it below its own folder, and then find that this is another place.
    let folder = folder_of(&first_folder(gone.repository).await, all);
    let name = Path::new(gone.cwd).file_name().unwrap_or_default();
    Err(NotMade::Elsewhere {
        wanted: gone.cwd.to_owned(),
        got: text(&folder.join(name)),
    })
}

async fn is_used(repository: &str, branch: &str) -> Result<bool, NotMade> {
    let list = ["worktree", "list", "--porcelain", "-z"];
    let list = run(repository, &list).await?.text();
    let line = format!("branch refs/heads/{branch}");
    Ok(list.split('\0').any(|one| one == line))
}

async fn plan(gone: &Again<'_>) -> Result<Plan, NotMade> {
    let repository = gone.repository;
    let refs = read_refs(repository).await?;
    match gone.tip {
        Some(Tip::Branch(branch)) => {
            let known = match gone.base {
                Some(base) => start(repository, &refs, base).await.ok(),
                None => None,
            };
            check(repository, branch).await?;
            if !refs.has_local(branch) {
                get(repository, &refs, branch).await?;
            }
            Ok(Plan {
                args: vec![branch.clone()],
                branch: Some(branch.clone()),
                base: known
                    .clone()
                    .or(gone.base.map(str::to_owned))
                    .unwrap_or_else(|| branch.clone()),
                known,
            })
        }
        Some(Tip::Commit(commit)) => {
            let base = base(gone, &refs).await?;
            refresh(repository, &refs, &base).await;
            Ok(Plan {
                args: ["--detach", commit].map(str::to_owned).into(),
                branch: None,
                known: Some(base.clone()),
                base,
            })
        }
        None => {
            let base = base(gone, &refs).await?;
            refresh(repository, &refs, &base).await;
            let branch = free_name(&new_name(), &refs.locals());
            Ok(Plan {
                args: ["-b", &branch, "--no-track", &base]
                    .map(str::to_owned)
                    .into(),
                branch: Some(branch),
                known: Some(base.clone()),
                base,
            })
        }
    }
}

/// The base that was saved, or the main branch if that is gone.
async fn base(gone: &Again<'_>, refs: &Refs) -> Result<String, NotMade> {
    if let Some(base) = gone.base
        && let Ok(found) = start(gone.repository, refs, base).await
    {
        return Ok(found);
    }
    let current = current(gone.repository).await;
    let main = refs.base(current.as_deref());
    main.map(|main| main.reference).ok_or(NotMade::NoBaseLeft)
}
