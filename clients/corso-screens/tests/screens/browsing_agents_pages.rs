//! What agents do in a page without naming an element of it.

use std::time::Duration;

use corso_browser_link::{Ask, ConsoleLine, Level, PageAsk, PageTell};
use serde_json::{Value, json};

use super::App;
use super::browsing::Program;
use super::browsing_agents::{command, error, with_tab};

/// What was called of Chromium, in this order.
pub type Calls = Vec<(String, Value)>;

/// What a script gives, as Chromium tells it.
pub fn gives(value: &Value) -> Value {
    json!({ "result": { "type": "object", "value": value } })
}

pub fn script(params: &Value) -> &str {
    params["expression"].as_str().unwrap_or_default()
}

/// The names of what was called, without scripts.
pub fn inputs(calls: &Calls) -> Vec<String> {
    let calls = calls
        .iter()
        .filter(|(method, _)| method != "Runtime.evaluate");
    let name = |(method, params): &(String, Value)| {
        let kind = params["type"].as_str().unwrap_or_default();
        format!("{method} {kind}").trim_end().to_owned()
    };
    calls.map(name).collect()
}

impl App {
    /// An agent asks for this, and its page answers what is called of it. Gives what the agent gets.
    pub fn agent_uses(
        &mut self,
        program: &Program,
        command: &Value,
        mut page: impl FnMut(&str, &Value) -> Value,
    ) -> (Value, Calls) {
        program.take();
        self.agent_asks(0, Some("one"), command);
        let mut calls = Calls::new();
        loop {
            let asked = program.take().into_iter();
            let asked = asked.filter_map(|ask| match ask {
                Ask::Page {
                    page,
                    ask: PageAsk::Call { id, method, params },
                } => Some((page.0, id, method, params)),
                _ => None,
            });
            let asked: Vec<_> = asked.collect();
            if asked.is_empty() {
                break;
            }
            for (own, id, method, params) in asked {
                let result = Ok(page(&method, &params));
                calls.push((method, params));
                self.page_tells(program, own, PageTell::Answered { id, result });
            }
        }
        let answer = self.answered().unwrap_or_default();
        let part = if answer["ok"] == true {
            "result"
        } else {
            "error"
        };
        (answer[part].clone(), calls)
    }
}

fn nothing(_: &str, _: &Value) -> Value {
    gives(&Value::Null)
}

fn of(id: &str, name: &str, args: &Value) -> Value {
    let mut args = args.clone();
    args["browserId"] = id.into();
    command(name, &args)
}

fn again(code: &str, message: &str) -> Value {
    json!({ "code": code, "message": message, "retryable": true })
}

#[test]
fn an_agent_waits_for_what_a_page_shows() {
    let (mut app, program, id) = with_tab();
    let wait = of(&id, "wait", &json!({ "text": "Ready", "url": "/there" }));
    let mut looks = 0;
    let mut page = |_: &str, _: &Value| {
        looks += 1;
        gives(&json!(if looks < 3 {
            "Loading"
        } else {
            "It is Ready now"
        }))
    };
    let mut answers = vec![];
    app.agent_asks(0, Some("one"), &wait);
    for _ in 0..20 {
        for ask in program.asks() {
            if let PageAsk::Call { id, method, params } = ask {
                let result = Ok(page(&method, &params));
                app.page_tells(&program, 1, PageTell::Answered { id, result });
            }
        }
        answers.extend(app.answered());
        app.driver.wait(Duration::from_millis(25));
    }
    let [answer] = &answers[..] else {
        panic!("{answers:?}");
    };
    let matched = json!({ "command": "wait", "browserId": id, "matched": "text" });
    assert_eq!(answer["result"], matched);
    assert_eq!(looks, 3);

    let address = "https://example.com/there".to_owned();
    app.page_tells(&program, 1, PageTell::Address { address });
    let (came, calls) = app.agent_uses(&program, &wait, nothing);
    assert_eq!(came["matched"], "url");
    assert_eq!(calls, []);
}

