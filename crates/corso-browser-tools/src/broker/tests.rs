//! The cases of Paseo's `broker.test.ts`. A few are not here: the types rule out a command that Paseo
//! would refuse, and an app has its place by its window, not by the name of its connection.

use serde_json::{Value, json};

use super::*;
use crate::commands::read;
use crate::said::tell;

const TAB: &str = "11111111-1111-4111-8111-111111111111";
const OTHER_TAB: &str = "22222222-2222-4222-8222-222222222222";

struct App {
    name: &'static str,
    asked: mpsc::UnboundedReceiver<Request>,
    registration: Registration,
}

/// What an app can say about itself.
#[derive(Default)]
struct About {
    label: Option<&'static str>,
    instance: Option<&'static str>,
    only: Option<&'static [&'static str]>,
}

const COMMANDS: &[&str] = &[
    "list_tabs",
    "new_tab",
    "snapshot",
    "scroll",
    "resize",
    "close_tab",
];

fn join(broker: &Arc<Broker>, name: &'static str, about: About) -> App {
    let commands = about.only.unwrap_or(COMMANDS).iter();
    let (requests, asked) = mpsc::unbounded_channel();
    let registration = broker.register(Browser {
        subscription: name.into(),
        kind: "desktop app".into(),
        label: about.label.map(str::to_owned),
        instance: about.instance.map(str::to_owned),
        commands: commands.map(|name| known(name).unwrap()).collect(),
        requests,
    });
    App {
        name,
        asked,
        registration,
    }
}

fn plain(broker: &Arc<Broker>, name: &'static str) -> App {
    join(broker, name, About::default())
}

impl App {
    async fn request(&mut self) -> Value {
        serde_json::to_value(self.asked.recv().await.unwrap()).unwrap()
    }

    fn is_idle(&mut self) -> bool {
        self.asked.try_recv().is_err()
    }

    /// Answers the next request with this, and returns the request.
    async fn answer(&mut self, broker: &Broker, mut answer: Value) -> Value {
        let request = self.request().await;
        answer["requestId"] = request["requestId"].clone();
        let answer = serde_json::from_value(answer).unwrap();
        broker.receive(answer, &[self.name.to_owned()]);
        request
    }

    async fn opens(&mut self, broker: &Broker, tab: &str) -> Value {
        self.answer(broker, opened(tab)).await
    }
}

fn opened(tab: &str) -> Value {
    json!({ "ok": true, "result": {
        "command": "new_tab", "browserId": tab, "workspaceId": "w", "url": "https://example.com",
    } })
}

fn tabs(tab: &str) -> Value {
    json!({ "ok": true, "result": { "command": "list_tabs", "tabs": [
        { "browserId": tab, "workspaceId": "w", "url": "https://example.com", "title": "Example" },
    ] } })
}

fn snapshot() -> Value {
    json!({ "ok": true, "result": {
        "command": "snapshot", "browserId": TAB, "workspaceId": "w", "url": "https://example.com",
        "title": "Example", "format": "aria-yaml", "snapshot": "- document", "truncated": false,
        "stats": { "nodeCount": 1, "refCount": 0, "textLength": 10 },
    } })
}

fn caller() -> Caller {
    Caller {
        workspace: Some("w".into()),
        ..Caller::default()
    }
}

/// The answer as programs get it.
async fn run(broker: &Broker, name: &str, args: Value, host: Option<&str>) -> Value {
    let Value::Object(args) = args else { panic!() };
    let task = Task {
        caller: caller(),
        command: read(name, args).unwrap(),
        host: host.map(str::to_owned),
        limit: None,
    };
    tell(broker.execute(task).await, &caller(), None).facts
}

async fn code(broker: &Broker, name: &str, args: Value, host: Option<&str>) -> Value {
    let answer = run(broker, name, args, host).await;
    assert_eq!(answer["ok"], false);
    answer["error"]["code"].clone()
}

fn no_place(tab: &str) -> Value {
    json!({
        "code": "browser_tab_not_found",
        "message": format!("Browser tab {tab} is not associated with a connected browser automation host. Call browser_list_tabs and use one of the returned browserId values."),
        "retryable": false,
    })
}

fn waiting(broker: &Broker) -> usize {
    broker.state().waiting.len()
}

