//! Runs plugins in the real Node program, on Paseo's own code. The check `plugin-host` installs that first.

use std::time::Duration;

use corso_plugins::compiler::Compiler;
use corso_plugins::messages::{Content, Frame, FromPlugin, Initialize, Ready, ToPlugin};
use corso_plugins::node::NodeHost;
use corso_plugins::process::{News, Process, Stream};
use corso_system::files::TestFolder;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

mod service;

/// What Paseo's compiler makes of a plugin: a function that gets `require` and gives the module.
const BUNDLE: &str = r#"(function (require) {
    const { spawn } = require("node:child_process");
    const { defineRpc } = require("@getpaseo/plugin");
    const { z } = require("zod");
    const any = (name) => defineRpc({ name, input: z.unknown(), output: z.unknown() });
    return {
        default(plugin) {
            plugin.handle(any("same"), (input) => input);
            plugin.handle(any("odd"), () => ({ half: "\ud800", date: new Date(0), gone: undefined, number: NaN }));
            plugin.handle(any("wrong"), () => { throw new Error("As asked"); });
            plugin.handle(any("files"), () => new Promise((resolve) => {
                const child = spawn("sh", ["-c", "(: <&3) 2>/dev/null && echo open || echo closed"], { stdio: ["inherit", "pipe", "inherit"] });
                child.stdout.on("data", (data) => resolve(data.toString().trim()));
            }));
            console.log("Hello from the plugin");
            return () => {};
        },
    };
})"#;

struct Plugin {
    process: Process,
    news: UnboundedReceiver<News>,
    printed: Vec<u8>,
}

impl Plugin {
    async fn next(&mut self) -> News {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(30), self.news.recv());
            match next.await.expect("nothing comes").expect("it has ended") {
                News::Printed(Stream::Stdout, text) => self.printed.extend(text),
                News::Printed(Stream::Stderr, text) => panic!("{}", String::from_utf8_lossy(&text)),
                news => return news,
            }
        }
    }

    async fn invoke(&mut self, method: &str, input: Content) -> Result<Content, String> {
        let (request, method) = ("1".into(), method.into());
        let call = ToPlugin::Invoke {
            request,
            method,
            input,
        };
        self.process.tell(call).unwrap();
        match self.next().await {
            News::Said(FromPlugin::Answer { answer, .. }) => answer,
            news => panic!("{news:?}"),
        }
    }
}

fn start(bundle: &str, folder: &TestFolder) -> Plugin {
    let host = NodeHost::find().unwrap();
    let (process, news) = Process::start(host.plugin(bundle.into())).unwrap();
    let place = folder.0.to_str().unwrap().to_owned();
    let first = Initialize {
        plugin_id: "test".into(),
        app_version: "0.22.4".into(),
        plugin_directory: place.clone(),
        settings_directory: Some(place),
    };
    process.tell(ToPlugin::Initialize(first)).unwrap();
    Plugin {
        process,
        news,
        printed: vec![],
    }
}

#[tokio::test]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_runs_on_paseos_own_code() {
    let folder = TestFolder::new();
    let mut plugin = start(BUNDLE, &folder);

    // First it becomes a client of the daemon.
    let News::Said(FromPlugin::Frame(Frame::Text(hello))) = plugin.next().await else {
        panic!("no hello")
    };
    let hello: Value = serde_json::from_str(&hello).unwrap();
    assert_eq!(
        (&hello["type"], &hello["clientId"]),
        (&json!("hello"), &json!("plugin:test"))
    );
    let info = json!({"status": "server_info", "serverId": "s", "hostname": "h", "version": "0.22.4", "features": {}});
    let welcome = json!({"type": "session", "message": {"type": "status", "payload": info}});
    let welcome = ToPlugin::Frame(Frame::Text(welcome.to_string()));
    plugin.process.tell(welcome).unwrap();
    let ready = loop {
        match plugin.next().await {
            News::Said(FromPlugin::Ready(ready)) => break ready,
            News::Said(FromPlugin::Frame(_)) => {}
            news => panic!("{news:?}"),
        }
    };
    let methods = ["files", "odd", "same", "wrong"].map(str::to_owned);
    assert_eq!(
        ready,
        Ready {
            methods: methods.into(),
            ..Ready::default()
        }
    );
    assert_eq!(
        String::from_utf8_lossy(&plugin.printed),
        "Hello from the plugin\n"
    );

    let nested = Content::Json(Some(json!({"a": [1, null, "é"]})));
    for value in [nested, Content::Bytes(vec![0, 255]), Content::Bytes(vec![])] {
        assert_eq!(plugin.invoke("same", value.clone()).await, Ok(value));
    }
    // What JSON does not have comes out as it does on Paseo's way to a client.
    let odd = plugin.invoke("odd", Content::Json(None)).await;
    let expected = json!({"half": "\u{fffd}", "date": "1970-01-01T00:00:00.000Z", "number": null});
    assert_eq!(odd, Ok(Content::Json(Some(expected))));
    let wrong = plugin.invoke("wrong", Content::Json(None)).await;
    assert_eq!(wrong, Err("As asked".into()));
    // A program that a plugin starts must not get hold of the pipe.
    let files = plugin.invoke("files", Content::Json(None)).await;
    assert_eq!(files, Ok(Content::Json(Some("closed".into()))));

    let started = tokio::time::Instant::now();
    plugin.process.stop().await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "it had to be ended by force"
    );
}

#[tokio::test]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_that_cannot_start_says_why() {
    let folder = TestFolder::new();
    let mut plugin = start("(function () { throw new Error('No') })", &folder);
    assert_eq!(
        plugin.next().await,
        News::Said(FromPlugin::Fatal("No".into()))
    );
    plugin.process.stop().await;
}

#[tokio::test]
#[ignore = "needs the Node program, which the check plugin-host installs"]
async fn a_plugin_in_typescript_is_compiled_by_paseos_compiler() {
    let folder = TestFolder::new();
    let write = |name: &str, text: &str| std::fs::write(folder.0.join(name), text).unwrap();
    let compiler = Compiler::new(NodeHost::find());
    let missing = compiler.manifest(&folder.0, "0.22.4").await.unwrap_err();
    let place = folder.0.display();
    let expected = format!("Plugin manifest is missing: {place}/paseo-plugin.json");
    assert_eq!(missing.to_string(), expected);

    let manifest = |range: &str| {
        json!({"id": "small", "name": "Small", "requirements": {"paseo": range}}).to_string()
    };
    write("paseo-plugin.json", &manifest(">=0.30.0"));
    let newer = compiler.manifest(&folder.0, "0.22.4").await.unwrap_err();
    let expected = "Plugin \"small\" requires Paseo >=0.30.0. Your daemon is 0.22.4.";
    assert!(newer.to_string().starts_with(expected), "{newer}");

    write("paseo-plugin.json", &manifest(">=0.14.0"));
    let read = compiler.manifest(&folder.0, "0.22.4").await.unwrap();
    assert_eq!((&*read.id, read.name.as_deref()), ("small", Some("Small")));
    write("index.server.ts", "import { other } from \"./other\";");
    assert!(compiler.compile(&folder.0, "0.22.4").await.is_err());
    write("index.server.ts", "export default () => () => {};");
    // Longer than the program waits for more to do.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let compiled = compiler.compile(&folder.0, "0.22.4").await.unwrap();
    assert_eq!((compiled.manifest, compiled.client_bundle), (read, None));
    assert!(
        compiled
            .server_bundle
            .unwrap()
            .starts_with("(function(require)")
    );
}
