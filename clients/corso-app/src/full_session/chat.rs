//! Work with an agent.

use corso_chat_view::names as chat;
use corso_composer_view::names as composer;

use super::session;

/// `new-workspace`, `agent-message-submission` and `agent-consecutive-turns` do this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn an_agent_answers_the_first_message_of_a_new_workspace_and_the_next_one() {
    session("answers", |app| {
        app.begin("Emit 2 coalesced agent stream updates");
        app.until_chat_says("stress-update-0stress-update-1");
        let row = app.one_of("sidebar-workspace-row");
        app.until("the daemon names the workspace", |app| {
            app.label(&row) == "Emit 2 coalesced agent stream updates"
        });

        app.send("Emit 3 tool agent stream updates");
        app.until_chat_says("Completed 3 commands");
        let said = app.chat();
        let places = [
            "Emit 2 coalesced",
            "stress-update-1",
            "Emit 3 tool",
            "Completed 3 commands",
        ]
        .map(|text| said.find(text));
        assert!(places.is_sorted() && places[0].is_some(), "{said}");
    });
}

/// `codex-plan-approval` does this in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn a_plan_waits_for_its_answer_and_a_long_turn_can_be_stopped() {
    session("plan", |app| {
        app.begin("Emit synthetic plan approval");
        app.until_chat_says("Add the (c) README note.");
        app.until_there(&composer::STOP);
        let row = app.one_of("sidebar-workspace-row");
        assert_eq!(app.label(&row), "Emit synthetic plan approval, Needs input");
        app.click_called("permission-request-action", "Implement");
        app.until_gone(&composer::STOP);
        assert!(app.all_of("permission-request-action").is_empty());
        app.until("the row", |app| !app.label(&row).contains("Needs input"));

        // The agent would go on for five minutes.
        app.send("Say hello");
        app.until_chat_says("Cycle 1");
        app.click(&composer::STOP);
        app.until_gone(&composer::STOP);
        app.until_gone(&chat::WORKING);
        app.send("Emit 3 tool agent stream updates");
        app.until_chat_says("Completed 3 commands");
    });
}
