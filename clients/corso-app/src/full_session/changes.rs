//! What a workspace changed, and Git.

use std::fs;
use std::path::PathBuf;

use corso_changes_view::names as changes;
use corso_ui::names as shell;
use corso_ui::tree::pressed;
use corso_workspaces_view::new_workspace::names as fields;
use gpui::{point, px};

use super::{Session, session};

/// `changes-first-edit` does this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn the_changes_follow_the_first_edit_until_they_are_committed() {
    session("changes", |app| {
        let folder = app.begin("Emit 2 coalesced agent stream updates");
        app.click(&shell::EXPLORER_TOGGLE);
        app.until_there(&changes::MESSAGE);

        fs::write(folder.join("README.md"), "# Hello\nfirst edit\n").unwrap();
        app.click(&pressed(&changes::file(0)));
        app.until("the first edit", |app| {
            app.diff() == "@@ -1 +1,2 @@\n# Hello\nfirst edit"
        });
        fs::write(folder.join("README.md"), "# Hello\nsecond edit\n").unwrap();
        fs::write(folder.join("new.txt"), "new\n").unwrap();
        app.until_heard("README.md, +1, -0");
        app.until_heard("new.txt, +1, -0");
        assert!(app.diff().contains("second edit"));

        app.git("Commit");
        app.until_heard("Committed");
        app.until_gone(&pressed(&changes::file(0)));
        assert_eq!(app.machine.git(&folder, "status --porcelain"), "");
        assert_eq!(
            app.machine.git(&folder, "log --format=%s"),
            "Update files\nFirst"
        );
    });
}

/// `new-workspace`, `changes-pane` and `worktree-archive` do this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn a_workspace_in_a_worktree_commits_and_pushes_its_own_branch() {
    session("worktree", |app| {
        let folder = app.machine.repository("alpha");
        let far = app.machine.remote(&folder);
        app.add_project(&folder);
        app.click(&fields::PLACE);
        app.click(&fields::NEW_WORKTREE);
        app.start("Emit 2 coalesced agent stream updates");
        app.until_chat_says("stress-update-1");

        let trees = app.machine.git(&folder, "worktree list --porcelain");
        let place = trees
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .nth(1);
        let place = PathBuf::from(place.expect("a second worktree"));
        // The daemon gives the branch a random name first, and a better one while the agent works.
        let branch = "emit-2-coalesced-agent-stream-updates";
        app.until(branch, |app| {
            app.machine.git(&place, "branch --show-current") == branch
        });
        app.click(&shell::EXPLORER_TOGGLE);
        fs::write(place.join("new.txt"), "new\n").unwrap();
        app.until_there(&pressed(&changes::file(0)));
        app.git("Commit");
        app.until_heard("Committed");
        // As in the original, they are counted once their list is open.
        app.click(&changes::COMMITS);
        app.until_heard("1 workspace commits");
        app.git("Push");
        app.until_heard("Pushed");
        let pushed = app.machine.git(&far, &format!("log --format=%s {branch}"));
        assert_eq!(pushed, "Update files\nFirst");
        // The folder that the user added stays as it was.
        assert_eq!(app.machine.git(&folder, "log --format=%s"), "First");
        assert!(!folder.join("new.txt").exists());

        let row = app.one_of("sidebar-workspace-row");
        app.driver.right_click(&row);
        let archive = app.one_of("sidebar-workspace-menu-archive");
        app.click(&archive);
        app.until("no workspace", |app| {
            app.all_of("sidebar-workspace-row").is_empty()
        });
        app.until("no worktree", |_| !place.exists());
    });
}

impl Session {
    /// Presses the button for Git once it offers this. It can take longer than the list of files to follow the disk.
    #[track_caller]
    fn git(&mut self, action: &str) {
        self.until(action, |own| own.label(&changes::GIT_FIRST) == action);
        self.driver.click(&changes::GIT_FIRST);
    }

    /// All text of the changes in the main area.
    fn diff(&mut self) -> String {
        let Some(place) = self.driver.find(&shell::DIFFS) else {
            return String::new();
        };
        // In the first file, below its name.
        self.driver.click_at(place.origin + point(px(80.), px(50.)));
        self.driver.press("secondary-a");
        self.copied()
    }
}