#[tokio::test]
async fn without_an_app_nothing_works() {
    let broker = Arc::new(Broker::default());
    for (name, args) in [
        ("snapshot", json!({ "browserId": TAB })),
        ("list_tabs", json!({})),
        ("new_tab", json!({})),
    ] {
        let answer = run(&broker, name, args, None).await;
        let error = json!({
            "code": "browser_no_host",
            "message": "No browser automation host is connected.",
            "retryable": true,
        });
        assert_eq!(answer["error"], error);
    }
}

#[tokio::test]
async fn an_app_gets_a_command_and_answers_it() {
    let broker = Arc::new(Broker::default());
    let mut app = plain(&broker, "a");
    let (answer, request) = tokio::join!(
        run(&broker, "list_tabs", json!({}), None),
        app.answer(&broker, tabs(TAB)),
    );
    let id = request["requestId"].as_str().unwrap();
    assert!(id.starts_with("browser_"));
    let expected = json!({
        "type": "browser.automation.execute.request", "requestId": id, "workspaceId": "w",
        "command": { "command": "list_tabs", "args": {} },
    });
    assert_eq!(request, expected);
    let tab = &answer["result"]["tabs"][0];
    assert_eq!(tab["isActive"], false);
    assert_eq!(tab["isLoading"], false);
    assert_eq!(tab["browserHost"], json!(broker.hosts()[0]));
    assert_eq!(waiting(&broker), 0);
}

#[tokio::test]
async fn only_the_app_that_was_asked_can_answer() {
    let broker = Arc::new(Broker::default());
    let mut app = plain(&broker, "a");
    let asks = run(&broker, "snapshot", json!({ "browserId": TAB }), None);
    let answers = async {
        let request = app.request().await;
        let mut answer = snapshot();
        answer["requestId"] = "another".into();
        broker.receive(
            serde_json::from_value(answer.clone()).unwrap(),
            &["a".into()],
        );
        answer["requestId"] = request["requestId"].clone();
        let answer: Response = serde_json::from_value(answer).unwrap();
        broker.receive(answer.clone(), &[]);
        broker.receive(answer.clone(), &["b".into()]);
        assert_eq!(waiting(&broker), 1);
        broker.receive(answer.clone(), &["b".into(), "a".into()]);
        assert_eq!(waiting(&broker), 0);
        broker.receive(answer, &["a".into()]);
    };
    let (answer, ()) = tokio::join!(asks, answers);
    assert_eq!(answer["ok"], true);
}

#[tokio::test]
async fn with_several_apps_the_agent_chooses_and_its_tab_stays_there() {
    let broker = Arc::new(Broker::default());
    let about = About {
        label: Some("  Laptop · Window 1 "),
        ..About::default()
    };
    let mut first = join(&broker, "a", about);
    let mut second = plain(&broker, "b");
    let hosts = broker.hosts();
    assert_eq!(hosts[0].label, "Laptop · Window 1");
    assert_eq!(hosts[1].label, "desktop app · Connection 2");

    let answer = run(&broker, "new_tab", json!({}), None).await;
    assert_eq!(answer["error"]["code"], "browser_host_ambiguous");
    assert_eq!(answer["error"]["browserHosts"], json!(hosts));
    assert!(first.is_idle() && second.is_idle());

    let id = hosts[0].browser_host_id.as_str();
    let (answer, _) = tokio::join!(
        run(&broker, "new_tab", json!({}), Some(id)),
        first.opens(&broker, TAB),
    );
    assert_eq!(answer["result"]["browserHost"], json!(hosts[0]));
    let (answer, _) = tokio::join!(
        run(&broker, "snapshot", json!({ "browserId": TAB }), None),
        first.answer(&broker, snapshot()),
    );
    assert_eq!(answer["ok"], true);
    assert!(second.is_idle());
}

