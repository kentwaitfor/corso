//! Repositories that the daemon keeps a copy of for itself, such as those of plugins. Nobody works in these copies.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use percent_encoding::percent_decode_str;
use url::Url;

use super::command::{Call, Failure};

const LIMIT: Duration = Duration::from_secs(120);
/// Git gets this address if the right one has a password in it, so that nobody sees that in the list of processes.
const STAND_IN: &str = "https://paseo.invalid/plugin.git";

/// Why there is no such copy or commit, in Git's or Paseo's words, and without the password of an address.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct NoSource(String);

impl From<Failure> for NoSource {
    fn from(failure: Failure) -> Self {
        Self(failure.to_string())
    }
}

/// A repository on another machine or in another folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    address: String,
    /// `None` for an address like `git@host:path`.
    url: Option<Url>,
}

/// A whole hash, as Git prints it.
pub fn is_commit(text: &str) -> bool {
    let is_hash = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    (40..=64).contains(&text.len()) && text.bytes().all(is_hash)
}

fn no_option(revision: &str) -> Result<(), NoSource> {
    match revision.starts_with('-') {
        true => Err(NoSource("Plugin Git ref cannot start with '-'".into())),
        false => Ok(()),
    }
}

impl Remote {
    pub fn new(address: &str) -> Result<Self, NoSource> {
        let schemes = ["http://", "https://", "ssh://", "git://", "file://"];
        let is_url = schemes.iter().any(|scheme| address.starts_with(scheme));
        let url = is_url.then(|| Url::parse(address)).transpose();
        Ok(Self {
            address: address.into(),
            url: url.map_err(|_| NoSource("Invalid URL".into()))?,
        })
    }

    /// With the password, if it has one.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Without a name and a password.
    pub fn shown(&self) -> String {
        let Some(mut url) = self.url.clone() else {
            return self.address.clone();
        };
        // This only fails for addresses that cannot have them.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.into()
    }

