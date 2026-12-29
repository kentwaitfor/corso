//! Plugins from npm. The user's own `npm` gets them, with the settings that the user has for it.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use corso_system::launch::{self, Launch};
use corso_system::starting::output_of;
use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::timeout;
use url::Url;

use super::versions::Version;
use crate::service::{NotDone, not_done};

const LIMIT: Duration = Duration::from_secs(120);
/// How much `npm` may print, in bytes.
const LONGEST: usize = 1024 * 1024;

/// One version of a package, as npm knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub version: String,
    /// Where it was downloaded from.
    pub resolved: String,
    pub integrity: String,
}

impl Artifact {
    /// Another server can have the same package at another address, so only the content counts.
    pub fn is_same(&self, other: &Self) -> bool {
        (&self.version, &self.integrity) == (&other.version, &other.integrity)
    }
}

/// A package as the user wrote it, such as `npm:@me/plugin@^1.2.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Package<'a> {
    name: &'a str,
    /// A version, a tag or a range.
    wanted: Option<&'a str>,
}

impl<'a> Package<'a> {
    /// `text` has no `npm:` in front.
    fn parse(text: &'a str) -> Option<Self> {
        let is_name = |name: &str| {
            let is_small = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            let is_fine = |byte: u8| is_small(byte) || b"._-".contains(&byte);
            name.bytes().next().is_some_and(is_small) && name.bytes().all(is_fine)
        };
        let (scope, rest) = match text.strip_prefix('@') {
            Some(text) => text
                .split_once('/')
                .map(|(scope, rest)| (Some(scope), rest))?,
            None => (None, text),
        };
        let (own, wanted) = match rest.split_once('@') {
            Some((own, wanted)) => (own, Some(wanted)),
            None => (rest, None),
        };
        let is_wanted =
            |wanted: &str| !wanted.is_empty() && !wanted.contains([':', '@', '/', '\\']);
        let is_package = scope.is_none_or(is_name) && is_name(own) && wanted.is_none_or(is_wanted);
        let name = &text[..text.len() - wanted.map_or(0, |wanted| wanted.len() + 1)];
        is_package.then_some(Self { name, wanted })
    }

    fn read(source: &'a str) -> Result<Self, NotDone> {
        let package = Self::parse(source.strip_prefix("npm:").unwrap_or(source));
        let package = package.ok_or_else(|| {
            NotDone(format!(
                "Invalid npm plugin source: {source}. Use npm:package or npm:@scope/package@version, tag, or range."
            ))
        })?;
        if package
            .wanted
            .is_some_and(|wanted| wanted.trim() != wanted || wanted.is_empty())
        {
            let why = "An npm version, tag, or range must be non-empty without surrounding spaces";
            return Err(NotDone(why.into()));
        }
        Ok(package)
    }
}

pub fn is_npm(source: &str) -> bool {
    source.starts_with("npm:") || Package::parse(source).is_some()
}

/// Installs a package into an empty folder, without running any program of it. Gives its name.
pub async fn install(
    source: &str,
    folder: &Path,
    reviewed: Option<&Artifact>,
) -> Result<String, NotDone> {
    let Package { name, wanted } = Package::read(source)?;
    let own = json!({
        "name": "paseo-plugin-installation",
        "version": "1.0.0",
        "private": true,
        "dependencies": { name: wanted.unwrap_or("latest") },
    });
    let file = folder.join("package.json");
    tokio::fs::write(file, own.to_string())
        .await
        .map_err(not_done)?;
    let install = [
        "install",
        "--ignore-scripts",
        "--legacy-peer-deps",
        "--no-audit",
        "--no-fund",
        "--package-lock=true",
        "--lockfile-version=3",
        "--omit-lockfile-registry-resolved=false",
        "--include=prod",
        "--omit=dev",
        "--global=false",
        "--workspaces=false",
    ];
    npm(&install, folder).await?;
    let installed = installed(folder, name).await?;
    if reviewed.is_some_and(|reviewed| !reviewed.is_same(&installed)) {
        let why = format!("npm artifact changed since review for {name}");
        return Err(NotDone(why));
    }
    Ok(name.into())
}

async fn read_file<T: DeserializeOwned>(path: &Path) -> Result<T, NotDone> {
    let text = tokio::fs::read(path).await.map_err(not_done)?;
    serde_json::from_slice(&text).map_err(not_done)
}

