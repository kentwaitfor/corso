//! Plugins that the daemon gets from Git, npm or a list of plugins, and keeps in its own folder. Each version is in a
//! new folder there, so that a plugin keeps running until the next version is ready.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use corso_git::sources::{Remote, commit_of, is_before, requested};
use corso_system::file_errors::said;
use corso_system::files::{private_folder, read_optional, write_private};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::fs;
use url::Url;
use uuid::Uuid;

use crate::service::{NotDone, not_done, resolved};
use crate::sessions::PluginId;
use npm::Artifact;
use registry::{Found, Listed, Registries};
use versions::Version;

pub mod npm;
pub mod registry;
pub mod versions;

/// What the daemon remembers of a plugin that it got from somewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Record {
    Git {
        /// With the password, if the user gave one.
        remote: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<Listed>,
    },
    Npm {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<Listed>,
    },
}

impl Record {
    fn listed_in(self, list: Listed) -> Self {
        let registry = Some(list);
        match self {
            Self::Git { remote, .. } => Self::Git { remote, registry },
            Self::Npm { .. } => Self::Npm { registry },
        }
    }
}

/// Where an installed plugin is from, as clients see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Identity {
    Directory {
        path: String,
    },
    Git {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<Listed>,
        /// Without a password.
        remote: String,
        plugin_path: String,
    },
    Npm {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<Listed>,
        package_name: String,
        plugin_path: String,
    },
}

impl Identity {
    fn kind(&self) -> &'static str {
        match self {
            Self::Directory { .. } => "directory",
            Self::Git { .. } => "git",
            Self::Npm { .. } => "npm",
        }
    }

    fn registry(&self) -> Option<&Listed> {
        match self {
            Self::Directory { .. } => None,
            Self::Git { registry, .. } | Self::Npm { registry, .. } => registry.as_ref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    pub identity: Identity,
    /// A commit or a version. `None` if it cannot be read, or for a folder of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<String>,
}

/// Exactly one version of a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    Git { commit: String },
    Npm(Artifact),
}

/// The version that a user would like instead of the newest one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Selection {
    Git {
        #[serde(rename = "ref")]
        revision: String,
    },
    Npm {
        version: String,
    },
}

/// An update that a user has seen and can agree to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    expected: Expected,
    target: Target,
}

/// What has to be installed still when the update begins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    identity: Identity,
    installation_root: String,
    revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Update,
    Current,
    InstalledNewer,
    Local,
}

/// What an update would do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preview {
    pub id: String,
    pub outcome: Outcome,
    pub current: Installation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    pub links: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,
}

/// What to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub place: String,
    pub revision: Option<String>,
    /// Where in it the plugin is.
    pub inside: Option<String>,
}

/// A version that is here but does not run yet.
#[derive(Debug, Clone)]
pub struct Candidate {
    /// Has the plugin itself.
    pub folder: PathBuf,
    root: PathBuf,
    record: Record,
    target: Option<Target>,
}

/// An installed version.
struct Located {
    /// The folder of only this version.
    root: PathBuf,
    /// The checkout or the package.
    content: PathBuf,
    identity: Identity,
}

pub struct Sources {
    root: PathBuf,
    file: PathBuf,
    registries: Registries,
    records: Mutex<IndexMap<String, Record>>,
}

impl Sources {
    /// Fails if the list of what is installed cannot be read, because it would be lost with the next change.
    pub fn open(home: &Path, registries: Registries) -> io::Result<Self> {
        let root = home.join("plugins");
        let file = root.join("sources.json");
        let saved = read_optional(&file)?.map_or_else(|| Ok(IndexMap::new()), |text| read(&text));
        let records = saved.map_err(|error| {
            let why = format!("{}: {error}", file.display());
            io::Error::new(io::ErrorKind::InvalidData, why)
        })?;
        Ok(Self {
            root,
            file,
            registries,
            records: Mutex::new(records),
        })
    }