    /// The address for Git's arguments, and what tells Git the right one.
    fn hidden(&self) -> (String, Vec<(&'static str, OsString)>) {
        if self.shown() == self.address {
            return (self.address.clone(), vec![]);
        }
        let key = format!("url.{}.insteadOf", self.address);
        let variables = vec![
            ("GIT_CONFIG_COUNT", "1".into()),
            ("GIT_CONFIG_KEY_0", key.into()),
            ("GIT_CONFIG_VALUE_0", STAND_IN.into()),
        ];
        (STAND_IN.into(), variables)
    }

    /// Runs a command that talks to the repository.
    async fn ask(&self, folder: &Path, args: &[&str]) -> Result<String, NoSource> {
        let folder = folder.to_string_lossy();
        let call = Call::new(&folder, args).changes_within(LIMIT);
        let printed = call.variables(self.hidden().1).run().await;
        printed
            .map(|printed| printed.text())
            .map_err(|failure| self.redact(&failure.to_string()))
    }

    fn redact(&self, text: &str) -> NoSource {
        let mut text = text.replace(&self.address, &self.shown());
        let secrets = self.url.iter();
        for secret in secrets.flat_map(|url| [url.username(), url.password().unwrap_or_default()]) {
            for form in [
                secret.into(),
                percent_decode_str(secret).decode_utf8_lossy(),
            ] {
                if !form.is_empty() {
                    text = text.replace(&*form, "[redacted]");
                }
            }
        }
        NoSource(text)
    }

    /// Copies all commits, but no files yet. Those of old commits are not needed, and there can be many.
    pub async fn copy(&self, to: &Path) -> Result<(), NoSource> {
        let (address, target) = (self.hidden().0, to.to_string_lossy());
        let args = ["clone", "--no-checkout", "--filter=blob:none", "--"];
        let args = [&args[..], &[&address, &target]].concat();
        let above = to.parent().unwrap_or(to);
        self.ask(above, &args).await.map(drop)
    }

    /// Puts the files of this commit into a copy.
    pub async fn check_out(&self, copy: &Path, commit: &str) -> Result<(), NoSource> {
        self.ask(copy, &["checkout", "--detach", commit]).await?;
        let modules = ["submodule", "update", "--init", "--recursive"];
        self.ask(copy, &modules).await.map(drop)
    }

    /// The commit that a branch, a tag or another revision means there now, or the newest one of the usual branch.
    /// `spare` is a folder that does not exist yet, and is gone afterwards.
    pub async fn latest(&self, revision: Option<&str>, spare: &Path) -> Result<String, NoSource> {
        let names = match revision {
            None => vec!["HEAD".into()],
            Some(revision) if is_commit(revision) => return Ok(revision.into()),
            Some(revision) => {
                no_option(revision)?;
                vec![
                    format!("refs/heads/{revision}"),
                    format!("refs/tags/{revision}^{{}}"),
                    format!("refs/tags/{revision}"),
                    revision.into(),
                ]
            }
        };
        let address = self.hidden().0;
        let mut args = vec!["ls-remote", "--symref", "--", &address];
        args.extend(names.iter().map(String::as_str));
        let listed = self.ask(Path::new("/"), &args).await?;
        let commits: Vec<_> = listed
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter(|(commit, _)| is_commit(commit))
            .collect();
        let named = |name: &String| commits.iter().find(|(_, its)| its == name);
        if let Some((commit, _)) = names.iter().find_map(named) {
            return Ok((*commit).to_owned());
        }
        if revision.is_none() {
            return Err(NoSource("Cannot resolve Git default HEAD".into()));
        }
        // The other side does not list a short hash or something like `main~1`.
        let found = async {
            let made = tokio::fs::create_dir_all(spare).await;
            made.map_err(|error| NoSource(error.to_string()))?;
            let copy = spare.join("checkout");
            self.copy(&copy).await?;
            let commit = requested(&copy, revision).await;
            commit.map_err(|error| self.redact(&error.0))
        };
        let found = found.await;
        let _ = tokio::fs::remove_dir_all(spare).await;
        found
    }
}

/// The commit that somebody means in a new copy: a branch of the other side, a tag, or something else that Git
/// understands. Without a revision it is the usual branch.
pub async fn requested(copy: &Path, revision: Option<&str>) -> Result<String, NoSource> {
    let Some(revision) = revision else {
        return commit_of(copy, "refs/remotes/origin/HEAD^{commit}").await;
    };
    no_option(revision)?;
    let folder = copy.to_string_lossy();
    for name in [
        format!("refs/remotes/origin/{revision}"),
        format!("refs/tags/{revision}"),
    ] {
        let show = Call::new(&folder, &["show-ref", "--verify", "--quiet", &name]);
        if show.run().await.is_ok() {
            return commit_of(copy, &format!("{name}^{{commit}}")).await;
        }
    }
    commit_of(copy, &format!("{revision}^{{commit}}")).await
}

/// Without this, Git would ask the other side for commits that a copy lacks.
const LOCAL: [(&str, &str); 1] = [("GIT_NO_LAZY_FETCH", "1")];

fn local<'a>(folder: &'a str, args: &[&str]) -> Call<'a> {
    let variables = LOCAL.into_iter().map(|(name, value)| (name, value.into()));
    Call::new(folder, args).variables(variables)
}

/// The commit with this name in a copy.
pub async fn commit_of(copy: &Path, name: &str) -> Result<String, NoSource> {
    let folder = copy.to_string_lossy();
    let printed = local(&folder, &["rev-parse", "--verify", name]).run();
    Ok(printed.await?.text().trim().to_owned())
}

/// Whether a commit is among those before another one. It is not if the copy does not know it.
pub async fn is_before(copy: &Path, old: &str, new: &str) -> Result<bool, NoSource> {
    let folder = copy.to_string_lossy();
    let args = ["merge-base", "--is-ancestor", "--", old, new];
    match local(&folder, &args).run().await {
        Ok(_) => Ok(true),
        Err(Failure::Refused { code, .. }) if code == "1" || code == "128" => Ok(false),
        Err(failure) => Err(failure.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_sees_the_password_of_an_address() {
        let remote = Remote::new("https://me:p%40ss@git.example/a.git").unwrap();
        assert_eq!(remote.shown(), "https://git.example/a.git");
        let (address, variables) = remote.hidden();
        assert_eq!(address, STAND_IN);
        assert_eq!(variables.len(), 3);
        let said = "no https://me:p%40ss@git.example/a.git, p@ss or p%40ss";
        let NoSource(said) = remote.redact(said);
        assert_eq!(
            said,
            "no https://git.example/a.git, [redacted] or [redacted]"
        );
    }

    #[test]
    fn an_address_without_a_password_stays() {
        for address in [
            "https://git.example/a.git",
            "git@git.example:a",
            "file:///a/b",
        ] {
            let remote = Remote::new(address).unwrap();
            assert_eq!(remote.shown(), address);
            assert_eq!(remote.hidden(), (address.into(), vec![]));
        }
        assert!(Remote::new("https://").is_err());
    }
}
