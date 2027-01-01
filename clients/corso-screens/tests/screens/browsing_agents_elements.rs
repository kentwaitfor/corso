//! What agents do with the elements that they have read of.

use std::cell::RefCell;
use std::fs;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::rc::Rc;

use corso_browser::{Gate, GateState};
use corso_browser_link::PageTell;
use corso_client::chats::Status;
use corso_composer_view::names as composer;
use corso_screens::{PageLead, follow_gate};
use corso_terminal::shared::SharedEngine;
use corso_terminal_view::view::TerminalView;
use corso_ui::composing;
use gpui::{EntityInputHandler as _, WeakEntity};
use serde_json::{Value, json};

use super::browsing::Program;
use super::browsing_agents::{command, error, with_tab};
use super::browsing_agents_pages::{gives, inputs, script};
use super::{App, agent, agent_tab, directory_in, granted, host};

const MOUSE: &str = "Input.dispatchMouseEvent";

/// What the scripts of an agent find on the page: a button, and a field.
fn page(method: &str, params: &Value) -> Value {
    if method == "DOM.describeNode" {
        return json!({ "node": { "backendNodeId": 7 } });
    }
    if params["returnByValue"] == false {
        return json!({ "result": { "type": "object", "objectId": "element" } });
    }
    let script = script(params);
    if params["throwOnSideEffect"] == true {
        return json!({ "result": { "type": "function" } });
    }
    let has = |word: &str| script.contains(word);
    gives(&if has("__PASEO_ARIA_SNAPSHOT__") {
        let marks = |role: &str, name: &str| json!({ "role": role, "name": name, "tagName": role, "type": "", "ariaLabel": "" });
        let line = |role: &str, name: &str, own: &str| json!({ "kind": "role", "depth": 1, "role": role, "name": name, "ref": own, "attributes": [] });
        let root = json!({ "kind": "role", "depth": 0, "role": "document", "name": "Shop", "attributes": [] });
        json!({
            "marker": "__PASEO_ARIA_SNAPSHOT__", "truncated": false,
            "lines": [root, line("button", "Buy", "@e1"), line("textbox", "Name", "@e2")],
            "refs": [
                { "ref": "@e1", "fingerprint": marks("button", "Buy") },
                { "ref": "@e2", "fingerprint": marks("textbox", "Name") },
            ],
            "stats": { "nodeCount": 3, "refCount": 2, "textLength": 0, "iframeCount": 0, "maxDepth": 1 },
        })
        .to_string()
        .into()
    } else if has("__PASEO_BROWSER_EVALUATE__") {
        json!({ "ok": true, "resultJson": "1", "truncated": false })
    } else if has("requiresEditable") {
        let x = if has("\"@e1\"") { 10 } else { 30 };
        json!({ "ok": true, "target": { "point": { "x": x, "y": 20 }, "rect": {} } })
    } else if has("preventScroll") {
        json!({ "focused": true })
    } else {
        json!({ "ok": true })
    })
}

/// A page that an agent has read.
struct Read {
    app: App,
    program: Program,
    id: String,
}

impl Read {
    fn new() -> Self {
        let (app, program, id) = with_tab();
        let mut read = Self { app, program, id };
        let told = read.gets("snapshot", &json!({}));
        assert_eq!(told["stats"]["refCount"], 2);
        read
    }

    fn uses(
        &mut self,
        name: &str,
        args: &Value,
        page: impl FnMut(&str, &Value) -> Value,
    ) -> (Value, Vec<(String, Value)>) {
        let mut args = args.clone();
        args["browserId"] = self.id.clone().into();
        self.app
            .agent_uses(&self.program, &command(name, &args), page)
    }

    /// What it does with an element, as far as the page does what it can.
    fn gets(&mut self, name: &str, args: &Value) -> Value {
        self.uses(name, args, page).0
    }
}

fn stale(element: &str) -> Value {
    let says =
        format!("Browser element reference {element} is stale. Take a new snapshot and try again.");
    error("browser_stale_ref", &says)
}

/// All that an agent does with an element.
fn all() -> Vec<(&'static str, Value)> {
    vec![
        ("click", json!({ "ref": "@e1" })),
        ("hover", json!({ "ref": "@e1" })),
        ("fill", json!({ "ref": "@e1", "value": "a" })),
        ("select", json!({ "ref": "@e1", "value": "a" })),
        ("type", json!({ "ref": "@e1", "text": "a" })),
        ("keypress", json!({ "ref": "@e1", "key": "a" })),
        ("scroll", json!({ "ref": "@e1", "deltaX": 0, "deltaY": 1 })),
        (
            "evaluate",
            json!({ "ref": "@e1", "function": "(button) => 1" }),
        ),
    ]
}

