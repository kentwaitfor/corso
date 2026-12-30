//! Installs, turns on and off and removes plugins, with the real compiler and the real Node program.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use corso_config::Settings;
use corso_events::{Event, EventBus};
use corso_plugins::messages::{Content, Frame, OfSubscription};
use corso_plugins::service::{Plugins, Setup, ToolAnswer};
use corso_plugins::sessions::{Connection, NotAttached, PluginId, Server};
use corso_plugins::sources::Sources;
use corso_protocol::{PluginStatus, TunnelExposureState as State, TunnelProviderAvailability};
use corso_system::files::TestFolder;
use corso_tunnels::{Tunnels, Wish};
use futures_util::future::BoxFuture;
use serde_json::json;
use tokio::sync::mpsc;

/// Lets every plugin in, and tells it nothing more.
struct Stub;

impl Server for Stub {
    fn notify(&self, _: corso_events::PluginNotice) -> bool {
        true
    }

    fn providers_changed(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn attach(&self, _: &PluginId) -> Result<Connection, NotAttached> {
        let (to_daemon, mut from_plugin) = mpsc::unbounded_channel();
        let (to_plugin, from_daemon) = mpsc::channel(1);
        let closed = tokio::spawn(async move {
            let info = json!({"status": "server_info", "serverId": "s", "hostname": "h", "version": "0.22.4", "features": {}});
            let welcome =
                json!({"type": "session", "message": {"type": "status", "payload": info}});
            while from_plugin.recv().await.is_some() {
                let welcome = Frame::Text(welcome.to_string());
                let _ = to_plugin.send(welcome).await;
            }
        });
        Ok(Connection {
            to_daemon,
            from_daemon,
            closed,
        })
    }
}

struct Test {
    plugins: Arc<Plugins>,
    settings: Arc<Settings>,
    updates: Arc<EventBus>,
    tunnels: Arc<Tunnels>,
    folder: TestFolder,
}

impl Test {
    async fn new() -> Self {
        let folder = TestFolder::new();
        let file = folder.0.join("config.json");
        let saved = json!({ "version": 1, "pluginsEnabled": true });
        std::fs::write(&file, saved.to_string()).unwrap();
        let settings = Arc::new(Settings::new(file, &saved, String::new()));
        let updates = Arc::<EventBus>::default();
        let tunnels = Arc::new(Tunnels::new(vec![], Arc::clone(&updates)));
        let plugins = Plugins::new(Setup {
            version: "0.22.4".into(),
            user_home: folder.0.clone(),
            settings_folder: folder.0.join("plugin-settings"),
            sources: Sources::open(&folder.0, Default::default()).unwrap(),
            built_in: vec![PluginId::new("built-in")],
            settings: Arc::clone(&settings),
            server: Arc::new(Stub),
            updates: Arc::clone(&updates),
            tunnels: Arc::clone(&tunnels),
            providers: Arc::default(),
        });
        plugins.start().await.unwrap();
        Self {
            plugins,
            settings,
            updates,
            tunnels,
            folder,
        }
    }

