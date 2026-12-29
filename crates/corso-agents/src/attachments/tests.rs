use std::sync::Mutex;

use corso_core::agents::{About, Catalog, ToolServer};
use corso_providers::{Opened, Opening, Provider, ProviderError, TOOL_SERVER};
use serde_json::json;

use super::launching::Occasion;
use super::*;

/// Those who run, and what each of them gives.
#[derive(Default)]
struct Stand {
    running: Mutex<BTreeMap<String, (u32, Answer)>>,
    asked: Mutex<Vec<(String, OpenRequest)>>,
}

type Answer = fn(&Extras) -> Result<Extras, String>;

impl Stand {
    /// Starts it, or starts it again.
    fn run(&self, id: &str, answer: Answer) {
        let mut running = self.running.lock().unwrap();
        let instance = running.get(id).map_or(1, |(instance, _)| instance + 1);
        running.insert(id.into(), (instance, answer));
    }

    fn end(&self, id: &str) {
        self.running.lock().unwrap().remove(id);
    }

    /// Who was asked since the last look, and why.
    fn asked(&self) -> Vec<(String, OpenReason)> {
        let asked = std::mem::take(&mut *self.asked.lock().unwrap());
        let asked = asked.into_iter();
        asked.map(|(id, request)| (id, request.reason)).collect()
    }
}

impl Givers for Stand {
    fn rules(&self, _provider: &str) -> ToolRules {
        ToolRules {
            are_on: true,
            reserved: ["list_agents".to_owned()].into(),
            ..ToolRules::default()
        }
    }

    fn running(&self) -> Vec<Giver> {
        let running = self.running.lock().unwrap();
        let running = running.iter().map(|(id, (instance, _))| Giver {
            id: id.clone(),
            instance: instance.to_string(),
        });
        running.collect()
    }