    pub fn registries(&self) -> &Registries {
        &self.registries
    }

    fn lock(&self) -> MutexGuard<'_, IndexMap<String, Record>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, id: &PluginId) -> Option<Record> {
        self.lock().get(id.as_str()).cloned()
    }

    fn change(&self, change: impl FnOnce(&mut IndexMap<String, Record>)) -> Result<(), NotDone> {
        let mut records = self.lock();
        change(&mut records);
        let text = serde_json::to_string_pretty(&*records).map_err(not_done)?;
        write_private(&self.file, format!("{text}\n"))
            .map_err(|error| NotDone(said(&error, "open", &self.file)))
    }

    /// Finds out what a folder of ours has from its path alone.
    fn locate(&self, id: &PluginId, folder: &Path, record: &Record) -> Result<Located, NotDone> {
        let outside = || {
            NotDone(format!(
                "Plugin directory is outside its managed installation: {id}"
            ))
        };
        let own = self.root.join(id.as_str());
        let folder = resolved(&folder.to_string_lossy());
        let parts = folder.strip_prefix(&own).map_err(|_| outside())?;
        let parts: Vec<_> = parts
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect();
        let version = parts.first().ok_or_else(outside)?;
        // Paseo once had the start of the commit in front.
        let name = match version.split_once('-') {
            Some((start, rest)) if matches!(record, Record::Git { .. }) && start.len() == 12 => {
                rest
            }
            _ => version,
        };
        let is_ours = Uuid::parse_str(name).is_ok_and(|it| it.hyphenated().to_string() == name);
        if !is_ours {
            return Err(outside());
        }
        let root = own.join(&**version);
        let within = |start: usize| match parts.get(start..).unwrap_or_default() {
            [] => ".".to_owned(),
            parts => parts.join("/"),
        };
        let kept = parts.get(1).map(|part| &**part);
        match record {
            Record::Git { remote, registry } => {
                if kept != Some("checkout") {
                    return Err(NotDone(format!("Invalid Git installation directory: {id}")));
                }
                Ok(Located {
                    content: root.join("checkout"),
                    root,
                    identity: Identity::Git {
                        registry: registry.clone(),
                        remote: Remote::new(remote).map_err(not_done)?.shown(),
                        plugin_path: within(2),
                    },
                })
            }
            Record::Npm { registry } => {
                let first = parts.get(2).filter(|_| kept == Some("node_modules"));
                let wrong = || NotDone(format!("Invalid npm installation directory: {id}"));
                let end = if first.ok_or_else(wrong)?.starts_with('@') {
                    4
                } else {
                    3
                };
                let package = parts[2..end.min(parts.len())].join("/");
                if !npm::is_npm(&package) {
                    return Err(NotDone(format!("Invalid npm package directory: {id}")));
                }
                Ok(Located {
                    content: root.join("node_modules").join(&package),
                    root,
                    identity: Identity::Npm {
                        registry: registry.clone(),
                        package_name: package,
                        plugin_path: within(end),
                    },
                })
            }
        }
    }

    /// Where a plugin is from. Everything that the daemon did not get itself is a folder of the user.
    pub async fn describe(&self, id: &PluginId, folder: &str) -> Result<Installation, NotDone> {
        let folder = resolved(folder);
        let Some(record) = self.record(id) else {
            let path = folder.to_string_lossy().into_owned();
            return Ok(Installation {
                identity: Identity::Directory { path },
                current_revision: None,
            });
        };
        let located = self.locate(id, &folder, &record)?;
        Ok(Installation {
            current_revision: self.revision(&located, &folder).await.ok(),
            identity: located.identity,
        })
    }

    async fn revision(&self, located: &Located, folder: &Path) -> Result<String, NotDone> {
        stays_inside(&self.root, &located.root).await?;
        stays_inside(&located.root, folder).await?;
        match &located.identity {
            Identity::Npm { package_name, .. } => {
                Ok(npm::installed(&located.root, package_name).await?.version)
            }
            _ => commit_of(&located.content, "HEAD").await.map_err(not_done),
        }
    }

    /// Gets what the user asked for. Nothing of it runs yet, and it has no place of its own yet.
    pub async fn get(&self, wanted: Wanted) -> Result<Candidate, NotDone> {
        let Some(listed) = Listed::read(&wanted.place, Some(&self.registries)) else {
            return self.fetch(wanted, None).await;
        };
        if wanted.revision.is_some() {
            let why = "Registry installs pin the reviewed revision. Drop --ref, or install from an explicit github:owner/repository source to choose a revision.";
            return Err(NotDone(why.into()));
        }
        if wanted.inside.is_some() {
            let why = "Registry sources use their reviewed artifact path and revision";
            return Err(NotDone(why.into()));
        }
        let found = self.registries.resolve(&listed, true).await?;
        self.fetch_listed(found, listed).await
    }

    async fn fetch_listed(&self, found: Found, listed: Listed) -> Result<Candidate, NotDone> {
        let target = found.target();
        let mut candidate = self.fetch(found.wanted(), Some(target)).await?;
        candidate.record = candidate.record.listed_in(listed);
        Ok(candidate)
    }

    /// Gets what `wanted` says, which has to be `target` if there is one.
    async fn fetch(&self, wanted: Wanted, target: Option<Target>) -> Result<Candidate, NotDone> {
        let inside = inside(wanted.inside.as_deref())?;
        let root = self.spare();
        let fetched = async {
            private_folder(&root).map_err(not_done)?;
            stays_inside(&self.root, &root).await?;
            let revision = wanted.revision.as_deref();
            let (content, record) = if npm::is_npm(&wanted.place) {
                if revision.is_some() {
                    let why = "Plugin --ref is only valid for Git sources; use npm:package@version for npm";
                    return Err(NotDone(why.into()));
                }
                let reviewed = match &target {
                    Some(Target::Npm(artifact)) => Some(artifact),
                    _ => None,
                };
                let package = npm::install(&wanted.place, &root, reviewed).await?;
                let content = root.join("node_modules").join(package);
                (content, Record::Npm { registry: None })
            } else {
                let remote = Remote::new(&address(&wanted.place)?).map_err(not_done)?;
                let content = root.join("checkout");
                remote.copy(&content).await.map_err(not_done)?;
                let commit = requested(&content, revision).await.map_err(not_done)?;
                if matches!(&target, Some(Target::Git { commit: seen }) if *seen != commit) {
                    return Err(NotDone("Git target changed since review".into()));
                }
                remote
                    .check_out(&content, &commit)
                    .await
                    .map_err(not_done)?;
                let remote = remote.address().to_owned();
                (
                    content,
                    Record::Git {
                        remote,
                        registry: None,
                    },
                )
            };
            let folder = match inside.as_os_str().is_empty() {
                true => content.clone(),
                false => content.join(&inside),
            };
            stays_inside(&content, &folder).await?;
            Ok((folder, record))
        };
        match fetched.await {
            Ok((folder, record)) => Ok(Candidate {
                folder,
                root,
                record,
                target,
            }),
            Err(error) => {
                let _ = fs::remove_dir_all(&root).await;
                Err(error)
            }
        }
    }

    /// A folder for what is not whole yet. Nobody has it.
    fn spare(&self) -> PathBuf {
        self.root.join(".staging").join(Uuid::new_v4().to_string())
    }

    /// Moves a version to where it stays. It is lost if that fails.
    pub async fn place(
        &self,
        id: &PluginId,
        mut candidate: Candidate,
    ) -> Result<Candidate, NotDone> {
        let own = self.root.join(id.as_str());
        let placed = async {
            private_folder(&own).map_err(not_done)?;
            stays_inside(&self.root, &own).await?;
            let root = own.join(Uuid::new_v4().to_string());
            let folder = candidate.folder.strip_prefix(&candidate.root);
            let folder = root.join(folder.map_err(not_done)?);
            let moved = fs::rename(&candidate.root, &root).await;
            moved.map_err(|error| NotDone(said(&error, "rename", &candidate.root)))?;
            Ok((root, folder))
        };
        match placed.await {
            Ok((root, folder)) => {
                candidate.root = root;
                candidate.folder = folder;
                Ok(candidate)
            }
            Err(error) => {
                self.discard(&candidate).await;
                Err(error)
            }
        }
    }

    /// Makes sure that a version is still the one that was asked for. Its own programs could have changed it.
    pub async fn verify(&self, id: &PluginId, candidate: &Candidate) -> Result<(), NotDone> {
        let located = self.locate(id, &candidate.folder, &candidate.record)?;
        let revision = self.revision(&located, &candidate.folder).await?;
        match (&candidate.target, &located.identity) {
            (Some(Target::Git { commit }), _) if *commit != revision => Err(NotDone(
                "Preparation changed the reviewed Git commit".into(),
            )),
            (Some(Target::Npm(reviewed)), Identity::Npm { package_name, .. }) => {
                let installed = npm::installed(&located.root, package_name).await?;
                match installed.is_same(reviewed) {
                    true => Ok(()),
                    false => Err(NotDone(
                        "Preparation changed the reviewed npm artifact".into(),
                    )),
                }
            }
            _ => Ok(()),
        }
    }

    pub async fn discard(&self, candidate: &Candidate) {
        if let Err(error) = remove(&candidate.root).await {
            tracing::warn!(%error, "cannot remove a version of a plugin");
        }
    }

    /// Remembers where a plugin is from.
    pub fn keep(&self, id: &PluginId, candidate: &Candidate) -> Result<(), NotDone> {
        self.change(|records| {
            records.insert(id.to_string(), candidate.record.clone());
        })
    }

    /// Removes a version that no longer runs.
    pub async fn remove_version(&self, id: &PluginId, folder: &str) -> Result<(), NotDone> {
        let record = self.record(id).ok_or_else(|| is_local(id))?;
        let located = self.locate(id, Path::new(folder), &record)?;
        stays_inside(&self.root, &self.root.join(id.as_str())).await?;
        remove(&located.root).await.map_err(not_done)
    }

    /// Removes all versions of a plugin. A folder of the user stays.
    pub async fn forget(&self, id: &PluginId) -> Result<(), NotDone> {
        if self.record(id).is_none() {
            return Ok(());
        }
        let own = self.root.join(id.as_str());
        if own.exists() {
            stays_inside(&self.root, &own).await?;
            remove(&own).await.map_err(not_done)?;
        }
        self.change(|records| {
            records.shift_remove(id.as_str());
        })
    }

    /// Looks for another version, and says what an update would do.
    pub async fn preview(
        &self,
        id: &PluginId,
        folder: &str,
        selection: Option<&Selection>,
    ) -> Result<Preview, NotDone> {
        let current = self.describe(id, folder).await?;
        let Some(record) = self.record(id) else {
            if selection.is_some() {
                return Err(is_local(id));
            }
            return Ok(Preview {
                id: id.to_string(),
                outcome: Outcome::Local,
                current,
                target: None,
                links: vec![],
                proposal: None,
            });
        };
        let Some(revision) = current.current_revision.clone() else {
            return Err(NotDone(format!(
                "Installed revision is unavailable for {id}; restore its acquisition artifacts before updating"
            )));
        };
        let kind = current.identity.kind();
        let selected = selection.map(|selection| match selection {
            Selection::Git { .. } => "git",
            Selection::Npm { .. } => "npm",
        });
        if selected.is_some_and(|selected| selected != kind) {
            return Err(NotDone(format!(
                "Update target does not match {kind} source: {id}"
            )));
        }
        let located = self.locate(id, Path::new(folder), &record)?;
        let target = match (&current.identity, selection) {
            (identity, selection) if identity.registry().is_some() => {
                if selection.is_some() {
                    let why = "Registry updates use only the reviewed registry pin";
                    return Err(NotDone(why.into()));
                }
                self.pin(identity).await?.target()
            }
            (Identity::Npm { package_name, .. }, selection) => {
                let wanted = match selection {
                    Some(Selection::Npm { version }) => version,
                    _ => "latest",
                };
                Target::Npm(npm::newest(package_name, wanted, &self.root).await?)
            }
            (_, selection) => {
                let Record::Git { remote, .. } = &record else {
                    return Err(NotDone("Git source is no longer configured".into()));
                };
                let revision = match selection {
                    Some(Selection::Git { revision }) => Some(revision.as_str()),
                    _ => None,
                };
                let remote = Remote::new(remote).map_err(not_done)?;
                let commit = remote.latest(revision, &self.spare()).await;
                Target::Git {
                    commit: commit.map_err(not_done)?,
                }
            }
        };
        let is_wanted = selection.is_some();
        let outcome = outcome(&target, &revision, &located.content, is_wanted).await?;
        let proposal = (outcome == Outcome::Update).then(|| Proposal {
            id: id.to_string(),
            expected: Expected {
                identity: current.identity.clone(),
                installation_root: located.root.to_string_lossy().into_owned(),
                revision: revision.clone(),
            },
            target: target.clone(),
        });
        Ok(Preview {
            id: id.to_string(),
            outcome,
            links: links(&current.identity, &revision, &target),
            current,
            target: Some(target),
            proposal,
        })
    }

    /// What the plugin's list has for it now. It cannot name another place than before.
    async fn pin(&self, identity: &Identity) -> Result<Found, NotDone> {
        let listed = identity.registry();
        let listed = listed.ok_or_else(|| NotDone("The plugin is in no registry".into()))?;
        let found = self.registries.resolve(listed, false).await?;
        let is_same = match (identity, &found) {
            (
                Identity::Npm {
                    package_name,
                    plugin_path,
                    ..
                },
                Found::Npm { package, .. },
            ) => package_name == package && plugin_path == ".",
            (
                Identity::Git {
                    remote,
                    plugin_path,
                    ..
                },
                Found::Git {
                    remote: now,
                    inside,
                    ..
                },
            ) => {
                *remote == Remote::new(now).map_err(not_done)?.shown()
                    && plugin_path == inside.as_deref().unwrap_or(".")
            }
            _ => false,
        };
        match is_same {
            true => Ok(found),
            false => Err(NotDone(
                "Registry artifact source changed; reinstall to approve the new source".into(),
            )),
        }
    }

    /// Makes sure that nothing changed since the user saw the update.
    pub async fn is_current(&self, proposal: &Proposal, folder: &str) -> Result<(), NotDone> {
        let id = PluginId::new(&*proposal.id);
        let current = self.describe(&id, folder).await?;
        let record = self.record(&id).ok_or_else(|| is_local(&id))?;
        let located = self.locate(&id, Path::new(folder), &record)?;
        let expected = &proposal.expected;
        let is_same = current.identity == expected.identity
            && current.current_revision.as_ref() == Some(&expected.revision)
            && located.root.to_string_lossy() == expected.installation_root;
        if !is_same {
            return Err(NotDone(format!(
                "Plugin {id} changed since review; check again"
            )));
        }
        match (&proposal.target, &current.identity) {
            (Target::Git { .. }, Identity::Git { .. }) | (Target::Npm(_), Identity::Npm { .. }) => {
                Ok(())
            }
            _ => Err(no_match()),
        }
    }

    /// Gets the version of an update.
    pub async fn get_update(
        &self,
        proposal: &Proposal,
        folder: &str,
    ) -> Result<Candidate, NotDone> {
        self.is_current(proposal, folder).await?;
        let id = PluginId::new(&*proposal.id);
        let record = self.record(&id).ok_or_else(|| is_local(&id))?;
        let identity = self.locate(&id, Path::new(folder), &record)?.identity;
        let target = &proposal.target;
        if let Some(listed) = identity.registry() {
            let found = self.pin(&identity).await?;
            if found.target() != *target {
                let why = "Registry pin changed since review; check again";
                return Err(NotDone(why.into()));
            }
            return self.fetch_listed(found, listed.clone()).await;
        }
        let wanted = match (identity, record, target) {
            (
                Identity::Git { plugin_path, .. },
                Record::Git { remote, .. },
                Target::Git { commit },
            ) => Wanted {
                place: format!("git:{remote}"),
                revision: Some(commit.clone()),
                inside: Some(plugin_path),
            },
            (
                Identity::Npm {
                    package_name,
                    plugin_path,
                    ..
                },
                _,
                Target::Npm(artifact),
            ) => Wanted {
                place: format!("npm:{package_name}@{}", artifact.version),
                revision: None,
                inside: Some(plugin_path),
            },
            _ => return Err(no_match()),
        };
        self.fetch(wanted, Some(target.clone())).await
    }
}