#[test]
fn an_agent_does_not_wait_forever() {
    let (mut app, program, id) = with_tab();
    let url = json!({ "url": "/there" });
    app.agent_asks(0, Some("one"), &of(&id, "wait", &url));
    app.driver.wait(Duration::from_millis(4_900));
    assert_eq!(app.answered(), None);
    app.driver.wait(Duration::from_millis(200));
    let answer = app.answered().expect("an answer");
    let late = again(
        "browser_timeout",
        "Timed out waiting for browser URL: /there",
    );
    assert_eq!(answer["error"], late);

    let soon = json!({ "url": "/there", "timeoutMs": 10 });
    let (failed, _) = app.agent_uses(&program, &of(&id, "wait", &soon), nothing);
    assert_eq!(failed, late);
    let (failed, _) = app.agent_uses(&program, &of(&id, "wait", &json!({})), nothing);
    let says = "browser_wait requires text or url";
    assert_eq!(failed, error("browser_unsupported", says));
}

#[test]
fn an_agent_writes_where_the_keyboard_of_the_page_is() {
    let (mut app, program, id) = with_tab();
    let write = of(&id, "type", &json!({ "text": "Hällo" }));
    let (wrote, calls) = app.agent_uses(&program, &write, nothing);
    assert_eq!(wrote, json!({ "command": "type", "browserId": id }));
    let wanted = ("Input.insertText".to_owned(), json!({ "text": "Hällo" }));
    assert_eq!(calls, [wanted]);

    let press = of(&id, "keypress", &json!({ "key": "a" }));
    let (pressed, calls) = app.agent_uses(&program, &press, nothing);
    assert_eq!(
        pressed,
        json!({ "command": "keypress", "browserId": id, "key": "a" })
    );
    let all = ["rawKeyDown", "char", "keyUp"];
    assert_eq!(
        inputs(&calls),
        all.map(|kind| format!("Input.dispatchKeyEvent {kind}"))
    );
}

#[test]
fn an_agent_turns_the_wheel_over_the_middle() {
    let (mut app, program, id) = with_tab();
    let scroll = of(&id, "scroll", &json!({ "deltaX": 0, "deltaY": -120.5 }));
    let center = |_: &str, _: &Value| gives(&json!({ "x": 50, "y": 40.5 }));
    let (scrolled, calls) = app.agent_uses(&program, &scroll, center);
    let wanted = json!({
        "command": "scroll", "browserId": id, "deltaX": 0, "deltaY": -120.5, "x": 50, "y": 40.5,
    });
    assert_eq!(scrolled, wanted);
    let wheel =
        json!({ "type": "mouseWheel", "x": 50., "y": 40.5, "deltaX": 0., "deltaY": -120.5 });
    assert_eq!(calls[1], ("Input.dispatchMouseEvent".into(), wheel));
}

/// It would have to read the page first.
#[test]
fn an_agent_can_not_make_up_an_element() {
    let (mut app, program, id) = with_tab();
    let known = json!({ "ref": "@e1" });
    for (name, more) in [
        ("type", json!({ "text": "a" })),
        ("keypress", json!({ "key": "a" })),
        ("scroll", json!({ "deltaX": 0, "deltaY": 1 })),
        ("evaluate", json!({ "function": "(" })),
    ] {
        let mut args = known.clone();
        let more = more.as_object().expect("arguments").clone();
        args.as_object_mut().expect("arguments").extend(more);
        let (failed, calls) = app.agent_uses(&program, &of(&id, name, &args), nothing);
        let says = "Browser element reference @e1 is stale. Take a new snapshot and try again.";
        assert_eq!(failed, error("browser_stale_ref", says));
        assert_eq!(calls, []);
    }
}

