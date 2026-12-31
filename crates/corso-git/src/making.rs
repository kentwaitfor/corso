//! Worktrees that Paseo makes for workspaces, and how it knows them again.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use corso_core::git::managers::Reason;
use corso_core::git::provenance::{BadSource, branch_key, remote_key, untrusted};
use corso_core::git::{
    BadName, BadStart, Config, ManagerId, NOTE, NewName, Note, Offered, Refs, Source, Start,
    Wanted, folder_name, free_name,
};
use corso_system::files;
use sha2::{Digest, Sha256};

use super::branches::{NotDone, check_name};
use super::command::{Call, Failure, run};
use super::notes::{change as change_note, kept_base, noted};
use super::removing::{self, NotRemoved, Removal};
use super::worktrees::{Place, is_below, is_placed, real, worktrees};
use super::{Places, git, read_refs};

mod again;
mod changing;
mod destination;
mod includes;
mod managing;
mod offered;

pub use again::{Again, Tip, make_again};
pub use changing::{Changing, Fresh, Moment};
pub use destination::destination;
use managing::Asked;
pub(crate) use managing::shown_branch;
pub use managing::{Managing, NotAdopted};
pub use offered::remotes;

/// The newest commits of a base are nice to have, and nobody should wait long for them.
const SHORT_LIMIT: Duration = Duration::from_secs(15);
/// The settings of a project, which are often not in the repository.
const SETTINGS_FILE: &str = "paseo.json";

/// Why there is no new worktree. The texts are Paseo's, because clients show them.
#[derive(Debug, thiserror::Error)]
pub enum NotMade {
    #[error("Create worktree requires a git repository")]
    NoRepository,
    #[error("Invalid worktree name: {0}")]
    BadName(#[from] BadName),
    #[error("action \"checkout\" requires refName or checkoutSource")]
    NoTarget,
    #[error("Unable to resolve repository default branch")]
    NoBase,
    #[error(transparent)]
    BadStart(#[from] BadStart),
    #[error("Invalid branch name: Git rejected ref name '{0}'")]
    BadBranch(String),
    #[error("Unknown branch: {0}")]
    UnknownBranch(String),
    #[error("Branch already checked out: {0}")]
    InUse(String),
    #[error(
        "The saved base is unavailable and the repository has no default branch to unarchive from."
    )]
    NoBaseLeft,
    #[error("Recreated worktree diverged from {wanted}: {got}")]
    Elsewhere { wanted: String, got: String },
    #[error("Selected project directory is missing from the recreated worktree: {0}")]
    FolderGone(String),
    #[error("Workspace cwd is outside its source worktree: {0}")]
    Outside(String),
    #[error("Selected project directory is missing from the worktree: {0}")]
    FolderMissing(String),
    #[error("Unable to fetch change request refs into {to}: {tried}{said}")]
    NotFetched {
        to: String,
        tried: String,
        said: String,
    },
    #[error("Checkout from change request is not supported for {0} yet")]
    UnknownHost(String),
    #[error("Checkout source is for {asked}, but this workspace resolved to {found}")]
    OtherHost { asked: String, found: &'static str },
    /// The code host did not say what is in the pull request. This is why.
    #[error("{0}")]
    Host(String),
    #[error(transparent)]
    BadSource(#[from] BadSource),
    /// A plugin of Paseo does this.
    #[error("Plugin worktree-include worktree.create.after failed: {0}")]
    NotIncluded(Box<includes::NotIncluded>),
    /// Somebody else does not want it.
    #[error("{0}")]
    Refused(String),
    #[error("Plugin {0} {1}")]
    NotAdopted(ManagerId, Box<NotAdopted>),
    #[error("Cannot change base: missing worktree metadata")]
    NoNote,
    #[error(transparent)]
    Git(#[from] Failure),
    #[error(transparent)]
    System(#[from] io::Error),
}

impl NotMade {
    /// The same after what was made is gone again, or is not.
    fn after(self, undone: Result<(), NotRemoved>) -> Self {
        match undone {
            Ok(()) => self,
            Err(also) => io::Error::other(format!("{self}; rollback also failed: {also}")).into(),
        }
    }

    /// What clients tell the reasons apart by.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoTarget => "missing_checkout_target",
            Self::UnknownBranch(_) => "unknown_branch",
            _ => "unknown",
        }
    }
}

/// A new worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    /// The folder of the repository that it belongs to.
    pub repository: String,
    pub root: String,
    /// The folder in it that stands for the one that was asked about.
    pub cwd: String,
    pub branch: String,
    /// The full name of what the branch is compared with. For a pull request, it can be only the name of a branch.
    pub base: String,
    /// Whose code is in it, if the user does not trust it.
    pub untrusted: Option<Source>,
    /// The plugin that made it.
    pub manager: Option<ManagerId>,
}

/// Others who have a part in new worktrees.
#[derive(Clone, Copy, Default)]
pub struct Others<'a> {
    /// Is asked before and after.
    pub changing: Option<&'a dyn Changing>,
    pub managing: Option<&'a dyn Managing>,
}

/// A branch for a new worktree, and what Git needs to hear for it.
struct Plan {
    branch: String,
    base: String,
    args: Vec<String>,
    /// The branch was not here before, and pointed to this commit when it came.
    fetched: Option<String>,
    /// The pull request that the branch is from, the full name of its base if that is here, and its remotes.
    offer: Option<(Offered, Option<String>, offered::Links)>,
    untrusted: Option<Source>,
}

impl Plan {
    /// For a worktree that somebody else made.
    fn there(branch: String, base: String) -> Self {
        Self {
            branch,
            base,
            args: vec![],
            fetched: None,
            offer: None,
            untrusted: None,
        }
    }
}