#[test]
fn an_agent_reads_a_page() {
    let mut read = Read::new();
    let title = "The shop".to_owned();
    read.app
        .page_tells(&read.program, 1, PageTell::Title { title });
    let told = read.gets("snapshot", &json!({}));
    let text = "- document \"Shop\"\n  - button \"Buy\" [ref=@e1]\n  - textbox \"Name\" [ref=@e2]";
    let wanted = json!({
        "command": "snapshot", "browserId": read.id, "workspaceId": "one", "url": "about:blank",
        "title": "The shop", "format": "aria-yaml", "snapshot": text, "truncated": false,
        "stats": { "nodeCount": 3, "refCount": 2, "textLength": text.len(), "iframeCount": 0, "maxDepth": 1 },
    });
    assert_eq!(told, wanted);
}

#[test]
fn an_agent_uses_what_it_has_read_of() {
    let mut read = Read::new();
    let id = read.id.clone();
    let spot = json!({ "x": 10, "y": 20 });
    for (name, args) in all() {
        let told = read.gets(name, &args);
        assert_eq!(
            (&told["command"], &told["browserId"]),
            (&json!(name), &json!(id))
        );
        if name == "evaluate" {
            assert_eq!(told["resultJson"], "1");
            continue;
        }
        assert_eq!(told["ref"], "@e1");
        let has_spot = !["fill", "select"].contains(&name);
        let wanted = |side: &str| has_spot.then(|| spot[side].clone());
        assert_eq!(told.get("x").cloned(), wanted("x"), "{name}");
        assert_eq!(told.get("y").cloned(), wanted("y"), "{name}");
    }
    let (_, calls) = read.uses("click", &json!({ "ref": "@e1", "button": "right" }), page);
    let emulates = "Emulation.setFocusEmulationEnabled".to_owned();
    let mouse =
        ["mouseMoved", "mousePressed", "mouseReleased"].map(|kind| format!("{MOUSE} {kind}"));
    assert_eq!(inputs(&calls), [&[emulates][..], &mouse[..]].concat());
    assert_eq!(calls[3].1["button"], "right");

    let dragged = read.gets("drag", &json!({ "sourceRef": "@e1", "targetRef": "@e2" }));
    let wanted = json!({
        "command": "drag", "browserId": id, "sourceRef": "@e1", "targetRef": "@e2",
        "sourceX": 10, "sourceY": 20, "targetX": 30, "targetY": 20,
    });
    assert_eq!(dragged, wanted);
}

/// So an agent does not press something that it has never seen.
#[test]
fn an_element_is_unknown_once_the_agent_sends_the_page_elsewhere() {
    let away = json!({ "url": "https://example.com/" });
    for (name, args) in [
        ("navigate", away),
        ("back", json!({})),
        ("reload", json!({})),
    ] {
        let mut read = Read::new();
        let moves = PageTell::Loading {
            loading: false,
            back: true,
            forward: false,
        };
        read.app.page_tells(&read.program, 1, moves);
        let (went, _) = read.uses(name, &args, |_, _| json!({ "frameId": "one" }));
        assert_eq!(went["command"], name);
        for (name, args) in all() {
            let (failed, calls) = read.uses(name, &args, page);
            assert_eq!(failed, stale("@e1"));
            assert_eq!(calls, []);
        }
        let both = json!({ "sourceRef": "@e1", "targetRef": "@e2" });
        let (failed, calls) = read.uses("drag", &both, page);
        assert_eq!((failed, calls.len()), (stale("@e1/@e2"), 0));
    }
}

/// In the original, each window has a page of its own.
#[test]
fn an_agent_does_not_use_what_was_read_through_another_window() {
    let (app, program, id) = with_tab();
    let mut other = Read {
        app: app.beside(),
        program: program.clone(),
        id: id.clone(),
    };
    let mut read = Read { app, program, id };
    read.gets("snapshot", &json!({}));
    let both = json!({ "sourceRef": "@e1", "targetRef": "@e2" });
    for (name, args) in all() {
        let (failed, calls) = other.uses(name, &args, page);
        assert_eq!((failed, calls), (stale("@e1"), vec![]), "{name}");
    }
    let (failed, calls) = other.uses("drag", &both, page);
    assert_eq!((failed, calls), (stale("@e1/@e2"), vec![]));
    let (failed, calls) = other.uses("upload", &upload("a.txt"), page);
    assert_eq!((failed, calls), (stale("@e2"), vec![]));

    // It reads for itself, and the page keeps both apart.
    assert_eq!(other.gets("snapshot", &json!({}))["command"], "snapshot");
    let click = json!({ "ref": "@e1" });
    let found = |read: &mut Read| {
        let (clicked, calls) = read.uses("click", &click, page);
        assert_eq!(clicked["ref"], "@e1");
        script(&calls[0].1).to_owned()
    };
    assert_ne!(found(&mut read), found(&mut other));
}