#[test]
fn an_agent_runs_a_function_with_the_rights_of_the_page() {
    let (mut app, program, id) = with_tab();
    let run = of(&id, "evaluate", &json!({ "function": "() => 1 + 1" }));
    let page = |_: &str, params: &Value| match params["throwOnSideEffect"] == true {
        true => json!({ "result": { "type": "function" } }),
        false => gives(&json!({ "ok": true, "resultJson": "2", "truncated": false })),
    };
    let (gave, calls) = app.agent_uses(&program, &run, page);
    let wanted = json!({
        "command": "evaluate", "browserId": id, "resultJson": "2", "truncated": false,
    });
    assert_eq!(gave, wanted);
    let [(_, tried), (_, ran)] = &calls[..] else {
        panic!("{calls:?}");
    };
    assert_eq!(script(tried), "(() => 1 + 1)");
    assert!(script(ran).contains("() => (() => 1 + 1)"));
    for params in [tried, ran] {
        assert_eq!(params.get("userGesture"), None);
        assert_eq!(params.get("includeCommandLineAPI"), None);
    }
    // What the page forbids itself stays forbidden.
    assert_eq!(ran["allowUnsafeEvalBlockedByCSP"], false);
}

#[test]
fn a_function_with_a_mistake_does_not_run() {
    let (mut app, program, id) = with_tab();
    let run = of(&id, "evaluate", &json!({ "function": "() => {" }));
    let page = |_: &str, _: &Value| {
        let says = "SyntaxError: Unexpected token ')'";
        json!({ "exceptionDetails": { "exception": { "description": says } } })
    };
    let (failed, calls) = app.agent_uses(&program, &run, page);
    assert_eq!(
        failed,
        error("browser_unknown_error", "Unexpected token ')'")
    );
    assert_eq!(calls.len(), 1);
}

fn logged(app: &mut App, program: &Program, text: &str) {
    let line = ConsoleLine {
        level: Level::Warning,
        text: text.into(),
        source: String::new(),
        number: 3,
    };
    app.page_tells(program, 1, PageTell::Console { line });
}

#[test]
fn an_agent_hears_the_console_only_from_its_first_use() {
    let (mut app, program, id) = with_tab();
    let entry = json!({ "url": "https://example.com/", "type": "navigation", "startTime": 0, "duration": 5 });
    let loaded = json!([entry]).to_string();
    let page = |_: &str, _: &Value| gives(&json!(loaded));
    logged(&mut app, &program, "before");
    let logs = of(&id, "logs", &json!({}));
    let (told, _) = app.agent_uses(&program, &logs, page);
    let wanted = json!({
        "command": "logs", "browserId": id, "console": [], "network": [entry],
    });
    assert_eq!(told, wanted);

    for text in ["one", "two"] {
        logged(&mut app, &program, text);
    }
    let (told, _) = app.agent_uses(&program, &logs, page);
    let console = told["console"].as_array().expect("lines");
    let texts: Vec<_> = console.iter().map(|line| &line["message"]).collect();
    assert_eq!(texts, ["one", "two"]);
    assert_eq!(
        (&console[0]["level"], &console[0]["line"]),
        (&json!("2"), &json!(3))
    );
    assert_eq!(console[0].get("source"), None);
    let last = of(&id, "logs", &json!({ "maxEntries": 1 }));
    let (told, _) = app.agent_uses(&program, &last, page);
    assert_eq!(told["console"].as_array().map(Vec::len), Some(1));
    assert_eq!(told["console"][0]["message"], "two");
}

/// In the original, each window has a page of its own.
#[test]
fn an_agent_hears_the_console_only_from_the_first_use_of_its_window() {
    let (mut app, program, id) = with_tab();
    let mut other = app.beside();
    let logs = of(&id, "logs", &json!({}));
    let texts = |app: &mut App| {
        let (told, _) = app.agent_uses(&program, &logs, nothing);
        let console = told["console"].as_array().expect("lines").clone();
        let text = |line: Value| line["message"].as_str().expect("a text").to_owned();
        console.into_iter().map(text).collect::<Vec<_>>()
    };
    assert_eq!(texts(&mut app), [""; 0]);
    logged(&mut app, &program, "one");
    assert_eq!(texts(&mut other), [""; 0]);
    logged(&mut app, &program, "two");
    assert_eq!(texts(&mut app), ["one", "two"]);
    assert_eq!(texts(&mut other), ["two"]);
}
