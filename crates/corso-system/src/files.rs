//! Files only the user can read, replaced in one step so that a crash never leaves half of one.

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub fn private_folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

/// Makes the file if it is not there, and closes it to others if it is.
pub fn private_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))
}

/// The text of a file, or `None` if there is no such file.
pub fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn write_private(path: &Path, content: impl AsRef<[u8]>) -> io::Result<()> {
    // Renaming onto a link would replace the link, so write to the file it points at.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let draft = target.with_file_name(format!(".{name}.{}", uuid::Uuid::new_v4()));
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&draft)?;
        file.write_all(content.as_ref())?;
        file.sync_all()?;
        fs::rename(&draft, &target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&draft);
    }
    written
}

/// Whether two paths lead to the same folder.
pub fn same_folder(a: &str, b: &str) -> bool {
    let real = |path: &str| fs::canonicalize(path).unwrap_or_else(|_| path.into());
    a == b || real(a) == real(b)
}

/// A path with every link followed, or the path itself if it is gone.
pub fn real_path(path: &str) -> String {
    let real = fs::canonicalize(path);
    real.map_or_else(|_| path.into(), |real| real.to_string_lossy().into_owned())
}

/// Where a path leads with every link followed, also if its last parts do not exist yet. `None` if that is not
/// certain, as with a folder that nobody may look into or a link to nowhere.
pub fn certain_path(path: &Path) -> Option<PathBuf> {
    match fs::canonicalize(path) {
        Ok(real) => Some(real),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // A link that is there leads to something that is gone.
            let is_gone = fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
            let name = path.file_name().filter(|_| is_gone)?;
            Some(certain_path(path.parent()?)?.join(name))
        }
        Err(_) => None,
    }
}

/// Whether two paths are the same entry on disk, such as two spellings that differ in case.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let entry = |path| fs::symlink_metadata(path).map(|found| (found.dev(), found.ino()));
    a == b || matches!((entry(a), entry(b)), (Ok(a), Ok(b)) if a == b)
}

/// The folder with this program, where the files that came with it are. If a link in another folder
/// started it, macOS names the link, so this follows it.
pub fn own_folder() -> io::Result<PathBuf> {
    real_folder(&std::env::current_exe()?)
}

fn real_folder(program: &Path) -> io::Result<PathBuf> {
    let mut path = fs::canonicalize(program)?;
    path.pop();
    Ok(path)
}

/// A folder that is deleted at the end of a test.
#[cfg(any(test, feature = "test-helpers"))]
pub struct TestFolder(pub PathBuf);

#[cfg(any(test, feature = "test-helpers"))]
impl TestFolder {
    /// Puts a shell script in the place of a program and returns its path.
    ///
    /// Another program writes it. If this one did, a test beside it could start something at that moment, which
    /// would hold the file open as well, and Linux runs no file that somebody can write.
    pub fn program(&self, name: &str, text: &str) -> PathBuf {
        use crate::starting::Start;

        let path = self.0.join(name);
        let written = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$1" > "$0" && chmod 755 "$0""#,
            ])
            .arg(&path)
            .arg(text)
            .start()
            .and_then(|mut shell| shell.wait());
        assert!(written.unwrap().success());
        path
    }

    pub fn new() -> Self {
        Self::below(&std::env::temp_dir())
    }

    /// For sockets: the path of one has to be short, and that of the temporary folder of macOS is not.
    pub fn short() -> Self {
        Self::below(std::path::Path::new("/tmp"))
    }

    fn below(parent: &std::path::Path) -> Self {
        let name = format!("paseo-test-{}", uuid::Uuid::new_v4());
        let path = parent.join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

#[cfg(any(test, feature = "test-helpers"))]
impl Default for TestFolder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, feature = "test-helpers"))]
impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_link_to_a_program_leads_to_the_folder_with_its_files() {
        let folder = TestFolder::new();
        let root = fs::canonicalize(&folder.0).unwrap();
        let (installed, links) = (root.join("installed"), root.join("links"));
        for folder in [&installed, &links] {
            fs::create_dir(folder).unwrap();
        }
        let program = installed.join("corso-daemon");
        fs::write(&program, "").unwrap();
        let (link, second) = (links.join("corso-daemon"), links.join("paseo"));
        symlink("../installed/corso-daemon", &link).unwrap();
        symlink(&link, &second).unwrap();
        for started in [&program, &link, &second] {
            assert_eq!(real_folder(started).unwrap(), installed);
        }
        assert!(real_folder(&links.join("nothing")).is_err());
    }
}