#[tokio::test]
async fn an_app_that_left_cannot_be_chosen() {
    let broker = Arc::new(Broker::default());
    let label = Some("Desktop · Window 1");
    let former = join(
        &broker,
        "former",
        About {
            label,
            ..About::default()
        },
    );
    let mut other = plain(&broker, "other");
    let only = Some(&["list_tabs"][..]);
    let mut lister = join(
        &broker,
        "lister",
        About {
            only,
            ..About::default()
        },
    );
    let hosts = broker.hosts();
    assert!(hosts[1].can_open_tabs && !hosts[2].can_open_tabs);
    drop(former.registration);
    assert_eq!(broker.hosts(), hosts[1..]);

    let former = Some(hosts[0].browser_host_id.as_str());
    let new = || json!({});
    assert_eq!(
        code(&broker, "new_tab", new(), former).await,
        "browser_no_host"
    );
    let unable = Some(hosts[2].browser_host_id.as_str());
    assert_eq!(
        code(&broker, "new_tab", new(), unable).await,
        "browser_unsupported"
    );
    assert!(other.is_idle());

    let (answer, _) = tokio::join!(
        run(&broker, "new_tab", new(), None),
        other.opens(&broker, TAB),
    );
    assert_eq!(answer["result"]["browserHost"], json!(hosts[1]));

    // The same label does not make it the same app.
    let _again = join(
        &broker,
        "again",
        About {
            label,
            ..About::default()
        },
    );
    assert_eq!(
        code(&broker, "new_tab", new(), former).await,
        "browser_no_host"
    );
    drop(other.registration);
    drop(_again.registration);
    assert_eq!(
        code(&broker, "new_tab", new(), None).await,
        "browser_unsupported"
    );
    assert!(lister.is_idle());
}

#[tokio::test]
async fn a_window_that_connects_again_takes_its_place_and_its_tabs() {
    let broker = Arc::new(Broker::default());
    let about = || About {
        instance: Some("33333333-3333-4333-8333-333333333333"),
        label: Some("Desktop · Window 1"),
        ..About::default()
    };
    let mut old = join(&broker, "old", about());
    let _other = plain(&broker, "other");
    let id = broker.hosts()[0].browser_host_id.clone();
    let (_, _) = tokio::join!(
        run(&broker, "new_tab", json!({}), Some(&id)),
        old.opens(&broker, TAB),
    );

    let (answer, mut new) = tokio::join!(
        run(&broker, "snapshot", json!({ "browserId": TAB }), None),
        async {
            old.request().await;
            join(&broker, "new", about())
        },
    );
    assert_eq!(
        answer["error"],
        json!({
            "code": "browser_no_host",
            "message": "The browser automation host disconnected before responding.",
            "retryable": true,
        })
    );
    assert_eq!(broker.hosts().len(), 2);
    assert_eq!(broker.hosts()[1].browser_host_id, id);
    // The old connection ends later. That does not take the new one's place away.
    drop(old.registration);
    assert_eq!(broker.hosts().len(), 2);

    let (answer, _) = tokio::join!(
        run(&broker, "snapshot", json!({ "browserId": TAB }), None),
        new.answer(&broker, snapshot()),
    );
    assert_eq!(answer["ok"], true);
}

#[tokio::test]
async fn the_tabs_of_all_apps_are_listed_together() {
    let broker = Arc::new(Broker::default());
    let mut first = plain(&broker, "a");
    let mut second = plain(&broker, "b");
    let (answer, one, two) = tokio::join!(
        run(&broker, "list_tabs", json!({}), None),
        first.answer(&broker, tabs(TAB)),
        second.answer(&broker, tabs(OTHER_TAB)),
    );
    let ids = [one, two].map(|request| request["requestId"].as_str().unwrap().to_owned());
    assert!(ids[0].ends_with(":a") && ids[1].ends_with(":b"));
    assert_eq!(ids[0][..ids[0].len() - 2], ids[1][..ids[1].len() - 2]);
    let hosts = broker.hosts();
    let list = &answer["result"]["tabs"];
    for (at, tab) in [TAB, OTHER_TAB].into_iter().enumerate() {
        assert_eq!(list[at]["browserId"], tab);
        assert_eq!(list[at]["browserHost"], json!(hosts[at]));
    }
    let (_, request) = tokio::join!(
        run(&broker, "snapshot", json!({ "browserId": OTHER_TAB }), None),
        second.answer(&broker, snapshot()),
    );
    assert_eq!(request["command"]["args"]["browserId"], OTHER_TAB);
    assert!(first.is_idle());
}

#[tokio::test]
async fn a_list_that_failed_shows_no_places() {
    let broker = Arc::new(Broker::default());
    let mut first = plain(&broker, "a");
    let mut second = plain(&broker, "b");
    let error = json!({ "code": "browser_timeout", "message": "No answer.", "retryable": true });
    let (answer, ..) = tokio::join!(
        run(&broker, "list_tabs", json!({}), None),
        first.answer(&broker, tabs(TAB)),
        second.answer(&broker, json!({ "ok": false, "error": error })),
    );
    assert_eq!(answer["error"], error);
    let answer = run(&broker, "snapshot", json!({ "browserId": TAB }), None).await;
    assert_eq!(answer["error"], no_place(TAB));
}

