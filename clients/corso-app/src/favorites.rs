//! Brings the favorite models that an older Paseo kept on this device to each daemon, as profiles.

use std::time::Duration;

use corso_client::State;
use corso_composer::LastUsed;
use corso_composer::profiles::Favorites;
use corso_network::{Client, Status};
use corso_protocol::ProviderSnapshotEntry;
use corso_ui::storage::{Storage, storage};
use gpui::{App, AsyncApp, FutureExt, Task};

use crate::say;

/// As long as Paseo asks again for a catalog that still loads.
const CATALOG_WAIT: Duration = Duration::from_millis(7850);

/// Tries it with each connection until it is done, as long as the task is kept.
pub(crate) fn bring(client: &Client, server: &str, cx: &App) -> Task<()> {
    let (client, storage) = (client.clone(), storage(cx));
    let marker = Favorites::marker(server);
    cx.spawn(async move |cx| {
        while client.until(is_here).await.is_some() {
            if can_keep(&client.status()) {
                match bring_once(&client, &*storage, &marker, cx).await {
                    Ok(()) => break,
                    Err(why) => say(&format!("The favorite models are no profiles yet: {why}")),
                }
            }
            if client.until(|status| !is_here(status)).await.is_none() {
                break;
            }
        }
    })
}

fn is_here(status: &Status) -> bool {
    status.state == State::Connected && status.server.is_some()
}

fn can_keep(status: &Status) -> bool {
    let server = status.server.as_ref();
    server.is_some_and(|own| own.can("agentProfiles") && own.can("agentConfigApply"))
}

async fn bring_once(
    client: &Client,
    storage: &dyn Storage,
    marker: &str,
    cx: &AsyncApp,
) -> Result<(), String> {
    if storage.read(marker).as_deref() == Some(Favorites::DONE) {
        return Ok(());
    }
    let last = LastUsed::read(storage.read(LastUsed::NAME).as_deref());
    if let Some(favorites) = Favorites::of(&last) {
        let catalog = catalog(client, &favorites);
        let catalog = catalog.with_timeout(CATALOG_WAIT, cx.background_executor());
        let providers = catalog.await.map_err(|_| "the providers still load")??;
        // Only settings that are known can be changed.
        let mut settings = client.daemon_config();
        let mut shown = Some(settings.shown());
        while shown.ok_or("the app closes")?.config.is_none() {
            shown = settings.changed().await;
        }
        let written = client
            .change_daemon_config(move |config| favorites.add_to(config, &providers))
            .await;
        written.map_err(|why| why.to_string())?;
    }
    storage.write(marker, Favorites::DONE);
    Ok(())
}

