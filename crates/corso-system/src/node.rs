//! Node, and our programs for it. They come with the daemon.

use std::path::{Path, PathBuf};

use crate::{files, launch};

/// The folder of one of our Node programs: with the daemon in its package, or in the source while the daemon is being
/// developed. `source` is the folder of the crate that it belongs to, and `None` in a release, which must not hold the
/// path of whoever built it.
pub fn helper(name: &str, source: Option<&str>) -> Option<PathBuf> {
    let packaged = files::own_folder()
        .ok()
        .and_then(|programs| packaged(&programs, name));
    packaged.or_else(|| Some(Path::new(source?).join(name)))
}

/// Beside the daemon. In an app for macOS only programs are there, and the rest is in `Resources`.
fn packaged(programs: &Path, name: &str) -> Option<PathBuf> {
    let beside = programs.join(name);
    if beside.is_dir() {
        return Some(beside);
    }
    let resources = programs
        .ends_with("Contents/MacOS")
        .then(|| programs.with_file_name("Resources").join(name))?;
    resources.is_dir().then_some(resources)
}

/// The Node that came with the daemon, or else the one that the user has.
pub fn program() -> PathBuf {
    let own = files::own_folder().ok().and_then(|programs| own(&programs));
    own.unwrap_or_else(|| "node".into())
}

fn own(programs: &Path) -> Option<PathBuf> {
    let beside = programs.join("node");
    launch::can_run(&beside).then_some(beside)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::files::TestFolder;

    const HELPER: &str = "helper";

    #[test]
    fn a_package_has_the_helper_beside_the_daemon_or_in_the_resources_of_an_app() {
        let folder = TestFolder::new();
        let plain = folder.0.join("lib");
        let app = folder.0.join("App.app/Contents/MacOS");
        let resources = folder.0.join("App.app/Contents/Resources").join(HELPER);
        // It is no app, so this folder is somebody else's.
        fs::create_dir_all(folder.0.join("Resources").join(HELPER)).unwrap();
        for programs in [&plain, &app] {
            fs::create_dir_all(programs).unwrap();
            assert_eq!(packaged(programs, HELPER), None);
        }

        fs::create_dir_all(&resources).unwrap();
        assert_eq!(packaged(&app, HELPER), Some(resources));
        assert_eq!(packaged(&plain, HELPER), None);
        for programs in [&plain, &app] {
            let beside = programs.join(HELPER);
            fs::create_dir(&beside).unwrap();
            assert_eq!(packaged(programs, HELPER), Some(beside));
        }
    }

    #[test]
    fn only_a_node_that_can_run_comes_before_the_one_of_the_user() {
        let folder = TestFolder::new();
        let node = folder.0.join("node");
        assert_eq!(own(&folder.0), None);
        fs::write(&node, "").unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(own(&folder.0), None);
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(own(&folder.0), Some(node));
    }
}