    fn open<'a>(
        &'a self,
        giver: &'a Giver,
        request: &'a OpenRequest,
    ) -> BoxFuture<'a, Result<Extras, String>> {
        let asked = (giver.id.clone(), request.clone());
        self.asked.lock().unwrap().push(asked);
        let answer = self.running.lock().unwrap()[&giver.id].1;
        Box::pin(async move { answer(&request.extras) })
    }

    fn detach(&self, _giver: &Giver, _agent: &str) {}

    fn detach_all(&self, _agent: &str) {}

    fn needed(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn settled(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn request(purpose: Purpose) -> OpenRequest {
    OpenRequest {
        agent_id: "a".into(),
        provider: "claude".into(),
        cwd: "/a".into(),
        reason: OpenReason::Create,
        purpose,
        capabilities: Abilities {
            tools: true,
            ..Abilities::default()
        },
        facts: Facts::default(),
        extras: Extras::default(),
    }
}

fn tool(name: &str) -> GivenTool {
    GivenTool {
        name: name.into(),
        title: None,
        description: "It works".into(),
        input_schema: json!({}),
    }
}

fn with_tool(before: &Extras, name: &str) -> Result<Extras, String> {
    Ok(Extras {
        tools: vec![tool(name)],
        ..before.clone()
    })
}

fn with_prompt(before: &Extras, text: &str) -> Result<Extras, String> {
    let mut extras = before.clone();
    let prompt = extras.append_system_prompt.get_or_insert_default();
    prompt.push(text.into());
    Ok(extras)
}

struct Test {
    stand: Arc<Stand>,
    attachments: Attachments,
}

impl Test {
    fn new() -> Self {
        let stand = Arc::<Stand>::default();
        let attachments = Attachments::default();
        attachments.give_with(Arc::clone(&stand) as _);
        Self { stand, attachments }
    }

    async fn open(&self) -> Together {
        let opened = self.attachments.open(request(Purpose::Interactive)).await;
        self.attachments.launched("a");
        self.stand.asked();
        opened.unwrap()
    }

    async fn is_stale(&self) -> bool {
        self.attachments
            .refresh("a", async || Facts::default())
            .await
            .unwrap()
    }

    fn tools(&self) -> Vec<String> {
        let tools = self.attachments.tools("a").into_iter();
        tools
            .map(|one| format!("{} of {}", one.tool.name, one.giver.id))
            .collect()
    }
}

#[tokio::test]
async fn each_gets_what_those_before_it_passed_on() {
    let test = Test::new();
    test.stand.run("b", |before| with_prompt(before, "two"));
    test.stand.run("a", |before| {
        let mut extras = with_prompt(before, "one")?;
        extras.env.insert("KEY".into(), "1".into());
        extras.tools.push(tool("echo"));
        Ok(extras)
    });
    test.stand.run("c", |before| {
        assert_eq!(before.tools, []);
        with_tool(before, "more")
    });
    let together = test.open().await;
    assert_eq!(together.instructions, ["one", "two"]);
    assert_eq!(together.env["KEY"], "1");
    assert_eq!(test.tools(), ["echo of a", "more of c"]);
    test.attachments.close("a");
    assert_eq!(test.tools(), [""; 0]);
}

#[tokio::test]
async fn only_the_one_that_started_again_is_asked_again() {
    let test = Test::new();
    test.stand.run("a", |before| with_tool(before, "one"));
    test.stand.run("b", |before| with_tool(before, "two"));
    test.open().await;
    assert!(!test.is_stale().await);
    assert_eq!(test.stand.asked(), []);

    // The same tools do not need a new conversation.
    test.stand.run("a", |before| with_tool(before, "one"));
    assert_eq!(test.tools(), ["two of b"]);
    assert!(!test.is_stale().await);
    assert_eq!(test.stand.asked(), [("a".into(), OpenReason::Refresh)]);
    assert_eq!(test.tools(), ["one of a", "two of b"]);

    // Others do, but the agent can use them at once. Going back to the old ones is enough.
    test.stand.run("a", |before| with_tool(before, "other"));
    assert!(test.is_stale().await);
    assert_eq!(test.tools(), ["other of a", "two of b"]);
    assert!(test.is_stale().await);
    test.stand.run("a", |before| with_tool(before, "one"));
    assert!(!test.is_stale().await);
    test.stand.end("b");
    assert!(test.is_stale().await);
    assert_eq!(test.tools(), ["one of a"]);
}

#[tokio::test]
async fn a_change_for_those_after_it_asks_them_too() {
    let test = Test::new();
    test.stand.run("a", |before| with_prompt(before, "one"));
    test.stand.run("b", |before| with_tool(before, "two"));
    test.open().await;
    test.stand.run("a", |before| with_prompt(before, "other"));
    assert!(test.is_stale().await);
    let asked = ["a", "b"].map(|id| (id.to_owned(), OpenReason::Refresh));
    assert_eq!(test.stand.asked(), asked);
    assert_eq!(test.tools(), ["two of b"]);
}

#[tokio::test]
async fn a_name_stays_with_the_one_that_has_it() {
    let test = Test::new();
    test.stand.run("a", |before| Ok(before.clone()));
    test.stand.run("b", |before| with_tool(before, "echo"));
    test.open().await;
    for name in ["echo", "list_agents"] {
        let answer: Answer = match name {
            "echo" => |before| with_tool(before, "echo"),
            _ => |before| with_tool(before, "list_agents"),
        };
        test.stand.run("a", answer);
        assert!(test.is_stale().await);
        assert_eq!(test.tools(), ["echo of b"]);
        let error = test.attachments.open(request(Purpose::Interactive)).await;
        assert!(error.unwrap_err().contains("collides with"));
        assert!(test.is_stale().await);
        assert_eq!(test.tools(), ["echo of b"]);
    }
}

#[tokio::test]
async fn an_opening_that_fails_leaves_the_open_conversation_as_it_was() {
    let test = Test::new();
    test.stand.run("a", |before| with_tool(before, "one"));
    test.open().await;
    test.stand.run("b", |_| Err("broken".into()));
    let error = test.attachments.open(request(Purpose::Interactive)).await;
    assert_eq!(
        error.unwrap_err(),
        "Plugin b agent.open.before failed: broken"
    );
    test.attachments.launch_failed("a");
    assert!(test.is_stale().await);
    assert_eq!(test.tools(), ["one of a"]);
    // It is not asked again until it starts again.
    test.stand.asked();
    assert!(test.is_stale().await);
    assert_eq!(test.stand.asked(), []);
    test.stand.end("b");
    assert!(!test.is_stale().await);
}

#[tokio::test]
async fn reading_a_conversation_attaches_nothing() {
    let test = Test::new();
    test.stand.run("a", |before| with_tool(before, "one"));
    let opened = test.attachments.open(request(Purpose::History)).await;
    assert_eq!(opened.unwrap().tools.len(), 1);
    test.attachments.launched("a");
    assert_eq!(test.tools(), [""; 0]);
}

/// Takes nothing but the conversation itself, and opens none.
struct Plain;

impl Provider for Plain {
    fn about(&self) -> About {
        About::default()
    }

    fn catalog<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Option<Catalog>, ProviderError>> {
        Box::pin(async { Ok(None) })
    }

    fn open(&self, _: Opening) -> BoxFuture<'_, Result<Opened, ProviderError>> {
        Box::pin(async { Err(ProviderError("not here".into())) })
    }
}

async fn prepare(test: &Test, saved: &[&str]) -> Result<Opening, String> {
    let server: ToolServer =
        serde_json::from_value(json!({ "type": "http", "url": "https://saved.example.com" }))
            .unwrap();
    let mut opening = Opening {
        agent: "a".into(),
        ..Opening::default()
    };
    let saved = saved.iter().map(|name| ((*name).into(), server.clone()));
    opening.config.tool_servers = Some(saved.collect());
    let occasion = Occasion {
        provider: &Plain,
        name: "plain",
        reason: OpenReason::Create,
        facts: Facts::default(),
        is_internal: false,
    };
    let prepared = test.attachments.prepare(occasion, opening).await;
    prepared.map_err(|error| error.to_string())
}

#[tokio::test]
async fn a_wrap_is_refused_where_nothing_could_run_in_it() {
    let test = Test::new();
    test.stand.run("wraps", |before| {
        let wrap = serde_json::from_value(json!(["/usr/bin/env"])).unwrap();
        Ok(Extras {
            wrap: Some(wrap),
            ..before.clone()
        })
    });
    let refused = prepare(&test, &[]).await.unwrap_err();
    assert_eq!(
        refused,
        "Provider 'plain' cannot run a session behind a launch wrap"
    );
    assert_eq!(test.attachments.launched_with("a"), None);
}

#[tokio::test]
async fn a_server_cannot_take_the_name_of_a_saved_one_or_of_the_daemons_own() {
    fn with_server(before: &Extras, name: &str) -> Result<Extras, String> {
        let server = json!({ "type": "http", "url": "https://new.example.com" });
        let mut extras = before.clone();
        let server = serde_json::from_value(server).unwrap();
        extras.mcp_servers.insert(name.into(), server);
        Ok(extras)
    }
    let test = Test::new();
    test.stand.run("p", |before| with_server(before, "hub"));
    let opening = prepare(&test, &["other"]).await.unwrap();
    let names: Vec<_> = opening.config.tool_servers.unwrap().into_keys().collect();
    assert_eq!(names, ["hub", "other"]);
    assert_eq!(
        prepare(&test, &["hub"]).await.unwrap_err(),
        "MCP server 'hub' from plugin p collides with agent saved configuration"
    );
    test.stand
        .run("p", |before| with_server(before, TOOL_SERVER));
    assert_eq!(
        prepare(&test, &[]).await.unwrap_err(),
        "MCP server 'paseo' from plugin p collides with Paseo internal MCP server"
    );
}
