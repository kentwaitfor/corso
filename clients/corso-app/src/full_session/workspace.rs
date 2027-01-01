//! Terminals and files of a workspace.

use std::fs;

use corso_files_view::names as files;
use corso_ui::names as shell;
use corso_ui::question;
use corso_workspaces::ExplorerView;
use corso_workspaces_view::names as list;

use super::{Session, session};

/// `workspace-lifecycle` and `terminal-retained-tab-stream` do this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn a_terminal_works_in_the_folder_of_the_workspace_and_the_files_follow_it() {
    session("terminal", |app| {
        let folder = app.begin("Emit 2 coalesced agent stream updates");
        app.click(&shell::EXPLORER_TOGGLE);
        app.click(&list::explorer_tab(ExplorerView::Files));
        app.until_heard("README.md");
        assert!(!app.hears("made.txt"));

        app.open_terminal();
        app.run("pwd > made.txt");
        let made = folder.join("made.txt");
        app.until("the file", |_| {
            fs::read_to_string(&made).is_ok_and(|text| text.ends_with('\n'))
        });
        // As in the original, nobody tells the list about it.
        app.click(&files::REFRESH);
        app.until_heard("made.txt");
        let place = fs::read_to_string(made).unwrap();
        assert_eq!(place.trim(), folder.to_str().unwrap());

        // What it printed is still there after another tab was in front.
        app.run("echo $((40 + 2))nd");
        app.until("42nd", |app| app.terminal().contains("\n42nd"));
        let chat = app.one_of("workspace-tab-agent_");
        app.click(&chat);
        app.until_chat_says("stress-update-1");
        let terminal = app.one_of("workspace-tab-terminal_");
        app.click(&terminal);
        app.until("42nd", |app| app.terminal().contains("\n42nd"));
    });
}

/// `file-change-conflicts` does this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn a_file_is_saved_and_follows_what_others_write() {
    session("file", |app| {
        let file = app
            .begin("Emit 2 coalesced agent stream updates")
            .join("README.md");
        app.click(&shell::EXPLORER_TOGGLE);
        app.click(&list::explorer_tab(ExplorerView::Files));
        app.click_called("file-explorer-row", "README.md");
        app.click(&files::FILE_SOURCE);
        app.until("the file", |app| app.editor() == "# Hello\n");

        app.driver.type_text("Mine");
        app.driver.press("secondary-s");
        app.until("the file on disk", |_| {
            fs::read_to_string(&file).unwrap() == "Mine"
        });

        fs::write(&file, "Theirs").unwrap();
        app.until("what others wrote", |app| app.editor() == "Theirs");
        assert!(app.driver.find(&files::FILE_CONFLICT).is_none());

        // Now both change it. It could have come while the test looked, which takes the selection away.
        assert_eq!(app.editor(), "Theirs");
        app.driver.type_text("Mine again");
        fs::write(&file, "Theirs again").unwrap();
        app.until_there(&files::FILE_CONFLICT);
        assert_eq!(app.editor(), "Mine again");
        app.click(&files::FILE_RELOAD);
        app.click(&question::YES);
        app.until("what others wrote last", |app| {
            app.editor() == "Theirs again"
        });
        app.until_gone(&files::FILE_CONFLICT);
    });
}

impl Session {
    /// All that is in the editor. Then it is selected, so that typing replaces it.
    fn editor(&mut self) -> String {
        if self.driver.find(&files::EDITOR).is_none() {
            return String::new();
        }
        self.driver.click(&files::EDITOR);
        self.driver.press("secondary-a");
        self.copied()
    }
}