/// What is to be made of the branches and names that somebody asked for.
enum Intent {
    New {
        branch: String,
        /// Without one, the main branch of the repository.
        base: Option<String>,
        /// Where it starts if that is not its base.
        start: Option<String>,
        /// The newest commits of the base are here.
        is_fresh: bool,
        /// What the code host says. Without it, the settings of the repository count.
        untrusted: Option<Source>,
    },
    Known {
        branch: String,
        untrusted: Option<Source>,
    },
    Offered {
        /// The name for the local branch.
        branch: String,
        offered: Box<Offered>,
    },
}

/// Makes a worktree in a folder below `all`. `source` is a folder in the repository, and `name` is for the new
/// folder. Undoes everything if something goes wrong.
pub async fn make(
    source: &str,
    name: Option<&str>,
    wanted: Wanted,
    all: &Path,
    others: Others<'_>,
) -> Result<Made, NotMade> {
    let repository = repository(source, all).await.ok_or(NotMade::NoRepository)?;
    kept_base(source, all).map_err(Failure::from)?;
    let below = below_root(source).await?;
    let name = name.filter(|name| !name.is_empty());
    let name = name.map(NewName::simplified).transpose()?;
    let is_unnamed = !matches!(
        wanted,
        Wanted::New { name: Some(_), .. } | Wanted::After { name: Some(_), .. }
    );
    let (mut name, mut intent) = intent(&repository, name, wanted).await?;
    let changing = others.changing.filter(|changing| changing.is_wanted());
    let managing = others.managing.filter(|managing| managing.makes());
    let mut request = None;
    if changing.is_some() || managing.is_some() {
        let changed;
        (name, intent, changed) =
            changing::change(changing, &repository, source, all, &name, intent).await?;
        request = Some(changed);
    }
    let can_be_named = is_unnamed && matches!(intent, Intent::New { .. });
    // Without a change, Git's way finds its folder itself.
    let changed = request.as_ref().filter(|_| changing.is_some());
    let path = changed.map(|request| PathBuf::from(&request.path));
    let asked = match (managing, request) {
        (Some(managing), Some(request)) => {
            managing::ask(managing, &repository, request, intent).await?
        }
        _ => Asked::Declined(intent),
    };
    let (root, plan, manager) = match asked {
        Asked::Made {
            root,
            manager,
            plan,
        } => (root, *plan, Some(manager)),
        Asked::Declined(intent) => {
            let plan = plan(&repository, &name, intent).await?;
            let root = add_or_forget(&repository, &name, &plan, all, path).await?;
            (root, plan, None)
        }
    };
    // Whoever makes the worktree names it too.
    let can_be_named = can_be_named && manager.is_none();
    let cwd = Path::new(&root).join(&below).to_string_lossy().into_owned();
    let made = Made {
        cwd: cwd.trim_end_matches('/').to_owned(),
        repository,
        root,
        branch: plan.branch,
        base: plan.base,
        untrusted: plan.untrusted,
        manager,
    };
    let offer = plan.offer.as_ref();
    match finish(&made, source, can_be_named, offer, others.changing).await {
        Ok(()) => Ok(made),
        Err(error) => Err(error.after(undo(&made, others.managing).await)),
    }
}

async fn intent(
    repository: &str,
    name: Option<NewName>,
    wanted: Wanted,
) -> Result<(NewName, Intent), NotMade> {
    // A folder without a name of its own gets that of its branch.
    let named = |name: Option<NewName>, branch: &Option<String>| match (name, branch) {
        (Some(name), _) => Ok(name),
        (None, Some(branch)) => NewName::simplified(branch),
        (None, None) => Ok(NewName::random(|count| rand::random_range(..count))),
    };
    Ok(match wanted {
        Wanted::New { name: branch, base } => {
            let name = named(name, &branch)?;
            let intent = Intent::New {
                branch: branch.unwrap_or_else(|| name.as_str().to_owned()),
                base,
                start: None,
                is_fresh: false,
                untrusted: None,
            };
            (name, intent)
        }
        Wanted::After {
            name: branch,
            offered,
        } => {
            let name = named(name, &branch)?;
            let (start, base) = offered::aside(repository, &offered).await?;
            let intent = Intent::New {
                branch: branch.unwrap_or_else(|| name.as_str().to_owned()),
                base: Some(base),
                start: Some(start),
                is_fresh: false,
                untrusted: offered.untrusted,
            };
            (name, intent)
        }
        Wanted::Known(branch) if branch.is_empty() => return Err(NotMade::NoTarget),
        Wanted::Known(branch) => {
            let name = name.map_or_else(|| NewName::simplified(&branch), Ok)?;
            let untrusted = None;
            (name, Intent::Known { branch, untrusted })
        }
        Wanted::Offered(offered) => {
            let branch = offered.local_name();
            let name = name.map_or_else(|| NewName::simplified(&branch), Ok)?;
            let offered = Box::new(offered);
            (name, Intent::Offered { branch, offered })
        }
    })
}

async fn plan(repository: &str, name: &NewName, intent: Intent) -> Result<Plan, NotMade> {
    let (plan, untrusted) = match intent {
        Intent::New {
            branch,
            base,
            start,
            is_fresh,
            untrusted,
        } => {
            let (base, start) = (base.as_deref(), start.as_deref());
            let plan = new_branch(repository, &branch, base, start, is_fresh, name).await?;
            (plan, untrusted)
        }
        Intent::Known { branch, untrusted } => {
            (known_branch(repository, &branch).await?, untrusted)
        }
        Intent::Offered { branch, offered } => {
            (offered::plan(repository, &offered, &branch).await?, None)
        }
    };
    let untrusted = untrusted.or(plan.untrusted);
    Ok(Plan { untrusted, ..plan })
}