#[test]
fn what_leads_nowhere_leaves_the_elements_known() {
    let mut read = Read::new();
    let denied = read.gets("navigate", &json!({ "url": "file:///etc/passwd" }));
    assert_eq!(denied["code"], "browser_denied");
    assert_eq!(read.gets("back", &json!({}))["code"], "browser_denied");
    assert_eq!(read.gets("click", &json!({ "ref": "@e1" }))["ref"], "@e1");
    assert_eq!(read.gets("click", &json!({ "ref": "@e3" })), stale("@e3"));
}

#[test]
fn an_element_that_is_gone_or_covered_is_not_used() {
    let mut read = Read::new();
    let finds = |reason: &'static str| {
        move |_: &str, _: &Value| gives(&json!({ "ok": false, "reason": reason, "detail": "" }))
    };
    let used = ["click", "hover", "type", "keypress", "scroll"];
    for (name, args) in all().into_iter().filter(|(name, _)| used.contains(name)) {
        let (failed, calls) = read.uses(name, &args, finds("stale_ref"));
        assert_eq!((failed, inputs(&calls)), (stale("@e1"), vec![]));
        let (failed, calls) = read.uses(name, &args, finds("timeout"));
        let says = "Timed out waiting for browser element @e1 to become actionable.";
        let late = json!({ "code": "browser_timeout", "message": says, "retryable": true });
        assert_eq!((failed, inputs(&calls)), (late, vec![]));
    }
}

#[test]
fn only_a_text_needs_the_keyboard() {
    let mut read = Read::new();
    let refuses = |method: &str, params: &Value| match script(params).contains("preventScroll") {
        true => gives(&json!({ "focused": false })),
        false => page(method, params),
    };
    let (failed, calls) = read.uses("type", &json!({ "ref": "@e2", "text": "a" }), refuses);
    let says = "Browser element @e2 did not accept focus for typing. Click it first and try again.";
    let late = json!({ "code": "browser_timeout", "message": says, "retryable": true });
    assert_eq!((failed, inputs(&calls)), (late, vec![]));
    let (pressed, calls) = read.uses("keypress", &json!({ "ref": "@e2", "key": "a" }), refuses);
    assert_eq!((&pressed["ref"], inputs(&calls).len()), (&json!("@e2"), 3));
}

/// The commands that press something, and why they do not now.
fn waits_for_the_person(read: &mut Read) {
    let says = "The user is typing with an input method, so pointer input was not sent. Retry in a moment.";
    let denied = json!({ "code": "browser_denied", "message": says, "retryable": true });
    let both = json!({ "sourceRef": "@e1", "targetRef": "@e2" });
    for (name, args) in [("click", json!({ "ref": "@e1" })), ("drag", both)] {
        let (failed, calls) = read.uses(name, &args, page);
        assert_eq!((failed, inputs(&calls)), (denied.clone(), vec![]), "{name}");
    }
    // These take nothing from the person.
    for (name, args) in all().into_iter().filter(|(name, _)| *name != "click") {
        assert_eq!(read.gets(name, &args)["command"], name);
    }
}

#[test]
fn an_agent_does_not_press_while_the_person_writes_with_an_input_method() {
    let mut read = Read::new();
    read.app.driver.click(&agent_tab("a"));
    read.app.load("a", Status::Ready, true);
    read.app.settle();
    read.app.driver.click(&composer::TEXT);
    assert!(read.app.driver.has_focus(&composer::TEXT));
    let writes = Rc::new(RefCell::new(true));
    let still = writes.clone();
    read.app.driver.update(|window, cx| {
        let focus = window.focused(cx).expect("the field");
        composing::began(&focus, move |_| *still.borrow(), window, cx);
    });
    waits_for_the_person(&mut read);
    writes.replace(false);
    assert_eq!(read.gets("click", &json!({ "ref": "@e1" }))["ref"], "@e1");
}