/// What is installed in a folder of ours.
pub async fn installed(folder: &Path, name: &str) -> Result<Artifact, NotDone> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Lock {
        lockfile_version: f64,
        packages: IndexMap<String, Locked>,
    }
    #[derive(Deserialize)]
    struct Locked {
        version: Option<String>,
        resolved: Option<String>,
        integrity: Option<String>,
    }
    #[derive(Deserialize)]
    struct Own {
        name: String,
        version: String,
    }
    #[derive(Deserialize)]
    struct Ours {
        dependencies: IndexMap<String, String>,
    }
    let filled = |text: Option<String>| text.filter(|text| !text.is_empty());
    let mut lock: Lock = read_file(&folder.join("package-lock.json")).await?;
    let locked = lock.packages.swap_remove(&format!("node_modules/{name}"));
    let artifact = locked
        .filter(|_| lock.lockfile_version >= 2.0)
        .and_then(|it| {
            Some(Artifact {
                version: filled(it.version)?,
                resolved: filled(it.resolved)?,
                integrity: filled(it.integrity)?,
            })
        });
    let artifact = artifact.ok_or_else(|| NotDone(format!("Missing npm artifact for {name}")))?;
    let own = folder.join("node_modules").join(name).join("package.json");
    let own: Own = read_file(&own).await?;
    let ours: Ours = read_file(&folder.join("package.json")).await?;
    let is_only_one = ours.dependencies.len() == 1 && ours.dependencies.contains_key(name);
    if !is_only_one || own.name != name || own.version != artifact.version {
        return Err(NotDone(format!(
            "Installed npm package does not match its acquisition artifacts: {name}"
        )));
    }
    Ok(artifact)
}

/// The newest version of a package that fits `wanted`.
pub async fn newest(name: &str, wanted: &str, folder: &Path) -> Result<Artifact, NotDone> {
    #[derive(Deserialize)]
    struct Shown {
        version: String,
        dist: Files,
    }
    #[derive(Deserialize)]
    struct Files {
        tarball: String,
        integrity: String,
    }
    let package = format!("{name}@{wanted}");
    Package::read(&format!("npm:{package}"))?;
    let printed = npm(&["view", &package, "version", "dist", "--json"], folder).await?;
    let printed: Value = serde_json::from_slice(&printed).map_err(not_done)?;
    // With a range it is a list.
    let all = match printed {
        Value::Array(all) => all,
        one => vec![one],
    };
    let mut newest: Option<(Version, Artifact)> = None;
    for shown in all {
        let shown: Shown = serde_json::from_value(shown).map_err(not_done)?;
        Url::parse(&shown.dist.tarball).map_err(not_done)?;
        let version = Version::read(&shown.version).map_err(NotDone)?;
        if newest.as_ref().is_none_or(|(before, _)| version > *before) {
            let artifact = Artifact {
                version: shown.version,
                resolved: shown.dist.tarball,
                integrity: shown.dist.integrity,
            };
            newest = Some((version, artifact));
        }
    }
    let newest = newest.map(|(_, artifact)| artifact);
    newest.ok_or_else(|| NotDone(format!("No npm version matches {package}")))
}

async fn npm(args: &[&str], folder: &Path) -> Result<Vec<u8>, NotDone> {
    let program = Launch::new("npm", None, Default::default()).find();
    let program = program.ok_or_else(|| {
        NotDone(
            "npm is required on the daemon host to acquire or check npm plugins. Install Node.js with npm and make npm available on the daemon's PATH."
                .into(),
        )
    })?;
    let mut command = launch::command(&program);
    command.args(args).current_dir(folder);
    command.stdin(Stdio::null()).kill_on_drop(true);
    let failed = |said: &str| {
        let (program, args) = (program.display(), args.join(" "));
        NotDone(format!("Command failed: {program} {args}\n{said}"))
    };
    let output = timeout(LIMIT, output_of(&mut command)).await;
    let output = output.map_err(|_| failed(""))?.map_err(not_done)?;
    if !output.status.success() {
        return Err(failed(&String::from_utf8_lossy(&output.stderr)));
    }
    if output.stdout.len() > LONGEST {
        return Err(NotDone("stdout maxBuffer length exceeded".into()));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_read_as_paseo_reads_them() {
        for (text, name, wanted) in [
            ("review", "review", None),
            ("review@^1.2.0", "review", Some("^1.2.0")),
            ("@team/review", "@team/review", None),
            ("@team/review@next", "@team/review", Some("next")),
        ] {
            assert_eq!(
                Package::parse(text),
                Some(Package { name, wanted }),
                "{text}"
            );
        }
        for text in [
            "", "Review", "a/b", "@a", "@/a", "a@", "a@b@c", "a@file:b", "-a",
        ] {
            assert_eq!(Package::parse(text), None, "{text}");
        }
        assert!(Package::read("npm:a@ 1").is_err());
        assert!(is_npm("npm:Wrong") && !is_npm("owner/repo"));
    }
}