/// Deletes a worktree that was just made, because nobody will know of it. Its branch stays.
pub async fn undo(made: &Made, managing: Option<&dyn Managing>) -> Result<(), NotRemoved> {
    let removal = Removal {
        repository: &made.repository,
        root: &made.root,
        manager: made.manager.as_ref(),
        managing,
        reason: Reason::Rollback,
        force: true,
        is_untrusted: made.untrusted.is_some(),
    };
    removing::roll_back(removal).await
}

/// The worktrees of a repository that Paseo made.
pub async fn made_worktrees(folder: &str, all: &Path) -> Result<Vec<Place>, NotMade> {
    let repository = repository(folder, all).await.ok_or(NotMade::NoRepository)?;
    let first = first_folder(&repository).await;
    let own = real(&folder_of(&first, all).to_string_lossy());
    let mut found = Vec::new();
    for place in worktrees(&repository).await? {
        let path = &place.worktree.path;
        let is_here = Path::new(path).starts_with(&own);
        if is_here || (*path != first && noted(path).is_ok_and(|noted| noted.is_some())) {
            found.push(place);
        }
    }
    Ok(found)
}

/// Whether Paseo treats the worktree around a folder as its own. `all` has its worktrees. As in Paseo, that says
/// nothing about who made it: the place alone is enough, and so is a note.
pub fn is_made(folder: &str, all: &Path) -> bool {
    let is_noted = || match noted(folder) {
        // The folder of all worktrees can be in a worktree itself, which has nothing to do with those.
        Ok(Some(noted)) => !(is_below(folder, all) && noted.is_around(all)),
        _ => false,
    };
    is_placed(folder, all) || is_noted()
}

/// The checkout from which Git can delete the worktree at `root`. `None` if Git cannot read that folder.
pub async fn main_checkout(root: &str) -> Option<String> {
    let places = Places::of(root).await?;
    if real(&places.root) != real(root) {
        return None;
    }
    let main = places.main_root(root).await;
    Some(main.unwrap_or(places.root))
}

/// Where new worktrees come from: this checkout, or the first one if Paseo made this.
async fn repository(folder: &str, all: &Path) -> Option<String> {
    let places = Places::of(folder).await?;
    if is_made(folder, all)
        && let Some(first) = places.main_root(folder).await
    {
        return Some(first);
    }
    Some(places.root)
}

/// How to get from the top of a checkout to a folder in it.
async fn below_root(folder: &str) -> Result<PathBuf, NotMade> {
    let outside = || NotMade::Outside(folder.to_owned());
    let places = Places::of(folder).await.ok_or(NotMade::NoRepository)?;
    let (root, folder) = (real(&places.root), real(folder));
    let below = Path::new(&folder).strip_prefix(root);
    below.map(Path::to_owned).map_err(|_| outside())
}

/// The folder that stands for a repository with all its worktrees.
async fn first_folder(repository: &str) -> String {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = git(repository, &args).await;
    let common = real(common.as_deref().unwrap_or(repository));
    let above = common.strip_suffix("/.git").map(str::to_owned);
    above.unwrap_or(common)
}

/// The folder for all worktrees of a repository.
fn folder_of(first: &str, all: &Path) -> PathBuf {
    all.join(folder_name(&Sha256::digest(first).into()))
}

/// Plans a branch that starts at `from`, or else at its base.
async fn new_branch(
    repository: &str,
    branch: &str,
    base: Option<&str>,
    from: Option<&str>,
    is_fresh: bool,
    name: &NewName,
) -> Result<Plan, NotMade> {
    let refs = read_refs(repository).await?;
    let base = base_of_new(repository, &refs, base).await?;
    let untrusted = source_of_new(repository, &refs, branch, &base).await?;
    check(repository, branch).await?;
    if !is_fresh {
        refresh(repository, &refs, &base).await;
    }
    // A branch that is there already stays as it is, and the new one starts from it.
    let (wanted, from) = match refs.has_local(branch) {
        true => (name.as_str(), branch),
        false => (branch, from.unwrap_or(&base)),
    };
    let new = free_name(wanted, &refs.locals());
    Ok(Plan {
        args: ["-b", &new, "--no-track", from].map(str::to_owned).into(),
        branch: new,
        base,
        fetched: None,
        offer: None,
        untrusted,
    })
}

async fn base_of_new(
    repository: &str,
    refs: &Refs,
    asked: Option<&str>,
) -> Result<String, NotMade> {
    if let Some(asked) = asked {
        return start(repository, refs, asked).await;
    }
    let current = current(repository).await;
    let base = refs.base(current.as_deref()).ok_or(NotMade::NoBase)?;
    Ok(base.reference)
}

/// Whose code a new branch has, if the user does not trust it.
async fn source_of_new(
    repository: &str,
    refs: &Refs,
    branch: &str,
    base: &str,
) -> Result<Option<Source>, NotMade> {
    let config = config(repository).await;
    Ok(
        match untrusted(&config, refs, &format!("refs/heads/{branch}"))? {
            Some(source) => Some(source),
            None => untrusted(&config, refs, base)?,
        },
    )
}

/// Finds out what somebody else needs to know to make this.
async fn prepare(repository: &str, intent: Intent) -> Result<Intent, NotMade> {
    Ok(match intent {
        Intent::New {
            branch,
            base,
            start,
            is_fresh: _,
            untrusted,
        } => {
            let refs = read_refs(repository).await?;
            let base = base_of_new(repository, &refs, base.as_deref()).await?;
            let untrusted = match untrusted {
                Some(source) => Some(source),
                None => source_of_new(repository, &refs, &branch, &base).await?,
            };
            refresh(repository, &refs, &base).await;
            Intent::New {
                branch,
                base: Some(base),
                start,
                is_fresh: true,
                untrusted,
            }
        }
        Intent::Known {
            branch,
            untrusted: None,
        } => {
            let refs = read_refs(repository).await?;
            let untrusted = untrusted(&config(repository).await, &refs, &branch)?;
            Intent::Known { branch, untrusted }
        }
        other => other,
    })
}

