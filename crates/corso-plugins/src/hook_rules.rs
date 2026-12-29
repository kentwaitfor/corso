//! What plugins may change of the things that they are asked about, and what the daemon says otherwise. The texts are
//! Paseo's. Its Node program looks at the forms of the values before they come here.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, absolute};

use serde_json::Value;

/// What may not change, and what the daemon says then.
struct Fixed {
    hook: &'static str,
    fields: &'static [&'static str],
    why: &'static str,
}

const FIXED: [Fixed; 5] = [
    Fixed {
        hook: "worktree.create.before",
        fields: &["/repoRoot", "/sourceCheckout"],
        why: "worktree.create.before hooks cannot change repoRoot or sourceCheckout",
    },
    Fixed {
        hook: "agent.create.before",
        fields: &["/config/cwd"],
        why: "agent.create.before hooks cannot change the workspace directory",
    },
    Fixed {
        hook: "agent.open.before",
        fields: &[
            "/agentId",
            "/workspaceId",
            "/provider",
            "/cwd",
            "/reason",
            "/purpose",
            "/title",
            "/background",
            "/labels",
            "/metadata",
            "/capabilities",
        ],
        why: "agent.open.before hooks can only change env, tools, mcpServers, appendSystemPrompt, and wrap",
    },
    Fixed {
        hook: "terminal.create.before",
        fields: &[
            "/workspaceId",
            "/cwd",
            "/source",
            "/name",
            "/command",
            "/args",
            "/input",
        ],
        why: "terminal.create.before hooks can only change env and wrap",
    },
    Fixed {
        hook: "command.run.before",
        fields: &["/workspaceId", "/cwd", "/purpose", "/command"],
        why: "command.run.before hooks can only change env and wrap",
    },
];

/// Fields that a plugin may leave out if it does not change them.
const KEPT: [(&str, &str); 10] = [
    ("agent.create.before", "metadata"),
    ("agent.create.before", "workspaceId"),
    ("agent.open.before", "background"),
    ("agent.open.before", "metadata"),
    ("agent.open.before", "capabilities"),
    ("agent.open.before", "appendSystemPrompt"),
    ("agent.open.before", "wrap"),
    ("workspace.create.before", "metadata"),
    ("terminal.create.before", "wrap"),
    ("command.run.before", "wrap"),
];

/// What the next plugin gets after one answered with `after`.
pub fn accept(hook: &str, before: &Value, mut after: Value) -> Result<Value, String> {
    if !after.is_object() {
        return Err(format!("{hook} returned an invalid result"));
    }
    for (_, field) in KEPT.iter().filter(|(of, _)| *of == hook) {
        let is_there = after.get(field).is_some_and(|value| !value.is_null());
        if let (false, Some(kept)) = (is_there, before.get(field)) {
            after[*field] = kept.clone();
        }
    }
    // Single ones of these may be missing too.
    if let ("agent.open.before", Some(kept)) = (hook, before["capabilities"].as_object())
        && let Some(abilities) = after["capabilities"].as_object_mut()
    {
        for (name, ability) in kept {
            abilities.entry(&**name).or_insert_with(|| ability.clone());
        }
    }
    let fixed = FIXED.iter().find(|fixed| fixed.hook == hook);
    if let Some(Fixed { fields, why, .. }) = fixed
        && fields
            .iter()
            .any(|at| before.pointer(at) != after.pointer(at))
    {
        return Err((*why).to_owned());
    }
    let is_other = |field| before.get(field).is_some() && before.get(field) != after.get(field);
    match hook {
        "agent.create.before" if is_other("workspaceId") => {
            return Err(format!("{hook} hooks cannot change the workspace"));
        }
        // Two sandboxes must not replace each other.
        "agent.open.before" | "terminal.create.before" | "command.run.before"
            if is_other("wrap") =>
        {
            return Err(format!(
                "{hook} hooks cannot change a wrap an earlier hook selected"
            ));
        }
        "worktree.create.before" => keep_start(before, &mut after)?,
        _ => {}
    }
    Ok(after)
}

/// Where a branch on top of a pull request starts is not for plugins to say.
fn keep_start(before: &Value, after: &mut Value) -> Result<(), String> {
    const NAME: &str = "startPoint";
    if after["kind"] != "branch-off" {
        return Ok(());
    }
    match (before.get(NAME), after.get(NAME)) {
        (Some(kept), None) => after[NAME] = kept.clone(),
        (was, is) if was != is => {
            return Err("worktree.create.before hooks cannot change startPoint".to_owned());
        }
        _ => {}
    }
    Ok(())
}

