//! Where somebody else may put a worktree.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, absolute};

/// Where a plugin wants to have a new worktree, without links in it. Nothing may be there, and the folder must not
/// be one that the user would miss.
pub fn destination(asked: &str, repository: &str, home: Option<&Path>) -> Result<String, String> {
    let path = place(asked, repository, home)?;
    if is_there(Path::new(&path))? || is_there(Path::new(asked))? {
        return Err(format!(
            "The returned path already exists: {path}. Paseo creates the returned path."
        ));
    }
    Ok(path)
}

/// The same for a worktree that is there already.
pub(super) fn place(asked: &str, repository: &str, home: Option<&Path>) -> Result<String, String> {
    let asked = Path::new(asked);
    if !asked.is_absolute() {
        let asked = asked.display();
        return Err(format!(
            "The returned path is relative: {asked}. Use an absolute path."
        ));
    }
    let plain = without_dots(asked);
    let path = real(&plain)?;
    let is_real = |other: &Path| other.canonicalize().unwrap_or_else(|_| other.to_owned());
    let repository = is_real(Path::new(repository));
    let refuse = |what: &str| Err(format!("{what} cannot be a worktree destination"));
    if path.parent().is_none() {
        return refuse("The filesystem root");
    }
    if home.is_some_and(|home| is_real(home) == path) {
        return refuse("The user's home directory");
    }
    if path == repository {
        return refuse("The repository root");
    }
    let shown = path.display();
    let git = OsStr::new(".git");
    if [&path, &plain]
        .iter()
        .any(|path| path.iter().any(|part| part == git))
    {
        return Err(format!(
            "The returned path is inside a .git directory: {shown}"
        ));
    }
    if repository.starts_with(&path) {
        return Err(format!(
            "The returned path is an ancestor of the repository: {shown}"
        ));
    }
    let path = path.into_os_string().into_string();
    path.map_err(|path| format!("The returned path is not text: {}", path.display()))
}

/// Also true for a link that leads nowhere.
fn is_there(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

/// As in JavaScript, `..` goes up in the text, whatever the folders are.
fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in absolute(path)
        .unwrap_or_else(|_| path.to_owned())
        .components()
    {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            _ => plain.push(part),
        }
    }
    plain
}

/// The real path of the closest folder that is there, with the rest behind it.
fn real(path: &Path) -> Result<PathBuf, String> {
    for above in path.ancestors() {
        if is_there(above)? {
            let real = above.canonicalize().unwrap_or_else(|_| above.to_owned());
            let rest = path.strip_prefix(above).unwrap_or(Path::new(""));
            // Joining nothing would add a slash.
            return Ok(match rest.as_os_str().is_empty() {
                true => real,
                false => real.join(rest),
            });
        }
    }
    Ok(path.to_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use corso_system::files::TestFolder;

    use super::*;

    #[test]
    fn a_worktree_goes_only_where_nothing_is() {
        let folder = TestFolder::new();
        let base = folder.0.canonicalize().unwrap();
        let at = |name: &str| base.join(name).to_str().unwrap().to_owned();
        fs::create_dir_all(base.join("home/repo/.git")).unwrap();
        symlink(base.join("home/repo/.git"), base.join("link")).unwrap();
        symlink(base.join("nowhere"), base.join("dead")).unwrap();
        let repository = at("home/repo");
        let home = base.join("home");
        let check = |asked: &str| destination(asked, &repository, Some(&home));
        assert_eq!(check(&at("new/one")), Ok(at("new/one")));
        assert_eq!(check(&at("new/../two")), Ok(at("two")));
        assert_eq!(
            check(&at("home/repo/trees/one")),
            Ok(at("home/repo/trees/one"))
        );
        let refusals = [
            ("one".to_owned(), "is relative: one. Use an absolute path."),
            ("/".to_owned(), "The filesystem root"),
            (at("home"), "home directory"),
            (at("home/repo"), "The repository root"),
            (at("home/repo/.git/one"), "inside a .git directory"),
            (at("link/one"), "inside a .git directory"),
            (
                base.to_str().unwrap().to_owned(),
                "an ancestor of the repository",
            ),
            (at("dead"), "already exists"),
        ];
        for (asked, why) in refusals {
            let refused = check(&asked).unwrap_err();
            assert!(refused.contains(why), "{asked}: {refused}");
        }
        assert_eq!(
            place(&at("home/repo/trees"), &repository, Some(&home)),
            Ok(at("home/repo/trees"))
        );
    }
}