async fn config(repository: &str) -> Config {
    let printed = git(repository, &["config", "--list", "-z"]).await;
    Config::read(&printed.unwrap_or_default())
}

/// Gets the newest commits of a base. Without a connection, those that are here have to do.
async fn refresh(repository: &str, refs: &Refs, base: &str) {
    if let Some((remote, there)) = refs.on_remote(base) {
        let what = format!("+refs/heads/{there}:{base}");
        let fetch = Call::new(repository, &["fetch", remote, &what]);
        let _ = fetch.alone(SHORT_LIMIT).run().await;
    }
}

async fn known_branch(repository: &str, branch: &str) -> Result<Plan, NotMade> {
    let mut refs = read_refs(repository).await?;
    let untrusted = untrusted(&config(repository).await, &refs, branch)?;
    check(repository, branch).await?;
    let is_new = !refs.has_local(branch);
    if is_new {
        get(repository, &refs, branch).await?;
        refs = read_refs(repository).await?;
    }
    let base = base_of_known(repository, &refs, branch).await;
    let list = ["worktree", "list", "--porcelain", "-z"];
    let list = run(repository, &list).await?.text();
    let line = format!("branch refs/heads/{branch}");
    let fetched = match is_new {
        true => tip(repository, branch).await,
        false => None,
    };
    // Git has a branch in one worktree only.
    let is_used = list.split('\0').any(|one| one == line);
    let (branch, args) = match is_used {
        true => {
            let new = free_name(branch, &refs.locals());
            let args = ["-b", &new, "--no-track", branch].map(str::to_owned);
            (new, args.into())
        }
        false => (branch.to_owned(), vec![branch.to_owned()]),
    };
    Ok(Plan {
        branch,
        base,
        args,
        fetched,
        offer: None,
        untrusted,
    })
}

/// What a branch that is there already is compared with.
async fn base_of_known(repository: &str, refs: &Refs, branch: &str) -> String {
    let current = current(repository).await;
    match refs.base(current.as_deref()) {
        Some(base) => base.reference,
        None => format!("refs/heads/{}", current.as_deref().unwrap_or(branch)),
    }
}

/// Gets a branch that is only on a remote.
async fn get(repository: &str, refs: &Refs, branch: &str) -> Result<(), NotMade> {
    let what = format!("{branch}:{branch}");
    let fetch = Call::new(repository, &["fetch", "origin", &what]).changes();
    if fetch.run().await.is_ok() {
        return Ok(());
    }
    let unknown = || NotMade::UnknownBranch(branch.to_owned());
    let there = refs.on_only_remote(branch).ok_or_else(unknown)?;
    let track = ["branch", "--track", branch, &there];
    Call::new(repository, &track).changes().run().await?;
    Ok(())
}

/// Compares the worktree around `folder` with `asked` from now on. Returns the full names of the base from before and of
/// the new one.
pub async fn set_base(folder: &str, asked: &str) -> Result<(String, String), NotMade> {
    let base = start(folder, &read_refs(folder).await?, asked).await?;
    let mut before = None;
    change_note(folder, |note| {
        before = Some(note.base().to_owned());
        Some(note.with_base(&base))
    })
    .map_err(Failure::from)?;
    Ok((before.ok_or(NotMade::NoNote)?, base))
}

/// The full name of a branch or a tag, or a commit.
async fn start(repository: &str, refs: &Refs, asked: &str) -> Result<String, NotMade> {
    let asked = match refs.start(asked)? {
        Start::Branch(name) => return Ok(name),
        Start::Tag(tag) => {
            let there = commit(repository, &tag).await;
            return there
                .map(|_| tag.clone())
                .ok_or(BadStart::Unknown(tag).into());
        }
        Start::Other(asked) => asked,
    };
    let tag = format!("refs/tags/{asked}");
    if commit(repository, &tag).await.is_some() {
        return Ok(tag);
    }
    let is_hex = asked.bytes().all(|byte| byte.is_ascii_hexdigit());
    let found = match is_hex && (4..=64).contains(&asked.len()) {
        true => commit(repository, &asked).await,
        false => None,
    };
    found.ok_or(BadStart::Unknown(asked).into())
}

async fn commit(repository: &str, name: &str) -> Option<String> {
    let name = format!("{name}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", "--end-of-options"];
    let args = [&args[..], &[&name]].concat();
    git(repository, &args).await
}

async fn tip(repository: &str, branch: &str) -> Option<String> {
    commit(repository, &format!("refs/heads/{branch}")).await
}

