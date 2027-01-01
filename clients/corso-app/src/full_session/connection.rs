//! Losing the daemon and finding it again.

use std::fs;
use std::time::Duration;

use corso_composer_view::names as composer;
use corso_screens::names as screens;

use super::{open, session};

/// `agent-timeline-resume` does this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn what_happened_without_a_connection_comes_after_it() {
    session("cut", |app| {
        let folder = app.begin("Emit 2 coalesced agent stream updates");
        app.open_terminal();
        app.run("echo before");
        app.until("before", |app| app.terminal().contains("\nbefore"));
        let chat = app.one_of("workspace-tab-agent_");
        app.click(&chat);
        app.send("Hold a running shell tool call for 3000ms");
        app.until_there(&composer::STOP);
        // As in the original, a message that was cut off before the daemon confirmed it comes back into the box.
        app.until_heard("sleep 3");
        app.wait_for(Duration::from_millis(500));

        app.line.cut();
        app.until_there(&screens::RECONNECTING);
        app.write("Not sent yet");
        app.wait_for(Duration::from_secs(4));
        // Meanwhile the daemon went on without the app.
        assert!(!app.chat().contains("Held command completed."));
        app.line.mend();
        app.until_chat_says("Held command completed.");
        app.until_gone(&screens::RECONNECTING);
        app.until_gone(&composer::STOP);
        assert_eq!(app.draft(), "Not sent yet");

        let terminal = app.one_of("workspace-tab-terminal_");
        app.click(&terminal);
        app.until("before", |app| app.terminal().contains("\nbefore"));
        app.run("echo after > after.txt");
        app.until("the file", |_| folder.join("after.txt").exists());
    });
}

/// `background-reconnect`, `workspace-model-restart` and `daemon-lifecycle` do this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn everything_is_there_after_the_daemon_restarts() {
    session("restart", |app| {
        let folder = app.begin("Emit 2 coalesced agent stream updates");
        app.until_chat_says("stress-update-1");
        app.open_terminal();
        app.run("kept=yes");
        let chat = app.one_of("workspace-tab-agent_");
        app.click(&chat);

        app.driver.hide(true);
        app.machine.daemon("restart");
        app.until_there(&screens::RECONNECTING);
        app.until_gone(&screens::RECONNECTING);
        app.driver.hide(false);
        app.until_chat_says("stress-update-1");
        app.send("Emit 3 tool agent stream updates");
        app.until_chat_says("Completed 3 commands");
        let terminal = app.one_of("workspace-tab-terminal_");
        app.click(&terminal);
        app.run("echo $kept > kept.txt");
        app.until("the file", |_| folder.join("kept.txt").exists());
        assert_eq!(
            fs::read_to_string(folder.join("kept.txt")).unwrap(),
            "yes\n"
        );

        // Another app finds the same.
        app.driver = open(app.line.port());
        let row = app.one_of("sidebar-workspace-row");
        app.click(&row);
        app.until_chat_says("Completed 3 commands");
        app.one_of("workspace-tab-terminal_");
    });
}
