//! Files that an agent puts into a page. Only those of its workspace, and only on this computer.

use std::fs::{canonicalize, metadata};
use std::path::{Path, PathBuf};

use corso_browser::{BrowserId, Failure};
use gpui::{Context, Task};
use serde_json::{Value, json};

use super::Done;
use crate::tabs::BrowserTabs;

/// Files, as an agent names them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    /// The folder of the workspace, if that is on this computer. No other files go to a page.
    pub root: Option<PathBuf>,
    /// Where the agent is. Without it, paths begin at the folder of the workspace.
    pub from: Option<PathBuf>,
    pub paths: Vec<PathBuf>,
}

impl Files {
    /// Where they really are, with all links followed. `None` if any of them is no file inside of the workspace.
    fn inside(&self, root: &Path) -> Option<Vec<String>> {
        let root = canonicalize(root).ok().filter(|root| root.is_dir())?;
        let inside = |path: &Path| {
            let path = canonicalize(path).ok()?;
            let below = path.strip_prefix(&root).ok()?;
            // Paseo takes such a name for the folder above.
            let is_above = below.as_os_str().as_encoded_bytes().starts_with(b"..");
            (!is_above).then_some(path)
        };
        let from = match &self.from {
            Some(from) => inside(from)?,
            None => root.clone(),
        };
        let file = |path: &PathBuf| {
            let path = inside(&from.join(path))?;
            let is_file = metadata(&path).is_ok_and(|file| file.is_file());
            path.into_os_string().into_string().ok().filter(|_| is_file)
        };
        self.paths.iter().map(file).collect()
    }
}

impl BrowserTabs {
    /// Puts files into a field for them. Gives where they really are.
    pub fn upload_for_agent(
        &mut self,
        id: &BrowserId,
        name: String,
        files: Files,
        cx: &mut Context<Self>,
    ) -> Task<Done<Vec<String>>> {
        self.for_agent(id, cx, async move |page, cx| {
            let Some(root) = files.root.clone() else {
                let says = "browser_upload is only supported for local workspaces.";
                return Err(Failure::unsupported(says));
            };
            let element = page.element(&name, cx)?;
            let find = json!({
                "expression": element.expression(), "objectGroup": "paseo-browser-automation",
                "returnByValue": false,
            });
            let found = page.call("Runtime.evaluate", find, cx).await?;
            let object = found.pointer("/result/objectId").and_then(Value::as_str);
            let Some(object) = object else {
                return Err(Failure::stale(&name));
            };
            let told = json!({ "objectId": object });
            let told = page.call("DOM.describeNode", told, cx).await?;
            let node = told.pointer("/node/backendNodeId").and_then(Value::as_i64);
            let Some(node) = node.filter(|node| *node > 0) else {
                return Err(Failure::stale(&name));
            };
            let executor = cx.background_executor().clone();
            let files = executor.spawn(async move { files.inside(&root) }).await;
            let files = files.ok_or_else(|| {
                Failure::unsupported(
                    "browser_upload only accepts files inside the agent workspace.",
                )
            })?;
            let give = json!({ "backendNodeId": node, "files": files });
            page.call("DOM.setFileInputFiles", give, cx).await?;
            Ok(files)
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs::{create_dir_all, remove_dir_all, write};
    use std::os::unix::fs::symlink;

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        /// A workspace with files, and one beside it.
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("corso-{name}-{}", std::process::id()));
            for part in ["own/inner", "own-other"] {
                create_dir_all(folder.join(part)).unwrap();
            }
            for file in [
                "own/a.txt",
                "own/..a.txt",
                "own/inner/b.txt",
                "own-other/c.txt",
            ] {
                write(folder.join(file), "").unwrap();
            }
            symlink(folder.join("own-other/c.txt"), folder.join("own/away")).unwrap();
            symlink(folder.join("own/a.txt"), folder.join("own/near")).unwrap();
            symlink(folder.join("own"), folder.join("link")).unwrap();
            Self(canonicalize(folder).unwrap())
        }

        fn at(&self, path: &str) -> PathBuf {
            self.0.join(path)
        }

        fn inside(&self, from: Option<&str>, path: impl Into<PathBuf>) -> Option<PathBuf> {
            let files = Files {
                root: None,
                from: from.map(|from| self.at(from)),
                paths: vec![path.into()],
            };
            let all = files.inside(&self.at("link"));
            all.map(|mut all| all.remove(0).into())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_files_of_the_workspace_go_to_a_page() {
        let own = Folder::new("upload");
        let (first, second) = (Some(own.at("own/a.txt")), Some(own.at("own/inner/b.txt")));
        assert_eq!(own.inside(None, "a.txt"), first);
        assert_eq!(own.inside(None, own.at("own/a.txt")), first);
        assert_eq!(own.inside(None, "near"), first);
        assert_eq!(own.inside(Some("own/inner"), "b.txt"), second);
        assert_eq!(own.inside(Some("own/inner"), "../a.txt"), first);
        let beside = own.at("own-other/c.txt");
        for path in ["../own-other/c.txt", "away", "inner", "none.txt", "..a.txt"] {
            assert_eq!(own.inside(None, path), None, "{path}");
        }
        assert_eq!(own.inside(None, beside), None);
        assert_eq!(own.inside(None, "/etc/passwd"), None);
    }

    #[test]
    fn an_agent_that_is_elsewhere_gives_no_files() {
        let own = Folder::new("upload-elsewhere");
        let file = own.at("own/a.txt");
        assert_eq!(own.inside(Some("own-other"), &file), None);
        assert_eq!(own.inside(Some("none"), &file), None);
    }

    #[test]
    fn one_wrong_file_is_enough() {
        let own = Folder::new("upload-both");
        let files = Files {
            root: None,
            from: None,
            paths: vec!["a.txt".into(), "away".into()],
        };
        assert_eq!(files.inside(&own.at("own")), None);
        assert_eq!(files.inside(&own.at("none")), None);
    }
}