async fn current(repository: &str) -> Option<String> {
    git(repository, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await
}

async fn check(repository: &str, branch: &str) -> Result<(), NotMade> {
    let checked = check_name(repository, branch).await;
    checked.map_err(|error| match error {
        NotDone::Git(failure) => failure.into(),
        _ => NotMade::BadBranch(branch.to_owned()),
    })
}

/// Deletes a branch that came from a remote for nothing, unless somebody used it meanwhile.
async fn forget(repository: &str, branch: &str, commit: &str) {
    if tip(repository, branch).await.as_deref() == Some(commit) {
        let delete = Call::new(repository, &["branch", "-D", branch]).changes();
        let _ = delete.run().await;
    }
}

/// Where a new worktree goes. Nothing is there yet.
fn folder_for(first: &str, name: &NewName, all: &Path) -> PathBuf {
    let folder = folder_of(first, all);
    let mut root = folder.join(name.as_str());
    for number in 1.. {
        if !root.exists() {
            break;
        }
        root = folder.join(format!("{}-{number}", name.as_str()));
    }
    root
}

/// Makes the worktree itself. If that fails, a branch that came for it goes again.
async fn add_or_forget(
    repository: &str,
    name: &NewName,
    plan: &Plan,
    all: &Path,
    path: Option<PathBuf>,
) -> Result<String, NotMade> {
    let added = add(repository, name, plan, all, path).await;
    if let (Err(_), Some(commit)) = (&added, &plan.fetched) {
        forget(repository, &plan.branch, commit).await;
    }
    added
}

/// Makes the worktree itself, at the usual place if there is no `path`. Returns where it is.
async fn add(
    repository: &str,
    name: &NewName,
    plan: &Plan,
    all: &Path,
    path: Option<PathBuf>,
) -> Result<String, NotMade> {
    let root = match path {
        Some(path) => path,
        None => folder_for(&first_folder(repository).await, name, all),
    };
    if let Some(folder) = root.parent() {
        tokio::fs::create_dir_all(folder).await?;
    }
    let root = root.to_string_lossy();
    let args: Vec<&str> = plan.args.iter().map(String::as_str).collect();
    let add = Call::new(repository, &["worktree", "add", &root]).and(&args);
    add.changes().run().await?;
    Ok(real(&root))
}

/// Writes down what Paseo knows about a new worktree, and brings the settings of the project along.
async fn finish(
    made: &Made,
    source: &str,
    can_be_named: bool,
    offer: Option<&(Offered, Option<String>, offered::Links)>,
    changing: Option<&dyn Changing>,
) -> Result<(), NotMade> {
    let note = match offer {
        Some((offered, known, links)) => {
            offered::link(&made.repository, &made.branch, links).await?;
            Note::offered(offered, &made.branch, &made.base, known.as_deref())
        }
        None => Note::new(&made.branch, &made.base, can_be_named),
    };
    write_note(
        &made.root,
        &note
            .untrusted(made.untrusted.clone())
            .managed_by(made.manager.clone()),
    )
    .await?;
    if let Some(source) = &made.untrusted {
        // Whoever makes another worktree from this branch hears of it too.
        distrust(&made.repository, &branch_key(&made.branch), source).await?;
    }
    copy_settings(&made.repository, &made.root).await?;
    let checkout = Places::of(source).await.ok_or(NotMade::NoRepository)?;
    let tell = async |moment| {
        let Some(changing) = changing else {
            return Ok(());
        };
        let fresh = Fresh {
            path: made.root.clone(),
            branch: made.branch.clone(),
            source_checkout: checkout.root.clone(),
            is_untrusted: made.untrusted.is_some(),
        };
        let told = changing.after(fresh, moment).await;
        told.map_err(NotMade::Refused)
    };
    tell(Moment::BeforeIncludes).await?;
    if made.untrusted.is_none() {
        // Somebody else's code must not get the user's passwords.
        let included = includes::include(&checkout.root, &made.root).await;
        included.map_err(|error| NotMade::NotIncluded(Box::new(error)))?;
    }
    tell(Moment::AfterIncludes).await?;
    if !Path::new(&made.cwd).is_dir() {
        return Err(NotMade::FolderMissing(made.cwd.clone()));
    }
    copy_settings(source, &made.cwd).await
}

/// Writes into the settings of a repository whose commits a branch or a remote has.
async fn distrust(repository: &str, key: &str, source: &Source) -> Result<(), NotMade> {
    let source = serde_json::to_string(source).map_err(io::Error::from)?;
    let set = ["config", "--", key, &source];
    Call::new(repository, &set).changes().run().await?;
    Ok(())
}

async fn write_note(root: &str, note: &Note) -> Result<(), NotMade> {
    let own = run(root, &["rev-parse", "--absolute-git-dir"]).await?;
    let path = Path::new(own.text().trim_end_matches('\n')).join(NOTE);
    if let Some(folder) = path.parent() {
        tokio::fs::create_dir_all(folder).await?;
    }
    files::write_private(&path, note.to_string())?;
    Ok(())
}

/// A file that is there stays as it is.
async fn copy_settings(from: &str, to: &str) -> Result<(), NotMade> {
    let to = Path::new(to).join(SETTINGS_FILE);
    if to.symlink_metadata().is_ok() {
        return Ok(());
    }
    match tokio::fs::copy(Path::new(from).join(SETTINGS_FILE), to).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use corso_core::git::WorktreeRequest;
    use corso_system::files::TestFolder;
    use futures_util::future::BoxFuture;

    use super::*;
    use crate::test_helpers::commands;
    use crate::{Unnamed, Unreadable, checkout, rename, report};

    struct Test {
        _folder: TestFolder,
        base: PathBuf,
    }

    impl Test {
        async fn new() -> Self {
            let folder = TestFolder::new();
            let base = folder.0.canonicalize().unwrap();
            std::fs::create_dir_all(base.join("repo/app")).unwrap();
            std::fs::write(base.join("repo/app/file"), "one").unwrap();
            let test = Self {
                _folder: folder,
                base,
            };
            let all = ["init -q -b main", "add .", "commit -q -m one"];
            commands(&test.path("repo"), &all).await;
            test
        }

        fn path(&self, name: &str) -> String {
            self.base.join(name).to_str().unwrap().to_owned()
        }

        async fn make(
            &self,
            source: &str,
            name: Option<&str>,
            wanted: Wanted,
        ) -> Result<Made, NotMade> {
            make(
                &self.path(source),
                name,
                wanted,
                &self.base.join("worktrees"),
                Others::default(),
            )
            .await
        }

        async fn made(&self, source: &str, name: Option<&str>, wanted: Wanted) -> Made {
            self.make(source, name, wanted).await.unwrap()
        }
    }

    fn new(name: Option<&str>, base: Option<&str>) -> Wanted {
        Wanted::New {
            name: name.map(str::to_owned),
            base: base.map(str::to_owned),
        }
    }

    fn read_note(made: &Made) -> serde_json::Value {
        let name = Path::new(&made.root).file_name().unwrap();
        let own = Path::new(&made.repository)
            .join(".git/worktrees")
            .join(name);
        let text = std::fs::read_to_string(own.join(NOTE)).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[tokio::test]
    async fn a_worktree_has_the_same_folder_and_the_settings() {
        let test = Test::new().await;
        std::fs::write(test.base.join("repo/paseo.json"), "{}").unwrap();
        let made = test.made("repo/app", Some("Fix it"), new(None, None)).await;
        assert_eq!(made.repository, test.path("repo"));
        assert_eq!((&*made.branch, &*made.base), ("fix-it", "refs/heads/main"));
        assert_eq!(made.cwd, format!("{}/app", made.root));
        assert!(Path::new(&made.cwd).join("file").exists());
        assert!(Path::new(&made.root).join("paseo.json").exists());
        let note = read_note(&made);
        assert_eq!(note["baseRefName"], "main");
        assert_eq!(note["firstAgentBranchAutoName"]["status"], "pending");

        // One of a worktree that Paseo made comes from the same repository.
        let named = new(Some("other"), None);
        let second = test.made(&made.cwd, Some("fix it"), named).await;
        assert_eq!(second.repository, test.path("repo"));
        assert_eq!(second.root, format!("{}-1", made.root));
        assert_eq!(read_note(&second)["version"], 1);
        let all = test.base.join("worktrees");
        let found = made_worktrees(&test.path("repo"), &all).await.unwrap();
        let found: Vec<_> = found.into_iter().map(|one| one.worktree.path).collect();
        assert_eq!(found, [&*made.root, &*second.root]);
    }

    #[tokio::test]
    async fn a_branch_that_nobody_named_can_get_a_better_name_once() {
        let test = Test::new().await;
        let find = async |made: &Made| Unnamed::take(&made.root, "now").await.unwrap();
        let first = test.made("repo", Some("one"), new(None, None)).await;
        let name = find(&first).await.unwrap().name("Not fine").await;
        assert_eq!(name.unwrap(), None);
        assert!(find(&first).await.is_none());

        for (own, expected) in [("two", "main-2"), ("three", "main-3")] {
            let made = test.made("repo", Some(own), new(None, None)).await;
            let name = find(&made).await.unwrap().name("main").await;
            assert_eq!(name.unwrap().as_deref(), Some(expected));
            let note = read_note(&made);
            assert_eq!(note["firstAgentBranchAutoName"]["status"], "attempted");
            assert_eq!(note["changeRequestLookupTarget"]["headRef"], expected);
        }

        let moved = test.made("repo", Some("four"), new(None, None)).await;
        commands(&moved.root, &["switch -q -c mine"]).await;
        assert!(find(&moved).await.is_none());
        let named = test.made("repo", None, new(Some("own"), None)).await;
        assert!(find(&named).await.is_none());
    }

    #[tokio::test]
    async fn a_folder_without_a_name_gets_that_of_the_branch() {
        let test = Test::new().await;
        let named = |name| new(Some(name), None);
        let made = test.made("repo", None, named("my/Branch")).await;
        assert_eq!(made.branch, "my/Branch");
        assert!(made.root.ends_with("/my-branch"));
        let both = test.made("repo", Some("own"), named("another")).await;
        assert!(both.root.ends_with("/own"));
    }

    #[tokio::test]
    async fn branches_that_are_there_stay_as_they_are() {
        let test = Test::new().await;
        commands(&test.path("repo"), &["branch side"]).await;
        let known = test.made("repo", None, Wanted::Known("side".into())).await;
        assert_eq!((&*known.branch, &*known.base), ("side", "refs/heads/main"));
        let again = test.made("repo", None, Wanted::Known("side".into())).await;
        assert_eq!(again.branch, "side-1");
        let named = test
            .made("repo", Some("new"), new(Some("side"), None))
            .await;
        assert_eq!(named.branch, "new");
        let random = test.made("repo", None, new(None, None)).await;
        assert!(random.root.ends_with(&random.branch));
    }

    #[tokio::test]
    async fn a_branch_of_a_remote_is_brought_along() {
        let test = Test::new().await;
        let (repo, copy) = (test.path("repo"), test.path("copy"));
        commands(&repo, &["branch far", &format!("clone -q {repo} {copy}")]).await;
        commands(&repo, &["commit -q --allow-empty -m two"]).await;
        let far = test.made("copy", None, Wanted::Known("far".into())).await;
        assert_eq!(
            (&*far.branch, &*far.base),
            ("far", "refs/remotes/origin/main")
        );
        let newest = test
            .made("copy", Some("new"), new(None, Some("main")))
            .await;
        let head = git(&newest.root, &["rev-parse", "HEAD"]).await;
        assert_eq!(head, git(&repo, &["rev-parse", "main"]).await);
        assert_eq!(read_note(&newest)["baseRefName"], "main");
    }

    /// `new-workspace.spec.ts`: the main branch of a fork follows the repository that it comes from.
    #[tokio::test]
    async fn a_worktree_of_a_fork_starts_where_its_main_branch_follows() {
        let test = Test::new().await;
        let (repo, fork) = (test.path("repo"), test.path("fork"));
        let copy = format!("clone -q {repo} {fork}");
        let add = format!("clone -q --bare {repo} {}", test.path("upstream"));
        commands(&repo, &[&copy, &add]).await;
        commands(&repo, &["commit -q --allow-empty -m upstream"]).await;
        commands(&repo, &[&format!("push -q {} main", test.path("upstream"))]).await;
        let follow = [
            &format!("remote add upstream {}", test.path("upstream")),
            "fetch -q upstream",
            "branch -q --set-upstream-to=upstream/main main",
        ];
        commands(&fork, &follow).await;
        let head = async |folder: &str, of: &str| git(folder, &["rev-parse", of]).await.unwrap();
        let upstream = head(&fork, "upstream/main").await;
        assert_ne!(upstream, head(&fork, "origin/main").await);

        for (name, base) in [("a", None), ("b", Some("main"))] {
            let made = test.made("fork", Some(name), new(None, base)).await;
            assert_eq!(head(&made.root, "HEAD").await, upstream);
            assert_eq!(made.base, "refs/remotes/upstream/main");
            let note = read_note(&made);
            assert_eq!(note["baseRefName"], "main");
            assert_eq!(note["baseRef"], "refs/remotes/upstream/main");
        }
    }

    /// `new-workspace.spec.ts`: commits that are only here do not go along.
    #[tokio::test]
    async fn a_worktree_leaves_out_what_was_not_sent_yet() {
        let test = Test::new().await;
        let (repo, copy) = (test.path("repo"), test.path("copy"));
        commands(&repo, &[&format!("clone -q {repo} {copy}")]).await;
        commands(&copy, &["commit -q --allow-empty -m own"]).await;
        let made = test.made("copy", Some("a"), new(None, None)).await;
        let there = git(&copy, &["rev-parse", "origin/main"]).await;
        assert_eq!(git(&made.root, &["rev-parse", "HEAD"]).await, there);
        assert_ne!(git(&copy, &["rev-parse", "main"]).await, there);
    }

    #[tokio::test]
    async fn says_why_there_is_no_worktree() {
        let test = Test::new().await;
        std::fs::create_dir(test.base.join("plain")).unwrap();
        std::fs::create_dir(test.base.join("repo/new")).unwrap();
        let cases = [
            (
                "plain",
                None,
                new(None, None),
                "Create worktree requires a git repository",
            ),
            (
                "repo",
                Some("?"),
                new(None, None),
                "Invalid worktree name: Branch name cannot be empty",
            ),
            (
                "repo",
                None,
                new(None, Some("gone")),
                "Base branch not found: gone",
            ),
            (
                "repo",
                None,
                new(Some("a b"), None),
                "Invalid branch name: Git rejected ref name 'a b'",
            ),
            (
                "repo",
                None,
                Wanted::Known("gone".into()),
                "Unknown branch: gone",
            ),
        ];
        for (source, name, wanted, why) in cases {
            let error = test.make(source, name, wanted).await.unwrap_err();
            assert_eq!(error.to_string(), why);
        }
        // This is found out after the worktree is there, so it has to go again.
        let error = test.make("repo/new", Some("x"), new(None, None)).await;
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("Selected project directory is missing from the worktree: "));
        let left = worktrees(&test.path("repo")).await.unwrap();
        assert_eq!(left.len(), 1);
        let folder = folder_of(&test.path("repo"), &test.base.join("worktrees"));
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn tags_and_commits_can_be_the_start() {
        let test = Test::new().await;
        let repo = test.path("repo");
        commands(&repo, &["tag v1"]).await;
        let head = git(&repo, &["rev-parse", "HEAD"]).await.unwrap();
        let tag = test.made("repo", Some("a"), new(None, Some("v1"))).await;
        assert_eq!(tag.base, "refs/tags/v1");
        let commit = test
            .made("repo", Some("b"), new(None, Some(&head[..8])))
            .await;
        assert_eq!(commit.base, head);
    }

    #[tokio::test]
    async fn a_worktree_is_compared_with_the_base_it_has_now() {
        let test = Test::new().await;
        let (repo, all) = (test.path("repo"), test.base.join("worktrees"));
        commands(&repo, &["branch side", "commit -q --allow-empty -m two"]).await;
        let made = test.made("repo", Some("new"), new(None, None)).await;
        let state = async || report(&made.root, &all).await.unwrap().unwrap();
        let apart = async || state().await.apart.map(|apart| (apart.ahead, apart.behind));
        assert!(state().await.is_ours);
        assert_eq!(state().await.base.unwrap().name, "refs/heads/main");
        assert_eq!(apart().await, Some((0, 0)));

        let (before, base) = set_base(&made.root, "side").await.unwrap();
        assert_eq!(before, "refs/heads/main");
        assert_eq!(base, "refs/heads/side");
        assert_eq!(state().await.base.unwrap().name, "refs/heads/side");
        assert_eq!(apart().await, Some((1, 0)));
        assert_eq!(read_note(&made)["baseRefName"], "side");

        commands(&repo, &["branch -D side"]).await;
        assert_eq!(state().await.base.unwrap().reference, None);
        assert_eq!(apart().await, None);
        let unknown = set_base(&made.root, "nowhere").await;
        assert!(matches!(unknown, Err(NotMade::BadStart(_))));
        assert!(matches!(
            set_base(&repo, "main").await,
            Err(NotMade::NoNote)
        ));
    }

    #[tokio::test]
    async fn a_new_base_stays_if_something_else_is_noted_at_the_same_time() {
        let test = Test::new().await;
        let made = test.made("repo", Some("new"), new(None, None)).await;
        commands(&test.path("repo"), &["branch side"]).await;
        let root = made.root.clone();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let others = std::thread::spawn(move || {
            let mut ports = (1..).filter_map(std::num::NonZeroU64::new);
            while stopped.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                let port = ports.next().unwrap();
                change_note(&root, |note| Some(note.with_port(port))).unwrap();
                // Lets the change of the base have its turn.
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        for name in ["side", "main"].repeat(20) {
            let (_, base) = set_base(&made.root, name).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            assert_eq!(read_note(&made)["baseRef"], base);
        }
        drop(stop);
        others.join().unwrap();
    }

    #[tokio::test]
    async fn a_worktree_is_ours_by_its_place_or_its_note() {
        let test = Test::new().await;
        let all = test.base.join("worktrees");
        let made = test.made("repo", Some("new"), new(None, None)).await;
        let other = test.base.join("other");
        assert!(is_made(&made.root, &other));

        let by_hand = |folder: &Path| folder.to_string_lossy().into_owned();
        let near = by_hand(&Path::new(&made.root).with_file_name("by-hand"));
        let far = by_hand(&test.base.join("far"));
        for folder in [&near, &far] {
            let add = ["worktree", "add", "-q", "--detach", folder];
            run(&made.root, &add).await.unwrap();
        }
        assert!(is_made(&near, &all));
        assert!(!is_made(&far, &all));
        // Paseo doesn't look at the place if the folder has another name.
        std::fs::rename(&all, &other).unwrap();
        let moved = by_hand(&other.join(Path::new(&near).strip_prefix(&all).unwrap()));
        assert!(!is_made(&moved, &other));
        std::fs::rename(&other, &all).unwrap();

        // A worktree around the folder of all worktrees says nothing about those.
        let inner = Path::new(&made.root).join("home/worktrees");
        std::fs::create_dir_all(inner.join("repo/name")).unwrap();
        assert!(!is_made(&by_hand(&inner.join("repo")), &inner));
        assert!(is_made(&by_hand(&inner.join("repo/name")), &inner));
    }

    #[tokio::test]
    async fn a_damaged_note_is_an_error_only_where_paseo_keeps_worktrees() {
        let test = Test::new().await;
        let all = test.base.join("worktrees");
        let made = test.made("repo", Some("new"), new(None, None)).await;
        rename(&made.root, &NewName::new("other").unwrap())
            .await
            .unwrap();
        let target = &read_note(&made)["changeRequestLookupTarget"];
        assert_eq!(target["localBranchName"], "other");

        let own = run(&made.root, &["rev-parse", "--absolute-git-dir"])
            .await
            .unwrap();
        let note = Path::new(own.text().trim()).join(NOTE);
        for text in ["{".to_owned(), " ".repeat(70_000)] {
            std::fs::write(&note, text).unwrap();
            assert!(matches!(
                report(&made.root, &all).await,
                Err(Unreadable::Note(_))
            ));
            assert!(checkout(&made.root, &all).await.is_err());
            let base = set_base(&made.root, "main").await;
            assert!(matches!(base, Err(NotMade::Git(Failure::Note(_)))));
            assert!(is_made(&made.root, &all));
            let next = make(
                &made.root,
                Some("next"),
                new(None, None),
                &all,
                Others::default(),
            )
            .await;
            assert!(matches!(next, Err(NotMade::Git(Failure::Note(_)))));

            let elsewhere = test.base.join("none");
            assert!(!is_made(&made.root, &elsewhere));
            let state = report(&made.root, &elsewhere).await.unwrap().unwrap();
            assert_eq!(state.base.unwrap().name, "main");
        }
    }

    /// Moves each worktree to another folder and branch, and may refuse it once it is there.
    struct Mover {
        folder: PathBuf,
        refuses: Option<Moment>,
        told: std::sync::Mutex<Vec<(Fresh, Moment)>>,
    }

    impl Mover {
        fn new(test: &Test, refuses: Option<Moment>) -> Self {
            Self {
                folder: test.base.join("elsewhere/moved"),
                refuses,
                told: std::sync::Mutex::default(),
            }
        }

        async fn make(&self, test: &Test) -> Result<Made, NotMade> {
            let all = test.base.join("worktrees");
            let wanted = new(Some("asked"), None);
            let others = Others {
                changing: Some(self),
                managing: None,
            };
            make(&test.path("repo/app"), None, wanted, &all, others).await
        }
    }

    impl Changing for Mover {
        fn is_wanted(&self) -> bool {
            true
        }

        fn before(
            &self,
            request: WorktreeRequest,
        ) -> BoxFuture<'_, Result<WorktreeRequest, String>> {
            Box::pin(async move {
                assert_eq!((&*request.branch, &*request.slug), ("asked", "asked"));
                assert_eq!(request.source_checkout, request.repo_root);
                Ok(WorktreeRequest {
                    branch: "changed".into(),
                    path: self.folder.to_str().unwrap().into(),
                    ..request
                })
            })
        }

        fn after(&self, fresh: Fresh, moment: Moment) -> BoxFuture<'_, Result<(), String>> {
            self.told.lock().unwrap().push((fresh, moment));
            let answer = match self.refuses == Some(moment) {
                true => Err("not here".into()),
                false => Ok(()),
            };
            Box::pin(async { answer })
        }
    }

    #[tokio::test]
    async fn others_can_change_a_worktree_and_hear_when_it_is_there() {
        let test = Test::new().await;
        let mover = Mover::new(&test, None);
        let made = mover.make(&test).await.unwrap();
        assert_eq!(made.root, test.path("elsewhere/moved"));
        assert_eq!(made.cwd, test.path("elsewhere/moved/app"));
        assert_eq!((&*made.branch, &*made.base), ("changed", "refs/heads/main"));
        let fresh = Fresh {
            path: made.root,
            branch: "changed".into(),
            source_checkout: test.path("repo"),
            is_untrusted: false,
        };
        let told = [Moment::BeforeIncludes, Moment::AfterIncludes];
        let told = told.map(|moment| (fresh.clone(), moment));
        assert_eq!(*mover.told.lock().unwrap(), told);
    }

    #[tokio::test]
    async fn only_the_branch_is_left_of_a_worktree_that_others_refuse() {
        let test = Test::new().await;
        let repository = test.path("repo");
        for moment in [Moment::BeforeIncludes, Moment::AfterIncludes] {
            let refused = Mover::new(&test, Some(moment)).make(&test).await;
            assert_eq!(refused.unwrap_err().to_string(), "not here");
            assert!(!test.base.join("elsewhere/moved").exists());
            assert!(tip(&repository, "changed").await.is_some());
            commands(&repository, &["branch -q -D changed"]).await;
        }
    }
}