type Terminals = Rc<RefCell<Vec<WeakEntity<TerminalView<SharedEngine>>>>>;

#[test]
fn an_agent_does_not_press_while_the_person_writes_in_a_terminal() {
    let mut read = Read::new();
    let terminals = Terminals::default();
    let all = terminals.clone();
    read.app.driver.update(|_, cx| {
        let hears = move |_: &mut TerminalView<SharedEngine>,
                          _: Option<&mut gpui::Window>,
                          cx: &mut gpui::Context<_>| {
            all.borrow_mut().push(cx.weak_entity());
        };
        cx.observe_new(hears).detach();
    });
    read.app.list("one", &["t"]);
    read.app.driver.click(&super::terminal("t"));
    read.app.show("t", granted("t"));
    read.app.settle();
    let terminal = terminals.borrow().last().expect("a terminal").clone();
    let compose = |read: &mut Read, text: &str| {
        read.app.driver.update(|window, cx| {
            let write = |view: &mut TerminalView<_>, cx: &mut gpui::Context<_>| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx);
            };
            terminal.update(cx, write).expect("it is there");
        });
    };
    compose(&mut read, "に");
    waits_for_the_person(&mut read);
    compose(&mut read, "");
    assert_eq!(read.gets("click", &json!({ "ref": "@e1" }))["ref"], "@e1");
    // Nobody writes there while the keyboard is elsewhere.
    compose(&mut read, "に");
    read.app.driver.update(|window, cx| window.blur(cx));
    assert_eq!(read.gets("click", &json!({ "ref": "@e1" }))["ref"], "@e1");
}

/// A folder with a workspace and a file beside it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("corso-{name}-{}", std::process::id()));
        fs::create_dir_all(folder.join("one/inner")).unwrap();
        for file in ["one/a.txt", "one/inner/b.txt", "beside.txt"] {
            fs::write(folder.join(file), "").unwrap();
        }
        Self(fs::canonicalize(folder).unwrap())
    }

    fn at(&self, path: &str) -> String {
        self.0.join(path).to_str().unwrap().into()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn with_folder(folder: &Folder, is_near: bool) -> Read {
    let mut read = Read::new();
    let agents = vec![agent("a", "one", &json!({}))];
    let directory = directory_in(&folder.at("one"), agents, &["one", "two"]);
    read.app.asked.page_lead.set(PageLead {
        is_near,
        is_open: true,
        ink: None,
    });
    let mut told = App::told(vec![], true);
    told.directory = directory;
    read.app.follow(told);
    read
}

fn upload(path: &str) -> Value {
    json!({ "ref": "@e2", "filePaths": [path] })
}

#[test]
fn an_agent_puts_only_files_of_its_workspace_into_a_page() {
    let folder = Folder::new("agent-uploads");
    let mut read = with_folder(&folder, true);
    let (gave, calls) = read.uses("upload", &upload("inner/b.txt"), page);
    let file = folder.at("one/inner/b.txt");
    let wanted = json!({
        "command": "upload", "browserId": read.id, "ref": "@e2", "filePaths": [file],
    });
    assert_eq!(gave, wanted);
    let give = json!({ "backendNodeId": 7, "files": [file] });
    assert_eq!(calls.last(), Some(&("DOM.setFileInputFiles".into(), give)));

    let says = "browser_upload only accepts files inside the agent workspace.";
    for path in ["../beside.txt", "/etc/hosts", &folder.at("beside.txt")] {
        let (failed, calls) = read.uses("upload", &upload(path), page);
        assert_eq!(failed, error("browser_unsupported", says));
        assert_eq!(inputs(&calls), ["DOM.describeNode"]);
    }
}

#[test]
fn an_agent_puts_no_files_of_this_computer_into_a_page_for_another_one() {
    let folder = Folder::new("agent-uploads-away");
    let mut read = with_folder(&folder, false);
    let gate = Gate {
        port: NonZeroU16::new(5000),
        state: GateState::Up,
    };
    (read.app.driver).update(|_, cx| follow_gate(&host(), gate, cx));
    // The page came anew, through the other computer.
    assert_eq!(read.gets("snapshot", &json!({}))["command"], "snapshot");
    let (failed, calls) = read.uses("upload", &upload("a.txt"), page);
    let says = "browser_upload is only supported for local workspaces.";
    assert_eq!(
        (failed, calls),
        (error("browser_unsupported", says), vec![])
    );
}