/// Where a plugin wants to have a new worktree, without links in it. Nothing may be there, and the folder must not
/// be one that the user would miss.
pub fn worktree_path(asked: &str, repository: &str, home: Option<&Path>) -> Result<String, String> {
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
    if is_there(&path)? || is_there(asked)? {
        return Err(format!(
            "The returned path already exists: {shown}. Paseo creates the returned path."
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
    use serde_json::json;

    use super::*;

    #[test]
    fn plugins_can_change_only_some_things() {
        let command = json!({
            "workspaceId": "w", "cwd": "/a", "purpose": "setup", "command": "make", "env": {},
        });
        let with = |change: &Value, on: &Value| {
            let mut on = on.clone();
            for (name, value) in change.as_object().unwrap() {
                on[name] = value.clone();
            }
            on
        };
        let hook = "command.run.before";
        let wrapped = with(&json!({ "wrap": ["/box"], "env": { "A": "1" } }), &command);
        assert_eq!(accept(hook, &command, wrapped.clone()), Ok(wrapped.clone()));
        let without = with(&json!({ "env": { "A": "1" } }), &command);
        assert_eq!(accept(hook, &wrapped, without), Ok(wrapped.clone()));
        let refusals = [
            (
                &command,
                json!({ "command": "rm" }),
                "can only change env and wrap",
            ),
            (
                &wrapped,
                json!({ "wrap": ["/bag"] }),
                "cannot change a wrap an earlier hook selected",
            ),
        ];
        for (before, change, why) in refusals {
            let refused = accept(hook, before, with(&change, before)).unwrap_err();
            assert_eq!(refused, format!("{hook} hooks {why}"));
        }

        let hook = "agent.open.before";
        let opens = json!({
            "agentId": "a", "title": null, "background": true, "metadata": { "a": 1 },
            "capabilities": { "tools": true, "disabledTools": ["x"] },
            "appendSystemPrompt": ["One"], "env": {}, "tools": [], "mcpServers": {},
        });
        let short = json!({
            "agentId": "a", "title": null, "capabilities": { "tools": true },
            "env": { "A": "1" }, "tools": [], "mcpServers": {},
        });
        let expected = with(&json!({ "env": { "A": "1" } }), &opens);
        assert_eq!(accept(hook, &opens, short), Ok(expected));
        for change in [
            json!({ "title": "New" }),
            json!({ "capabilities": { "tools": false } }),
        ] {
            let refused = accept(hook, &opens, with(&change, &opens)).unwrap_err();
            assert!(refused.contains("can only change env, tools"), "{refused}");
        }

        let hook = "agent.create.before";
        let agent = json!({
            "config": { "provider": "claude", "cwd": "/a" }, "metadata": { "a": 1 }, "workspaceId": null,
        });
        let short = json!({ "config": { "provider": "codex", "cwd": "/a" } });
        let kept = accept(hook, &agent, short).unwrap();
        assert_eq!(kept["metadata"], agent["metadata"]);
        assert_eq!(kept["config"]["provider"], "codex");
        let cleared = with(&json!({ "metadata": {} }), &agent);
        assert_eq!(accept(hook, &agent, cleared.clone()), Ok(cleared));
        let refusals = [
            (json!({ "config": { "cwd": "/b" } }), "directory"),
            (json!({ "workspaceId": "w" }), "workspace"),
        ];
        for (change, end) in refusals {
            let refused = accept(hook, &agent, with(&change, &agent)).unwrap_err();
            assert!(refused.ends_with(end), "{refused}");
        }

        let hook = "worktree.create.before";
        let worktree = json!({
            "repoRoot": "/r", "sourceCheckout": "/r", "kind": "branch-off", "startPoint": "here",
        });
        let short = json!({ "repoRoot": "/r", "sourceCheckout": "/r", "kind": "branch-off" });
        assert_eq!(accept(hook, &worktree, short.clone()), Ok(worktree.clone()));
        assert!(
            accept(hook, &short, worktree)
                .unwrap_err()
                .ends_with("startPoint")
        );
    }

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
        let check = |asked: &str| worktree_path(asked, &repository, Some(&home));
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
    }
}
