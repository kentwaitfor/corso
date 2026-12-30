//! The user's plugins: installing and updating them, turning them on and off, and what they print.

use std::collections::HashMap;
use std::sync::Arc;

use corso_plugins::log_tails::Line;
use corso_plugins::messages::Content;
use corso_plugins::process::Stream;
use corso_plugins::service::NotDone;
use corso_plugins::sessions::PluginId;
use corso_plugins::sources::{Identity, Outcome, Preview, Target};
use corso_protocol::*;
use corso_protocol::{SessionInboundMessage as Request, SessionOutboundMessage as Answer};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::{Reply, not_done};
use crate::outbox::Outbox;
use crate::{Daemon, plugin_calls};

macro_rules! answer {
    ($name:ident, $($rest:tt)*) => { answer!($name as $name, $($rest)*) };
    ($name:ident as $message:ident, $payload:ident { $($field:ident $(: $value:expr)?),* $(,)? }) => {
        Answer::$name(Box::new($message {
            r#type: Default::default(),
            payload: $payload { $($field $(: $value)?),* },
        }))
    };
}

/// Gives the request back if it is about something else.
pub async fn answer(
    daemon: &Arc<Daemon>,
    request: Request,
    text: &str,
    outbox: &Outbox,
) -> Result<Reply, Request> {
    let plugins = &daemon.plugins;
    let answered = match request {
        Request::PluginListRequest(it) => {
            let (request_id, plugins) = (it.request_id, plugins.list().await);
            Ok(answer!(
                PluginListResponse,
                PluginListResponsePayload {
                    request_id,
                    plugins
                }
            ))
        }
        Request::PluginCatalogGetRequest(it) => {
            let known = it.cached_client_bundles.unwrap_or_default();
            let known = known.into_iter().map(|it| (it.id, it.client_bundle_hash));
            let (request_id, plugins) = (it.request_id, catalog(daemon, &known.collect()));
            Ok(answer!(
                PluginCatalogGetResponse,
                PluginCatalogGetResponsePayload {
                    request_id,
                    plugins
                }
            ))
        }
        Request::PluginLogsGetRequest(it) => {
            let (request_id, plugin_id) = (it.request_id, it.plugin_id);
            plugins.logs(&plugin_id).map(|lines| {
                let entries = lines.into_iter().map(entry).collect();
                answer!(
                    PluginLogsGetResponse,
                    PluginLogsGetResponsePayload {
                        request_id,
                        plugin_id,
                        entries
                    }
                )
            })
        }
        Request::PluginDirectoryInstallRequest(it) => {
            let (request_id, installed) = (it.request_id, plugins.install(&it.path, it.id).await);
            installed.map(|plugin| {
                answer!(
                    PluginDirectoryInstallResponse,
                    PluginDirectoryInstallResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginSourceInstallRequest(it) => {
            let installed = plugins.install_from(&it.source, it.id, it.r#ref).await;
            let request_id = it.request_id;
            installed.map(|plugin| {
                answer!(
                    PluginSourceInstallResponse,
                    PluginSourceInstallResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginSourceStatusRequest(it) => {
            let (request_id, only) = (it.request_id, it.plugin_id);
            let checked = plugins.check(only.as_deref()).await;
            checked.and_then(status_items).map(|plugins| {
                answer!(
                    PluginSourceStatusResponse,
                    PluginSourceStatusResponsePayload {
                        request_id,
                        plugins
                    }
                )
            })
        }
        Request::PluginSourceUpdatePreviewRequest(it) => {
            let (request_id, only, target) = (it.request_id, it.plugin_id, it.target);
            let previews = async {
                let target = target.map(translated).transpose()?;
                let previews = plugins.preview(only, target).await?;
                previews
                    .into_iter()
                    .map(preview_item)
                    .collect::<Result<_, _>>()
            };
            previews.await.map(|plugins| {
                answer!(
                    PluginSourceUpdatePreviewResponse as PluginUpdatePreviewResponse,
                    PluginUpdatePreviewResponsePayload {
                        request_id,
                        plugins
                    }
                )
            })
        }
        Request::PluginSourceUpdateApplyRequest(it) => {
            let request_id = it.request_id;
            let mut results = vec![];
            for proposal in it.proposals {
                results.push(update(daemon, proposal).await);
            }
            let plugins = results;
            Ok(answer!(
                PluginSourceUpdateApplyResponse as PluginUpdateApplyResponse,
                PluginUpdateApplyResponsePayload {
                    request_id,
                    plugins
                }
            ))
        }
        // Old clients update without showing what changes.
        Request::PluginSourceUpdateRequest(_) => Err(NotDone(
            "Update the client to review plugin updates before applying them.".into(),
        )),
        Request::PluginRegistryListRequest(it) => {
            let (request_id, index) = (it.request_id, plugins.registries().list().await);
            index.map(|index| {
                answer!(
                    PluginRegistryListResponse,
                    PluginRegistryListResponsePayload { request_id, index }
                )
            })
        }
        Request::PluginRegistryGetRequest(it) => {
            let (request_id, plugin) = (it.request_id, plugins.registries().get(&it.id).await);
            plugin.map(|plugin| {
                answer!(
                    PluginRegistryGetResponse,
                    PluginRegistryGetResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginDirectoryInspectRequest(it) => {
            let (request_id, id) = (it.request_id, plugins.inspect(&it.path).await);
            id.map(|id| {
                answer!(
                    PluginDirectoryInspectResponse,
                    PluginDirectoryInspectResponsePayload { request_id, id }
                )
            })
        }
        Request::PluginReloadRequest(it) => {
            let (request_id, reloaded) = (it.request_id, plugins.reload(&it.plugin_id).await);
            reloaded.map(|plugin| {
                answer!(
                    PluginReloadResponse,
                    PluginReloadResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginEnableRequest(it) => {
            let (request_id, enabled) = (it.request_id, plugins.enable(&it.plugin_id).await);
            enabled.map(|plugin| {
                answer!(
                    PluginEnableResponse,
                    PluginEnableResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginSetRequiredRequest(it) => {
            let changed = plugins.set_required(&it.plugin_id, it.required).await;
            let request_id = it.request_id;
            changed.map(|plugin| {
                answer!(
                    PluginSetRequiredResponse,
                    PluginSetRequiredResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginDisableRequest(it) => {
            let (request_id, disabled) = (it.request_id, plugins.disable(&it.plugin_id).await);
            disabled.map(|plugin| {
                answer!(
                    PluginDisableResponse,
                    PluginDisableResponsePayload { request_id, plugin }
                )
            })
        }
        Request::PluginRemoveRequest(it) => {
            let (request_id, removed) = (it.request_id, plugins.remove(&it.plugin_id).await);
            removed.map(|()| {
                answer!(
                    PluginRemoveResponse,
                    PluginRemoveResponsePayload { request_id }
                )
            })
        }
        Request::PluginRpcInvokeRequest(mut it) => {
            let input = Content::Json(it.input.take());
            let answered = plugin_calls::call(daemon, *it, input, outbox).await;
            match answered {
                Ok(None) => return Ok(Reply::Nothing),
                Ok(Some(answer)) => Ok(answer),
                Err(why) => Err(why),
            }
        }
        Request::PluginRpcSubscribeRequest(it) => {
            return Ok(plugin_calls::follow(daemon, *it, text, outbox).await);
        }
        request => return Err(request),
    };
    Ok(match answered {
        Ok(answer) => answer.into(),
        Err(NotDone(why)) => not_done(text, &why).into(),
    })
}

/// Between a message of the protocol and the same thing in the plugins' own types.
fn translated<T: DeserializeOwned>(what: impl Serialize) -> Result<T, NotDone> {
    let translated = serde_json::to_value(what).and_then(serde_json::from_value);
    translated.map_err(|error| NotDone(error.to_string()))
}

fn status_items(checked: Vec<(String, Preview)>) -> Result<Vec<PluginSourceStatusItem>, NotDone> {
    let item = |(path, preview): (String, Preview)| {
        let mut item = json!({
            "id": preview.id,
            "source": "directory",
            "path": path,
            "installation": preview.current,
        });
        if let Identity::Git { remote, .. } = &preview.current.identity {
            item["source"] = "git".into();
            item["remote"] = remote.as_str().into();
            item["currentCommit"] = json!(preview.current.current_revision);
            if let Some(Target::Git { commit }) = &preview.target {
                item["latestCommit"] = commit.as_str().into();
            }
            item["updateAvailable"] = (preview.outcome == Outcome::Update).into();
        }
        translated(item)
    };
    checked.into_iter().map(item).collect()
}

fn preview_item(
    (id, preview): (PluginId, Result<Preview, NotDone>),
) -> Result<PluginUpdatePreview, NotDone> {
    match preview {
        Ok(preview) => translated(preview),
        Err(NotDone(why)) => {
            translated(json!({ "id": id.as_str(), "outcome": "error", "links": [], "error": why }))
        }
    }
}

async fn update(daemon: &Daemon, proposal: PluginUpdateProposal) -> PluginUpdateResult {
    let id = proposal.id.clone();
    let updated = async { daemon.plugins.update(&translated(proposal)?).await };
    let (outcome, plugin, error, warning) = match updated.await {
        Ok((plugin, warning)) => (
            PluginUpdateResultOutcome::Updated,
            Some(plugin),
            None,
            warning,
        ),
        Err(NotDone(why)) => (PluginUpdateResultOutcome::Error, None, Some(why), None),
    };
    PluginUpdateResult {
        id,
        outcome,
        plugin,
        error,
        warning,
    }
}

/// What the plugins that run have for the app. It has the code of some already.
fn catalog(
    daemon: &Daemon,
    known: &HashMap<String, String>,
) -> Vec<PluginCatalogGetResponsePayloadPluginsItem> {
    let all = daemon.plugins.catalog().into_iter();
    let shown = all.map(|part| PluginCatalogGetResponsePayloadPluginsItem {
        client_bundle: (known.get(&part.id) != Some(&part.hash)).then_some(part.bundle),
        client_bundle_hash: Some(part.hash),
        requirements: part
            .requirements
            .and_then(|it| serde_json::from_value(it).ok()),
        id: part.id,
    });
    shown.collect()
}

fn entry(line: Line) -> PluginLogEntry {
    PluginLogEntry {
        sequence: i64::try_from(line.number).unwrap_or(i64::MAX),
        timestamp: format!("{:.3}", line.at),
        stream: match line.stream {
            Stream::Stdout => PluginLogEntryStream::Stdout,
            Stream::Stderr => PluginLogEntryStream::Stderr,
        },
        message: line.text,
    }
}