async fn catalog(
    client: &Client,
    favorites: &Favorites,
) -> Result<Vec<ProviderSnapshotEntry>, String> {
    let mut providers = client.providers(None);
    while let Some(told) = providers.changed().await {
        let told = told.map_err(|why| why.to_string())?;
        if !favorites.wait_for(&told) {
            return Ok(told.to_vec());
        }
    }
    Err("the app closes".into())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use corso_hosts::{Connection, Direct, Endpoint, Reached, ServerId};
    use futures_util::{SinkExt, StreamExt};
    use gpui::TestAppContext;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio::runtime::Runtime;
    use tokio::sync::mpsc;
    use tokio_tungstenite::accept_async;

    use super::*;
    use crate::windows::tests::{open, start};

    /// A made-up daemon that tells which profiles it gets. It is gone when it gets some the first
    /// time, and takes them the second time.
    async fn serve(listener: TcpListener, written: mpsc::UnboundedSender<Value>) {
        let mut config = json!({
            "mcp": { "injectIntoAgents": true },
            "browserTools": { "enabled": false },
            "providers": {},
            "metadataGeneration": { "providers": [] },
            "autoArchiveAfterMerge": false,
            "enableTerminalAgentHooks": false,
            "appendSystemPrompt": "",
        });
        let models = json!([{ "provider": "claude", "id": "opus", "label": "Opus" }]);
        let entry = json!([{
            "provider": "claude", "status": "ready", "enabled": true, "models": models,
        }]);
        for takes in [false, true] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            socket.next().await.unwrap().unwrap();
            let say = |kind: &str, payload: Value| {
                let message = json!({ "type": kind, "payload": payload });
                json!({ "type": "session", "message": message }).to_string()
            };
            let features = json!({
                "agentProfiles": true, "agentConfigApply": true, "providersSnapshot": true,
            });
            let info = json!({ "status": "server_info", "serverId": "one", "features": features });
            socket.send(say("status", info).into()).await.unwrap();
            while let Some(Ok(said)) = socket.next().await {
                let said: Value = serde_json::from_slice(&said.into_data()).unwrap_or_default();
                let asked = &said["message"];
                let id = &asked["requestId"];
                let answer = match asked["type"].as_str().unwrap_or_default() {
                    "session.events.set_subscription.request" => say(
                        "session.events.set_subscription.response",
                        json!({ "requestId": id, "subscriptionId": id }),
                    ),
                    "get_daemon_config_request" => say(
                        "get_daemon_config_response",
                        json!({ "requestId": id, "config": config }),
                    ),
                    "get_providers_snapshot_request" => say(
                        "get_providers_snapshot_response",
                        json!({
                            "requestId": id, "entries": entry,
                            "generatedAt": "2026-01-01T00:00:00.000Z",
                        }),
                    ),
                    "set_daemon_config_request" => {
                        let profiles = &asked["config"]["agentProfiles"];
                        let _ = written.send(profiles.clone());
                        if !takes {
                            break;
                        }
                        config["agentProfiles"] = profiles.clone();
                        say(
                            "set_daemon_config_response",
                            json!({ "requestId": id, "config": config }),
                        )
                    }
                    _ => continue,
                };
                socket.send(answer.into()).await.unwrap();
            }
        }
    }

    #[test]
    fn a_daemon_that_was_lost_gets_the_favorites_with_the_next_connection() {
        let network = Runtime::new().unwrap();
        let _guard = network.enter();
        let listener = network.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, mut written) = mpsc::unbounded_channel();
        network.spawn(serve(listener, sender));

        let mut app = TestAppContext::single();
        app.executor().allow_parking();
        let kept = start(&mut app);
        let storage = kept.storage.clone();
        let favorites = json!({ "favoriteModels": [{ "provider": "claude", "modelId": "opus" }] });
        storage.write(LastUsed::NAME, &favorites.to_string());
        kept.hosts.update(&mut app, |hosts, cx| {
            let found = Reached {
                server_id: ServerId::new("one").unwrap(),
                label: None,
                connection: Connection::Tcp(Direct {
                    endpoint: Endpoint::read(&format!("127.0.0.1:{port}")).unwrap(),
                    use_tls: false,
                }),
                password: None,
            };
            hosts.change(|hosts, now| hosts.keep(found, now), cx);
        });
        let _window = open(&kept, &mut app);
        let marker = Favorites::marker("one");
        let mut told = Vec::new();
        let start = Instant::now();
        while storage.read(&marker).is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "only {told:?}");
            std::thread::sleep(Duration::from_millis(5));
            app.run_until_parked();
            while let Ok(profiles) = written.try_recv() {
                told.push(profiles);
                assert!(told.len() > 1 || storage.read(&marker).is_none());
            }
        }
        let opus = json!([{
            "id": "legacy_favorite:claude:opus", "name": "Opus", "provider": "claude",
            "model": "opus",
        }]);
        assert_eq!(told, [opus.clone(), opus]);
        assert_eq!(storage.read(&marker).as_deref(), Some(Favorites::DONE));
        // An older Paseo may still read them.
        assert!(storage.read(LastUsed::NAME).unwrap().contains("opus"));
    }
}
