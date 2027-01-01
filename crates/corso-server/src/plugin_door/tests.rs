use std::sync::Arc;

use corso_plugins::messages::{Content, Initialize};
use corso_plugins::node::NodeHost;
use corso_plugins::process::Launch;
use corso_plugins::running::{NotStarted, Note, Plugin};
use corso_system::files::TestFolder;
use serde_json::{Value, json};

use super::*;
use crate::describe_client::clients;
use crate::lifecycle::TerminalFate;
use crate::lists::tests::daemon;

/// Says hello, is ready once it is welcome, and passes requests on to the daemon.
const PLUGIN: &str = r#"
    use strict; use JSON::PP;
    open(my $pipe, "+<&=", 3) or die; binmode $pipe; $| = 1;
    my ($json, $asked) = (JSON::PP->new->utf8, "");
    sub get { my $n = shift; my $all = ""; while (length $all < $n) {
        sysread($pipe, $all, $n - length $all, length $all) or exit } $all }
    sub put { my $text = $json->encode(shift); syswrite($pipe, pack("NN", length $text, 0) . $text) }
    sub tell_daemon { put({ type => "paseo_frame", isBinary => JSON::PP::false, data => $json->encode(shift) }) }
    while (1) {
        my ($long, $more) = unpack("NN", get(8));
        my $message = $json->decode(get($long)); get($more);
        my $type = $message->{type};
        exit if $type eq "shutdown";
        put({ type => "fatal", error => "The daemon said goodbye" }) if $type eq "paseo_close";
        tell_daemon({ type => "hello", clientId => $ARGV[0], clientType => "cli", protocolVersion => 1 })
            if $type eq "initialize";
        if ($type eq "invoke") {
            $asked = $message->{requestId};
            tell_daemon({ type => "session", message => $message->{input} });
        }
        next if $type ne "paseo_frame";
        my $said = $json->decode($message->{data})->{message};
        put({ type => "ready", methods => ["ask"] }) if ($said->{payload}{status} // "") eq "server_info";
        put({ type => "result", requestId => $asked, output => $said }) if ($said->{payload}{requestId} // "") eq "r";
    }
"#;

struct Running {
    daemon: Arc<Daemon>,
    started: Result<Plugin, NotStarted>,
    notes: mpsc::UnboundedReceiver<Note>,
    folder: TestFolder,
}

async fn start(launch: impl FnOnce(&TestFolder) -> Launch) -> Running {
    let folder = TestFolder::new();
    let daemon = Arc::new(daemon(&folder).await);
    let first = Initialize {
        plugin_id: "tried".into(),
        app_version: "0.22.4".into(),
        plugin_directory: folder.0.to_str().unwrap().into(),
        settings_directory: None,
    };
    let door = Arc::new(PluginDoor(Arc::downgrade(&daemon)));
    let (note, notes) = mpsc::unbounded_channel();
    let started = Plugin::start(PluginId::new("tried"), launch(&folder), first, door, note);
    Running {
        started: started.await,
        daemon,
        notes,
        folder,
    }
}

fn perl(client: &str) -> impl FnOnce(&TestFolder) -> Launch {
    move |folder| {
        let file = folder.0.join("plugin.pl");
        std::fs::write(&file, PLUGIN).unwrap();
        Launch {
            program: "/usr/bin/perl".into(),
            arguments: vec![file, client.into()],
            first: None,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_asks_the_daemon_as_its_client() {
    let running = start(perl("plugin:tried")).await;
    let (daemon, plugin) = (running.daemon, running.started.unwrap());
    let ask = async |request: Value| match plugin.invoke("ask", Content::Json(Some(request))).await
    {
        Ok(Content::Json(Some(answer))) => answer,
        other => panic!("{other:?}"),
    };
    let answer = ask(json!({"type": "fetch_agents_request", "requestId": "r"})).await;
    assert_eq!(answer["type"], "fetch_agents_response");
    assert_eq!(answer["payload"]["entries"], json!([]));

    let all = daemon.sessions.all();
    let session = &all[0];
    assert_eq!(session.source(), "plugin:tried");
    // It is no client that people look for.
    assert!(clients(all.iter().map(|it| &**it), "", false).is_empty());
    let shown = &clients(all.iter().map(|it| &**it), "", true)[0];
    assert_eq!(shown.app_kind, Some(Some("plugin".into())));
    assert_eq!(shown.auth_method, Some(Some("plugin".into())));
    // It has no password that could be another one now.
    assert_eq!(daemon.sessions.cut_off(None), 0);

    plugin.stop().await;
    let mut notes = running.notes;
    while notes.recv().await != Some(Note::Ended) {}
    // Nobody waits for a plugin to come back.
    assert!(daemon.sessions.all().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_cannot_be_another_client() {
    for name in ["plugin:other", "c"] {
        let running = start(perl(name)).await;
        let refused = running.started.unwrap_err().to_string();
        assert_eq!(refused, "The daemon said goodbye", "{name}");
        assert!(running.daemon.sessions.all().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_other_client_can_be_a_plugin() {
    let folder = TestFolder::new();
    let daemon = Arc::new(daemon(&folder).await);
    let (to_daemon, from_client) = mpsc::unbounded_channel();
    let (to_client, mut from_daemon) = mpsc::channel(WAITING);
    let hello = json!({"type": "hello", "clientId": " plugin:tried", "clientType": "cli", "protocolVersion": 1});
    to_daemon.send(Frame::Text(hello.to_string())).unwrap();
    let origin = Origin {
        peer: Peer::Network,
        plugin: None,
        address: None,
        over_relay: false,
        user_agent: None,
        via: None,
        mark: marks::channel(),
    };
    let socket = PluginSocket::new(from_client, to_client);
    let stopping = daemon.stopping.follow();
    let served = serve(&daemon, socket, origin, None, CutOff::never(), stopping);
    served.await.unwrap();
    assert_eq!(from_daemon.recv().await, None);
    assert!(daemon.sessions.all().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_plugin_comes_in_while_the_daemon_stops() {
    let folder = TestFolder::new();
    let daemon = Arc::new(daemon(&folder).await);
    daemon.stopping.begin(TerminalFate::Stay);
    let refused = PluginDoor(Arc::downgrade(&daemon)).attach(&PluginId::new("p"));
    let expected = "Cannot attach plugin session while shutting down: p";
    assert_eq!(refused.unwrap_err().to_string(), expected);
}

/// The function that Paseo's compiler makes of a plugin.
const BUNDLE: &str = r#"(function (require) {
    const { defineRpc } = require("@getpaseo/plugin");
    const { z } = require("zod");
    const create = defineRpc({ name: "create", input: z.object({ path: z.string() }), output: z.unknown() });
    return {
        default(plugin) {
            plugin.handle(create, async ({ path }, { paseo }) => {
                const workspace = await paseo.workspaces.create({ source: { kind: "directory", path }, title: "From a plugin" });
                const agents = await paseo.agents.list({ page: { limit: 100 } });
                return { workspace: workspace.id, agents: agents.entries.length };
            });
            return () => {};
        },
    };
})"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Node program for plugins, see README.md"]
async fn a_typescript_plugin_makes_a_workspace_through_paseos_api() {
    let node = NodeHost::find().unwrap();
    let running = start(|_| node.plugin(BUNDLE.into())).await;
    let plugin = running.started.unwrap();
    let path = running.folder.0.join("work");
    std::fs::create_dir(&path).unwrap();
    let input = Content::Json(Some(json!({"path": path})));
    let made = match plugin.invoke("create", input).await {
        Ok(Content::Json(Some(made))) => made,
        other => panic!("{other:?}"),
    };
    assert_eq!(made["agents"], 0);
    let id = made["workspace"].as_str().unwrap();
    assert!(running.daemon.workspaces.find(id).await.is_some());
    plugin.stop().await;
}