fn no_match() -> NotDone {
    NotDone("Update target does not match the installed source".into())
}

fn is_local(id: &PluginId) -> NotDone {
    NotDone(format!("Plugin is a local directory: {id}"))
}

fn read(text: &str) -> Result<IndexMap<String, Record>, String> {
    let mut saved: IndexMap<String, Value> =
        serde_json::from_str(text).map_err(|error| error.to_string())?;
    let records = saved.drain(..).map(|(id, mut record)| {
        // The first ones were all from Git and did not say it.
        if let Some(record) = record.as_object_mut() {
            record.entry("kind").or_insert("git".into());
        }
        if !PluginId::new(&*id).is_valid() {
            return Err(format!("Invalid plugin ID: {id}"));
        }
        let record = serde_json::from_value(record).map_err(|error| format!("{id}: {error}"))?;
        match &record {
            Record::Git { remote, .. } if remote.is_empty() => Err(format!("{id}: no remote")),
            _ => Ok((id, record)),
        }
    });
    records.collect()
}

async fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder).await {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Follows all links. A plugin could have one that leads out of its folder.
async fn stays_inside(root: &Path, folder: &Path) -> Result<(), NotDone> {
    let real = async |path: &Path| {
        let real = fs::canonicalize(path).await;
        real.map_err(|error| NotDone(said(&error, "realpath", path)))
    };
    match real(folder).await?.starts_with(real(root).await?) {
        true => Ok(()),
        false => Err(NotDone("Plugin path escapes the repository".into())),
    }
}

/// The path of a plugin in its repository or package, without `.` and `..`.
fn inside(path: Option<&str>) -> Result<PathBuf, NotDone> {
    let mut plain = PathBuf::new();
    for part in Path::new(path.unwrap_or_default()).components() {
        match part {
            Component::RootDir | Component::Prefix(_) => {
                let why = "Plugin path must be relative to the repository";
                return Err(NotDone(why.into()));
            }
            Component::CurDir => {}
            Component::ParentDir if !plain.pop() => {
                let why = "Plugin path must stay inside the repository";
                return Err(NotDone(why.into()));
            }
            Component::ParentDir => {}
            Component::Normal(part) => plain.push(part),
        }
    }
    Ok(plain)
}

/// The address of a repository. Only a text that says that it means Git can be as short as `owner/repository`.
fn address(place: &str) -> Result<String, NotDone> {
    let is_part = |part: &str| {
        let is_fine = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
        !part.is_empty() && part.bytes().all(is_fine)
    };
    let short = |text: &str| {
        let (owner, name) = text.split_once('/')?;
        let name = (is_part(owner) && is_part(name)).then_some(name)?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        Some(format!("https://github.com/{owner}/{name}.git"))
    };
    if let Some(text) = place.strip_prefix("github:") {
        let why = "Use github:owner/repository for a GitHub plugin source";
        return short(text).ok_or_else(|| NotDone(why.into()));
    }
    let marked = place
        .strip_prefix("git:")
        .filter(|_| !place.starts_with("git://"));
    if let Some(address) = marked.and_then(short) {
        return Ok(address);
    }
    let text = marked.unwrap_or(place);
    let schemes = ["http://", "https://", "ssh://", "git://", "file://"];
    let is_url = schemes.iter().any(|scheme| text.starts_with(scheme));
    let is_near_ssh = text.split_once('@').is_some_and(|(user, rest)| {
        let has = |text: &str, not: char| text.contains(|it: char| it == not || it.is_whitespace());
        let host = rest.split_once(':');
        !user.is_empty()
            && !has(user, '/')
            && host
                .is_some_and(|(host, path)| !host.is_empty() && !has(host, ':') && !path.is_empty())
    });
    match is_url || is_near_ssh {
        true => Ok(text.into()),
        false => Err(NotDone(format!(
            "Plugin source is neither an existing directory nor a Git URL: {text}"
        ))),
    }
}

async fn outcome(
    target: &Target,
    current: &str,
    content: &Path,
    is_wanted: bool,
) -> Result<Outcome, NotDone> {
    let is_older = match target {
        Target::Git { commit } if commit == current => return Ok(Outcome::Current),
        // The user can go back to an older one.
        Target::Git { .. } if is_wanted => false,
        Target::Git { commit } => is_before(content, commit, current)
            .await
            .map_err(not_done)?,
        Target::Npm(artifact) => {
            let read = |version: &str| Version::read(version).map_err(NotDone);
            let (new, old) = (read(&artifact.version)?, read(current)?);
            if new == old {
                return Ok(Outcome::Current);
            }
            new < old && !is_wanted
        }
    };
    Ok(match is_older {
        true => Outcome::InstalledNewer,
        false => Outcome::Update,
    })
}

/// Pages where a user can see what an update changes.
fn links(from: &Identity, current: &str, target: &Target) -> Vec<String> {
    match (from, target) {
        (Identity::Npm { package_name, .. }, Target::Npm(artifact)) => {
            let from = Url::parse(&artifact.resolved);
            if !from.is_ok_and(|from| from.host_str() == Some("registry.npmjs.org")) {
                return vec![];
            }
            // It is the only letter in a version that means something else in an address.
            let page = |version: &str| {
                let version = version.replace('+', "%2B");
                format!("https://www.npmjs.com/package/{package_name}/v/{version}")
            };
            vec![page(current), page(&artifact.version)]
        }
        (Identity::Git { remote, .. }, Target::Git { commit }) => {
            let near_ssh = remote
                .strip_prefix("git@")
                .and_then(|rest| rest.split_once(':'));
            let page = match (near_ssh, remote.strip_prefix("ssh://")) {
                (Some((host, path)), _) => format!("https://{host}/{path}"),
                (None, Some(rest)) => {
                    format!("https://{}", rest.strip_prefix("git@").unwrap_or(rest))
                }
                (None, None) => remote.clone(),
            };
            let page = Url::parse(page.strip_suffix(".git").unwrap_or(&page)).ok();
            let compare = page.as_ref().and_then(|page| match page.host_str()? {
                "github.com" => Some("compare"),
                "gitlab.com" => Some("-/compare"),
                _ => None,
            });
            let link = page.as_ref().zip(compare).map(|(page, compare)| {
                let (origin, path) = (page.origin().ascii_serialization(), page.path());
                format!("{origin}{path}/{compare}/{current}...{commit}")
            });
            link.into_iter().collect()
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_can_be_named_in_several_ways() {
        let github = "https://github.com/me/it.git";
        for (place, expected) in [
            ("github:me/it", github),
            ("github:me/it.git", github),
            ("git:me/it", github),
            ("git:https://git.example/it", "https://git.example/it"),
            ("git://git.example/it", "git://git.example/it"),
            ("git@git.example:me/it", "git@git.example:me/it"),
            ("git:me@git.example:it", "me@git.example:it"),
        ] {
            assert_eq!(address(place).as_deref(), Ok(expected), "{place}");
        }
        for place in [
            "github:me",
            "github:https://github.com/me/it",
            "Me/it",
            "git:it",
            "@a:b",
        ] {
            assert!(address(place).is_err(), "{place}");
        }
    }

    #[test]
    fn a_plugin_is_inside_its_repository() {
        let path = |text| inside(Some(text)).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(path("a/./b/../c/").as_deref(), Ok("a/c"));
        assert_eq!(path(".").as_deref(), Ok(""));
        assert!(path("/a").unwrap_err().0.contains("must be relative"));
        assert!(
            path("a/../../b")
                .unwrap_err()
                .0
                .contains("must stay inside")
        );
    }

    #[test]
    fn records_of_all_versions_can_be_read() {
        let text = r#"{ "a": { "remote": "x", "selector": "main" }, "b": { "kind": "npm", "root": "y" } }"#;
        let records = read(text).unwrap();
        let old = Record::Git {
            remote: "x".into(),
            registry: None,
        };
        assert_eq!(
            (&records["a"], &records["b"]),
            (&old, &Record::Npm { registry: None })
        );
        assert!(read(r#"{ "../a": { "kind": "npm" } }"#).is_err());
        assert!(read(r#"{ "a": { "kind": "oci" } }"#).is_err());
    }

    #[test]
    fn the_path_says_what_is_installed() {
        let home = corso_system::files::TestFolder::new();
        let sources = Sources::open(&home.0, Registries::default()).unwrap();
        let id = PluginId::new("a");
        let version = "0b1f1c1e-3b1d-4e0f-9d0a-1c2d3e4f5a6b";
        let own = home.0.join("plugins/a");
        let git = Record::Git {
            remote: "https://me:x@git.example/a".into(),
            registry: None,
        };
        let npm = Record::Npm { registry: None };
        let locate = |path: &str, record: &Record| {
            let located = sources.locate(&id, &own.join(path), record);
            located.map(|it| serde_json::to_value(it.identity).unwrap())
        };
        for version in [version.to_owned(), format!("0123456789ab-{version}")] {
            let found = locate(&format!("{version}/checkout/b/c"), &git).unwrap();
            assert_eq!(found["remote"], "https://git.example/a");
            assert_eq!(found["pluginPath"], "b/c");
        }
        let found = locate(&format!("{version}/node_modules/@a/b"), &npm).unwrap();
        assert_eq!(
            (&found["packageName"], &found["pluginPath"]),
            (&"@a/b".into(), &".".into())
        );
        for (path, record) in [
            (format!("{version}/other"), &git),
            (format!("{version}/node_modules"), &npm),
            (format!("../{version}/checkout"), &git),
            ("checkout".into(), &git),
        ] {
            assert!(locate(&path, record).is_err(), "{path}");
        }
    }

    #[test]
    fn pages_show_what_an_update_changes() {
        let target = Target::Git { commit: "b".into() };
        let of = |remote: &str| {
            let from = Identity::Git {
                registry: None,
                remote: remote.into(),
                plugin_path: ".".into(),
            };
            links(&from, "a", &target)
        };
        for remote in [
            "git@github.com:me/it.git",
            "ssh://git@github.com/me/it",
            "https://github.com/me/it.git",
        ] {
            assert_eq!(of(remote), ["https://github.com/me/it/compare/a...b"]);
        }
        assert_eq!(
            of("https://gitlab.com/me/it"),
            ["https://gitlab.com/me/it/-/compare/a...b"]
        );
        assert!(of("https://git.example/me/it").is_empty());
    }
}