    fn write(&self, id: &str, server: &str) -> PathBuf {
        let folder = self.folder.0.join(id);
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = json!({"id": id, "name": "Shown", "requirements": {"paseo": ">=0.14.0"}});
        std::fs::write(folder.join("paseo-plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(folder.join("index.server.ts"), server).unwrap();
        folder
    }

    async fn install(&self, id: &str, server: &str) -> Result<PluginStatus, String> {
        let folder = self.write(id, server);
        let installed = self.plugins.install(folder.to_str().unwrap(), None).await;
        installed.map(|it| it.status).map_err(|error| error.0)
    }

    fn printed(&self, id: &str) -> Vec<String> {
        let lines = self.plugins.logs(id).unwrap();
        lines.into_iter().map(|line| line.text).collect()
    }

    /// Without what the plugin itself printed.
    fn daemons_lines(&self, id: &str) -> Vec<String> {
        let mut lines = self.printed(id);
        lines.retain(|line| line.starts_with("[paseo]"));
        lines
    }

    async fn switch(&self, is_on: bool) {
        let patch = [("pluginsEnabled".to_owned(), is_on.into())];
        let changed = self.settings.change(patch.into_iter().collect());
        assert!(changed.await.unwrap());
        self.plugins.follow_switch();
    }

    async fn status(&self) -> PluginStatus {
        self.plugins.list().await[0].status
    }
}

const GOOD: &str = "export default () => { console.log('Hello'); return () => {}; };";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_is_installed_turned_off_and_on_and_removed() {
    let test = Test::new().await;
    let plugins = &test.plugins;
    assert_eq!(test.install("small", GOOD).await, Ok(PluginStatus::Running));
    let loaded = ["[paseo] Loading plugin", "[paseo] Plugin ready"];
    assert_eq!(test.daemons_lines("small"), loaded);
    let names = || -> Vec<_> { plugins.catalog().into_iter().map(|it| it.id).collect() };
    assert_eq!(names(), ["built-in", "small"]);
    let item = plugins.list().await.remove(0);
    assert_eq!(item.name.as_deref(), Some("Shown"));

    let again = test.install("small", GOOD).await.unwrap_err();
    let taken = "Plugin ID \"small\" is already configured; choose another ID with --id";
    assert_eq!(again, taken);
    let reserved = test.install("built-in", GOOD).await.unwrap_err();
    assert!(reserved.ends_with("is reserved for a built-in plugin"));

    let folder = test.folder.0.join("small");
    let bad = plugins.install(folder.to_str().unwrap(), Some("../up".into()));
    let bad = bad.await.unwrap_err();
    assert_eq!(bad.to_string(), "Invalid plugin ID: ../up");
    let from = |place, id: &str| plugins.install_from(place, Some(id.into()), None);
    let twin = from("~/.:small", "twin").await.unwrap();
    assert_eq!(twin.path, folder.to_str().unwrap());
    plugins.remove("twin").await.unwrap();
    let missing = from("~/none", "twin").await.unwrap_err();
    assert!(
        missing
            .to_string()
            .starts_with("Plugin directory does not exist: ")
    );

    let off = plugins.disable("small").await.unwrap();
    assert_eq!((off.enabled, off.status), (false, PluginStatus::Disabled));
    assert_eq!(names(), ["built-in"]);
    let stopped = ["[paseo] Stopping plugin", "[paseo] Plugin stopped"];
    assert_eq!(test.daemons_lines("small")[2..], stopped);
    // It comes another way than the news that the plugin is ready, so either can be first.
    let own = test.printed("small");
    assert_eq!(own.iter().filter(|line| *line == "Hello").count(), 1);
    let off = plugins.reload("small").await.unwrap_err();
    assert_eq!(off.to_string(), "Plugin is disabled: small");
    let on = plugins.enable("small").await.unwrap();
    assert_eq!(on.status, PluginStatus::Running);

    let own = test.folder.0.join("plugin-settings/small");
    std::fs::create_dir_all(&own).unwrap();
    plugins.remove("small").await.unwrap();
    assert!(!own.exists() && test.folder.0.join("small").exists());
    assert_eq!(plugins.list().await, []);
    let gone = plugins.logs("small").unwrap_err();
    assert_eq!(gone.to_string(), "Plugin is not configured: small");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_that_fails_says_why_until_it_is_right() {
    let test = Test::new().await;
    let bad = "export default () => { throw new Error('Not today'); };";
    let failed = test.install("small", bad).await;
    assert_eq!(failed, Err("Not today".into()));
    // It is installed all the same.
    let item = test.plugins.list().await.remove(0);
    assert_eq!(item.status, PluginStatus::Failed);
    assert_eq!(item.error.as_deref(), Some("Not today"));
    let last = test.printed("small").pop().unwrap();
    assert_eq!(last, "[paseo] Plugin failed to load: Not today");

    let (tell, mut news) = mpsc::unbounded_channel();
    test.updates.listen(move |update| match &**update {
        Event::Plugin(id) => tell.send(id.clone()).is_ok(),
        _ => true,
    });
    let ends = "export default () => { setTimeout(() => process.exit(1), 300); return () => {}; };";
    test.write("small", ends);
    let item = test.plugins.reload("small").await.unwrap();
    assert_eq!((item.status, item.error), (PluginStatus::Running, None));
    // Once for the start and once for the end.
    for _ in 0..2 {
        let next = tokio::time::timeout(Duration::from_secs(10), news.recv());
        assert_eq!(next.await.unwrap().as_deref(), Some("small"));
    }
    let item = test.plugins.list().await.remove(0);
    assert_eq!(item.status, PluginStatus::Failed);
    let exited = "Plugin process exited: small";
    assert_eq!(item.error.as_deref(), Some(exited));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_that_is_turned_off_while_it_starts_does_not_run() {
    let test = Test::new().await;
    test.install("small", GOOD).await.unwrap();
    test.plugins.disable("small").await.unwrap();
    let (on, off) = tokio::join!(test.plugins.enable("small"), async {
        while !test
            .printed("small")
            .ends_with(&["[paseo] Loading plugin".into()])
        {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        test.plugins.disable("small").await
    });
    assert_eq!(on.unwrap_err().to_string(), "Plugin start cancelled: small");
    assert_eq!(off.unwrap().status, PluginStatus::Disabled);
    assert_eq!(test.plugins.catalog().len(), 1);
    // The other way round it runs.
    test.plugins.enable("small").await.unwrap();
    let (off, on) = tokio::join!(test.plugins.disable("small"), test.plugins.enable("small"));
    assert_eq!(off.unwrap().id, on.unwrap().id);
    assert_eq!(test.status().await, PluginStatus::Running);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn the_switch_for_all_plugins_stops_and_starts_them() {
    let test = Test::new().await;
    test.install("small", GOOD).await.unwrap();
    test.switch(false).await;
    // It is gone at once, and not only when its process has ended.
    assert_eq!(test.plugins.catalog().len(), 1);
    assert_eq!(test.status().await, PluginStatus::Disabled);
    test.switch(true).await;
    let settles = async {
        while test.status().await != PluginStatus::Running {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, settles).await.unwrap();
    let printed = test.daemons_lines("small");
    let started = ["[paseo] Loading plugin", "[paseo] Plugin ready"];
    let stopped = ["[paseo] Stopping plugin", "[paseo] Plugin stopped"];
    assert_eq!(printed, [started, stopped, started].concat());
    test.plugins.stop().await;
    assert_eq!(test.plugins.catalog().len(), 1);
    let refused = test.plugins.reload("small").await.unwrap_err();
    assert_eq!(refused.to_string(), "Plugin start cancelled: small");
}

/// Has the provider "first", and does what the slug of a tunnel says.
const TUNNELS: &str = r#"
    export default (server) => {
        const add = (id) => server.registerTunnelProvider({
            id, label: id,
            status: async () => ({ status: "available", detail: id }),
            open: async (target, { report, signal }) => {
                report({ type: "ready", url: `https://${target.id}.test` });
                if (target.slug === "swap") { remove(); add("second"); }
                if (target.slug === "exit") setTimeout(() => process.exit(1), 200);
                await new Promise((done) => signal.addEventListener("abort", done, { once: true }));
            },
        });
        const remove = add("first");
        return () => {};
    };
"#;

/// With one thread, the installation begins before anything that the switch leaves for later.
#[tokio::test]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_runs_that_is_installed_right_after_plugins_are_turned_on() {
    let test = Test::new().await;
    test.switch(false).await;
    test.switch(true).await;
    assert_eq!(test.install("small", GOOD).await, Ok(PluginStatus::Running));
    test.plugins.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_changes_its_tunnel_providers_and_ends_with_a_tunnel_open() {
    let test = Test::new().await;
    let tunnels = &test.tunnels;
    let (tell, mut news) = mpsc::unbounded_channel();
    test.updates.listen(move |update| match &**update {
        Event::Tunnel(tunnel) => tell.send((**tunnel).clone()).is_ok(),
        _ => true,
    });
    let open = async |id: &str, provider: &str, slug: &str| {
        let wish = Wish {
            id: Some(id.into()),
            provider: provider.into(),
            host: "127.0.0.1".into(),
            port: 80,
            label: None,
            slug: Some(slug.into()),
        };
        tunnels.open(wish, std::future::pending()).await
    };
    let names = async || {
        let all = tunnels.providers().await.into_iter();
        all.map(|it| it.id).collect::<Vec<_>>()
    };
    let mut ends = async |id: &str| {
        let next = async {
            loop {
                let tunnel = news.recv().await.unwrap();
                if tunnel.id == id && [State::Closed, State::Error].contains(&tunnel.state) {
                    break (tunnel.state, tunnel.error);
                }
            }
        };
        let limit = Duration::from_secs(10);
        tokio::time::timeout(limit, next).await.unwrap()
    };
    test.install("small", TUNNELS).await.unwrap();
    let mut first = tunnels.providers().await;
    let first = first.remove(0);
    assert_eq!((&*first.id, &*first.plugin_id), ("first", "small"));
    assert!(matches!(
        first.availability,
        TunnelProviderAvailability::Available(_)
    ));

    // Its tunnel closes, because the provider that opened it is gone.
    open("one", "first", "swap").await.unwrap();
    assert_eq!(ends("one").await, (State::Closed, None));
    assert_eq!(names().await, ["second"]);
    let gone = open("two", "first", "").await.unwrap_err();
    assert_eq!(gone.to_string(), "Unknown tunnel provider: first");

    // Two plugins cannot have the same provider.
    let twin = TUNNELS.replace("\"first\"", "\"second\"");
    let taken = "Tunnel provider \"second\" is already registered";
    assert_eq!(test.install("twin", &twin).await, Err(taken.into()));
    test.plugins.disable("twin").await.unwrap();
    assert_eq!(names().await, ["second"]);

    open("three", "second", "exit").await.unwrap();
    let exited = Some("Plugin process exited: small".into());
    assert_eq!(ends("three").await, (State::Error, exited));
    let settles = async {
        while !names().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let limit = Duration::from_secs(10);
    tokio::time::timeout(limit, settles).await.unwrap();
}

/// It says how many follow it, and answers bytes with the same bytes.
const CALLED: &str = r#"
import { defineRpc, defineSettings, defineSubscription } from "@getpaseo/plugin";
import { z } from "zod";

const bytes = z.instanceof(Uint8Array);
export default (server) => {
  let followers = 0;
  server.registerSettings(defineSettings({ id: "looks", scope: "host", version: 1, schema: z.object({ dark: z.boolean().default(true) }) }));
  server.handle(defineRpc({ name: "echo", input: bytes, output: bytes }), (input) => input);
  server.handle(defineRpc({ name: "followers", input: z.object({}), output: z.number() }), () => followers);
  server.handle(defineRpc({ name: "never", input: z.object({}), output: z.null() }), () => new Promise(() => {}));
  server.handle(defineSubscription({ name: "ticks", input: z.object({}), event: z.union([bytes, z.number()]) }), (_, { push, signal }) => {
    followers += 1;
    signal.addEventListener("abort", () => { followers -= 1; });
    void push(1);
    void push(new Uint8Array([2]));
    return () => {};
  });
  return () => {};
};
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_is_called_and_followed_until_it_stops() {
    let test = Test::new().await;
    let plugins = &test.plugins;
    let (tell, mut changed) = mpsc::unbounded_channel();
    test.updates.listen(move |update| match &**update {
        Event::PluginSettings { plugin, settings } => {
            tell.send((plugin.clone(), settings.clone())).is_ok()
        }
        _ => true,
    });
    let empty = || Content::Json(Some(json!({})));
    let followers = async || plugins.invoke("small", "followers", empty()).await.unwrap();
    let count = |count: u8| Content::Json(Some(count.into()));
    let limit = Duration::from_secs(10);
    test.install("small", CALLED).await.unwrap();

    let bytes = Content::Bytes(vec![0, 255]);
    let echo = plugins.invoke("small", "echo", bytes.clone()).await;
    assert_eq!(echo.unwrap(), bytes);
    let refused = [
        ("none", "echo", "Plugin is not available: none"),
        (
            "small",
            "ticks",
            "Plugin small does not contribute RPC ticks",
        ),
    ];
    for (id, method, why) in refused {
        let error = plugins.invoke(id, method, empty()).await.unwrap_err();
        assert_eq!(error.0, why);
    }
    let error = plugins.subscribe("small", "echo", empty()).await;
    let why = "Plugin small does not contribute subscription echo";
    assert_eq!(error.unwrap_err().0, why);

    let first = plugins.subscribe("small", "ticks", empty()).await.unwrap();
    let mut second = plugins.subscribe("small", "ticks", empty()).await.unwrap();
    assert_eq!(followers().await, count(2));
    drop(first);
    assert_eq!(followers().await, count(1));
    assert_eq!(second.next().await, OfSubscription::Event(count(1)));
    let two = OfSubscription::Event(Content::Bytes(vec![2]));
    assert_eq!(second.next().await, two);

    let wish = json!({"revision": "missing", "values": {"dark": false}});
    let wish = Content::Json(Some(wish));
    let method = "settings.looks.write";
    plugins.invoke("small", method, wish).await.unwrap();
    let news = tokio::time::timeout(limit, changed.recv()).await.unwrap();
    assert_eq!(news, Some(("small".into(), "looks".into())));

    // Whoever waits for the plugin hears at once that it was stopped.
    let (waits, stopped) = tokio::join!(plugins.invoke("small", "never", empty()), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        plugins.disable("small").await
    });
    stopped.unwrap();
    let why = "Plugin stopped: small";
    assert_eq!(waits.unwrap_err().0, why);
    let over = tokio::time::timeout(limit, second.next()).await.unwrap();
    assert_eq!(over, OfSubscription::Over(Some(why.into())));
}

/// Writes down what it hears, and takes its time.
const HOOKED: &str = r#"
export default (server) => {
  server.addHook("workspace.create.after", async ({ workspace }) => {
    await new Promise((done) => setTimeout(done, 300));
    console.log("heard of " + workspace.id);
  });
  server.addHook("workspace.archive.before", ({ workspace }, { signal }) => {
    if (workspace.id === "quick") return { warnings: [{ message: "Careful", code: "mine" }] };
    console.log("looks");
    return new Promise((_, fail) => signal.addEventListener("abort", () => {
      console.log("gives up");
      fail(new Error("over"));
    }));
  });
  return () => {};
};"#;

#[tokio::test]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_hears_of_what_happens_and_warns() {
    let test = Test::new().await;
    let plugins = &test.plugins;
    let limit = Duration::from_secs(10);
    assert!(!plugins.has_hook("workspace.create.after"));
    test.install("small", HOOKED).await.unwrap();
    assert!(plugins.has_hook("workspace.create.after"));
    assert!(!plugins.has_hook("agent.turn.before"));

    let workspace = |id: &str| json!({"id": id});
    let event = json!({"workspace": workspace("one")});
    plugins.tell_hook("workspace.create.after", &event);
    let done = tokio::time::timeout(limit, plugins.hooks_are_done()).await;
    done.unwrap();
    let said = async |text: &str| {
        let is_there = || {
            let lines = plugins.logs("small").unwrap();
            lines.iter().any(|line| line.text == text)
        };
        while !is_there() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(limit, said("heard of one"))
        .await
        .unwrap();

    let warnings = plugins.archive_warnings(workspace("quick")).await;
    let warnings = serde_json::to_value(warnings).unwrap();
    let by = json!({"id": "small", "name": "Shown"});
    let expected = json!([{"message": "Careful", "code": "mine", "plugin": by}]);
    assert_eq!(warnings, expected);

    // The plugin hears that nobody waits any more.
    tokio::select! {
        warnings = plugins.archive_warnings(workspace("slow")) => panic!("{warnings:?}"),
        () = said("looks") => {}
    }
    tokio::time::timeout(limit, said("gives up")).await.unwrap();
}

/// Its tool tells what it gets, or works until nobody waits for it.
const TOOL: &str = r#"
import { z } from "zod";
import { defineAgentTool } from "@getpaseo/plugin/server";
const tool = defineAgentTool({
  name: "echo", description: "Echo", input: z.object({ text: z.string() }),
  async execute(input, { agent, signal }) {
    if (input.text === "throw") throw new Error("As asked");
    if (input.text === "wait") {
      console.log("It waits");
      await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
      console.log("It stops");
    }
    return { text: input.text + " for " + agent.id, structuredContent: { said: input.text } };
  },
});
export default function contribute(server) {
  server.addHook("agent.open.before", async ({ request }) => ({ ...request, tools: [...request.tools, tool] }));
  return () => {};
}"#;

#[tokio::test]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn an_agent_uses_the_tools_of_a_plugin_until_it_closes() {
    let test = Test::new().await;
    test.install("tools", TOOL).await.unwrap();
    test.install("others", "export default () => () => {};")
        .await
        .unwrap();
    let openers = test.plugins.openers();
    let [(id, key)] = &*openers else {
        panic!("{openers:?}")
    };
    let (id, key) = (id.to_string(), *key);
    let request = json!({
        "agentId": "a", "workspaceId": null, "provider": "codex", "cwd": "/a", "reason": "create",
        "purpose": "interactive", "title": null, "background": false, "labels": {}, "metadata": {},
        "capabilities": { "tools": true, "disabledTools": [], "appendSystemPrompt": true, "mcpServers": true },
        "tools": [], "env": {}, "mcpServers": {},
    });
    let opened = test.plugins.before_open(&id, key, &request).await.unwrap();
    assert_eq!(opened["tools"][0]["name"], "echo");

    let agent = json!({
        "id": "a", "workspaceId": null, "parentAgentId": null, "provider": "codex", "cwd": "/a",
        "title": null, "metadata": {}, "background": false,
    });
    let call = |text: &'static str| {
        let (plugins, id, agent) = (Arc::clone(&test.plugins), id.clone(), agent.clone());
        async move {
            let input = json!({ "text": text });
            plugins.call_tool(&id, key, agent, "echo", input).await
        }
    };
    let answer = call("hello").await;
    assert_eq!(answer.text.as_deref(), Some("hello for a"), "{answer:?}");
    assert_eq!(answer.structured_content, Some(json!({ "said": "hello" })));
    assert_eq!(call("throw").await, ToolAnswer::failed("As asked".into()));

    let printed = async |line: &str| {
        while !test.printed("tools").iter().any(|printed| printed == line) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waiting = tokio::spawn(call("wait"));
    printed("It waits").await;
    waiting.abort();
    printed("It stops").await;

    test.plugins.detach_tools(None, "a");
    assert_eq!(call("hello").await.is_error, Some(true));

    // The next start has another number, and nothing is asked of it in the name of this one.
    test.plugins.reload(&id).await.unwrap();
    test.plugins.restarts_are_done().await;
    assert_ne!(test.plugins.openers()[0].1, key);
    let gone = ToolAnswer::failed("Plugin is not available: tools".into());
    assert_eq!(call("hello").await, gone);
}