#[tokio::test]
async fn commands_go_to_the_app_that_has_the_tab_until_it_is_closed() {
    let broker = Arc::new(Broker::default());
    let mut other = plain(&broker, "a");
    let mut owner = plain(&broker, "b");
    let id = broker.hosts()[1].browser_host_id.clone();
    tokio::join!(
        run(&broker, "new_tab", json!({}), Some(&id)),
        owner.opens(&broker, TAB),
    );
    for (name, args) in [
        ("scroll", json!({ "deltaX": 0, "deltaY": 400 })),
        ("resize", json!({ "width": 1024, "height": 768 })),
        ("close_tab", json!({})),
    ] {
        let mut args = args;
        args["browserId"] = TAB.into();
        let mut result = args.clone();
        result["command"] = name.into();
        let (answer, request) = tokio::join!(
            run(&broker, name, args.clone(), None),
            owner.answer(&broker, json!({ "ok": true, "result": result })),
        );
        assert_eq!(request["command"], json!({ "command": name, "args": args }));
        assert_eq!(answer["result"], result);
    }
    let answer = run(&broker, "snapshot", json!({ "browserId": TAB }), None).await;
    assert_eq!(answer["error"], no_place(TAB));
    assert!(other.is_idle() && owner.is_idle());
}

#[tokio::test]
async fn an_app_gets_only_what_it_supports() {
    let broker = Arc::new(Broker::default());
    let only = Some(&["list_tabs"][..]);
    let mut app = join(
        &broker,
        "a",
        About {
            only,
            ..About::default()
        },
    );
    let answer = run(&broker, "snapshot", json!({ "browserId": TAB }), None).await;
    assert_eq!(
        answer["error"],
        json!({
            "code": "browser_unsupported",
            "message": "Browser automation command \"snapshot\" is not supported by the desktop app.",
            "retryable": false,
        })
    );
    assert!(app.is_idle());
}

#[tokio::test]
async fn the_tabs_of_an_app_that_left_go_to_no_other() {
    let broker = Arc::new(Broker::default());
    let mut owner = plain(&broker, "a");
    tokio::join!(
        run(&broker, "new_tab", json!({}), None),
        owner.opens(&broker, TAB),
    );
    drop(owner.registration);
    let mut next = plain(&broker, "b");
    let answer = run(&broker, "snapshot", json!({ "browserId": TAB }), None).await;
    assert_eq!(
        answer["error"],
        json!({
            "code": "browser_no_host",
            "message": format!("The app hosting browser tab {TAB} disconnected."),
            "retryable": true,
        })
    );
    assert!(next.is_idle());
}

#[tokio::test(start_paused = true)]
async fn an_app_that_says_nothing_is_not_awaited_for_ever() {
    let broker = Arc::new(Broker::default());
    let _app = plain(&broker, "a");
    let answer = run(&broker, "snapshot", json!({ "browserId": TAB }), None).await;
    assert_eq!(
        answer["error"],
        json!({
            "code": "browser_timeout",
            "message": "The browser host did not respond within 15000ms. Try again or check the browser host.",
            "retryable": true,
        })
    );
    assert_eq!(waiting(&broker), 0);
}

#[tokio::test]
async fn a_command_ends_when_its_app_leaves() {
    let broker = Arc::new(Broker::default());
    let mut app = plain(&broker, "a");
    let (answer, ()) = tokio::join!(
        code(&broker, "snapshot", json!({ "browserId": TAB }), None),
        async {
            app.request().await;
            drop(app.registration);
        },
    );
    assert_eq!(answer, "browser_no_host");
    assert_eq!(waiting(&broker), 0);

    // An app that cannot be reached any more counts as gone.
    let app = plain(&broker, "b");
    drop(app.asked);
    assert_eq!(
        code(&broker, "snapshot", json!({ "browserId": TAB }), None).await,
        "browser_no_host"
    );
}

#[test]
fn an_agent_without_a_workspace_has_no_tabs() {
    let caller = Caller {
        agent: Some("agent".into()),
        cwd: Some("/work".into()),
        workspace: None,
    };
    let told = crate::said::no_workspace(&caller);
    let text = "This browser tool needs a workspace. Start the agent from a Paseo workspace before calling browser_new_tab or browser_list_tabs.";
    assert_eq!(told.text, text);
    let expected = json!({
        "ok": false,
        "error": { "code": "browser_denied", "message": text, "retryable": false },
        "context": { "agentId": "agent", "cwd": "/work" },
    });
    assert_eq!(told.facts, expected);
}
