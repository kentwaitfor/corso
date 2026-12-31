//! What comes into an open chat, from browser tests of the original.

use corso_chat::Display;

use super::*;

const TURN: i64 = 9;

fn own() -> Name {
    names::reply("row-19")
}

/// The last turn, whose reply is still being written.
fn written(text: &str) -> Feed {
    let mut feed = working(feed(turns(1..TURN)), TURN, RUNS);
    let open = Arc::make_mut(&mut feed.open);
    open.chat.rows.live = vec![
        prompt(18, TURN, "Show it").into(),
        reply(19, TURN, text).into(),
    ];
    feed
}

/// `agent-stream-closing-fence.spec.ts`: a mark that ends the code later is no line of it before.
#[test]
fn code_does_not_grow_by_the_start_of_its_end() {
    let code = "Here it is:\n\n```ts\nconst answer = 42;\nconsole.log(answer);\n";
    let mut chat = Chat::open(DESKTOP, written(code));
    arrive(&mut chat);
    let whole = chat.place(&own());
    for end in ["`", "``", "```"] {
        chat.show(written(&format!("{code}{end}")));
        for _ in 0..30 {
            chat.driver.wait(FRAME);
            assert_eq!(chat.place(&own()), whole, "{end}");
        }
    }
    // A line that is no end is one more line of the code.
    chat.show(written(&format!("{code}`x`\n```")));
    arrive(&mut chat);
    assert!(chat.place(&own()).size.height > whole.size.height);
}

/// `agent-stream-ui.spec.ts`: only the button itself takes the mouse, not the strip that it is in.
#[test]
fn a_call_beside_the_button_to_the_end_can_be_pressed() {
    let calls = (19..60).map(|at| shell(at, TURN, "ls", "a"));
    let mut calls = running(calls);
    calls.shows.display = Display::Full;
    let mut chat = Chat::open(DESKTOP, calls);
    chat.scroll(400.);
    let button = chat.place(&names::TO_END);
    let beside = (19..60)
        .map(|at| row_name(names::call, at))
        .find(|name| {
            let line = chat.driver.find(&names::toggle(name));
            line.is_some_and(|line| {
                line.center().y >= button.top() && line.center().y <= button.bottom()
            })
        })
        .expect("a call at the height of the button");
    let line = chat.place(&names::toggle(&beside));
    let place = point(button.left() - px(20.), line.center().y);
    assert!(line.contains(&place));
    chat.driver.click_at(place);
    chat.settle();
    assert!(chat.has(&names::details(&beside)));
    assert_eq!(chat.ends.get(), 0);
}

/// `user-message-preview.spec.ts`: nobody sees it in full first.
#[test]
fn a_long_prompt_is_short_from_its_first_picture() {
    let long = "A line of a long prompt.\n".repeat(40);
    let own = names::prompt("row-18");
    let mut rows = turns(1..TURN);
    let mut chat = Chat::open(DESKTOP, feed(rows.clone()));
    rows.push(prompt(18, TURN, &long));
    chat.driver
        .update(|_, cx| chat.view.update(cx, |view, cx| view.show(feed(rows), cx)));
    let mut heights = vec![];
    for _ in 0..30 {
        chat.driver.wait(FRAME);
        if let Some(place) = chat.driver.find(&own) {
            heights.push(place.size.height);
            assert!(chat.has(&names::more("row-18")));
        }
    }
    assert!(heights.len() > 20);
    heights.dedup();
    assert_eq!(heights.len(), 1, "{heights:?}");
}

/// `turn-collapse.spec.ts`: what a schedule starts is a turn without a prompt.
#[test]
fn a_turn_that_a_heartbeat_starts_leaves_the_one_before_as_it_is() {
    let before = [
        prompt(2, 1, "Look at it"),
        shell(3, 1, "ls", "a"),
        reply(4, 1, "Done."),
    ];
    let heartbeat = call(
        5,
        2,
        "heartbeat",
        ToolStatus::Completed,
        json!({ "type": "plain_text", "label": "Heartbeat", "text": "Look at it again" }),
    );
    let mut chat = Chat::open(DESKTOP, feed(before.to_vec()));
    let first = names::toggle(&names::turn("row-2"));
    let said = |chat: &mut Chat, name: &Name| {
        let heard = chat.driver.heard(name).expect("a line");
        heard.label.expect("its words")
    };
    let (line, answer) = (said(&mut chat, &first), chat.place(&names::reply("row-4")));

    let mut rows = before.to_vec();
    rows.extend([heartbeat, shell(6, 2, "ls", "a")]);
    chat.show(working(feed(rows.clone()), 2, RUNS));
    assert_eq!(said(&mut chat, &first), line);
    assert_eq!(chat.place(&names::reply("row-4")).size, answer.size);
    assert!(!chat.has(&row_name(names::call, 3)));
    assert!(chat.has(&names::WORKING));

    rows.push(reply(7, 2, "Nothing new."));
    chat.show(feed(rows));
    assert_eq!(said(&mut chat, &first), line);
    assert!(chat.has(&names::reply("row-4")) && chat.has(&names::reply("row-7")));
    assert!(!chat.has(&names::WORKING));
    assert!(!chat.has(&row_name(names::call, 6)), "it folds too");
    assert!(chat.has(&names::turn("row-5")));
}

/// `tool-call-overview-sheet.spec.ts`: its details grow with the call.
#[test]
fn a_call_in_the_sheet_of_a_group_can_go_on() {
    let calls = |output: &str| {
        let detail = json!({ "type": "shell", "command": "make", "output": output });
        let last = call(20, TURN, "Bash", ToolStatus::Running, detail);
        running([shell(19, TURN, "ls", "a"), last])
    };
    let mut chat = Chat::open(PHONE, calls("one"));
    chat.driver
        .click(&names::toggle(&row_name(names::group, 19)));
    arrive(&mut chat);
    chat.show(calls("one\ntwo"));
    arrive(&mut chat);
    assert!(chat.has(&names::GROUP_SHEET));
    let own = names::toggle(&row_name(names::call, 20));
    let line = chat.place(&own);
    chat.show(calls("one\ntwo\nthree"));
    assert_eq!(chat.place(&own), line);
}
