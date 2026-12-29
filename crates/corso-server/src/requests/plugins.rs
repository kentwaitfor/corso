//! The user's plugins: installing them from a folder, turning them on and off, and what they print.

use std::collections::HashMap;
use std::sync::Arc;

use corso_plugins::log_tails::Line;
use corso_plugins::messages::Content;
use corso_plugins::process::Stream;
use corso_plugins::service::NotDone;
use corso_protocol::*;
use corso_protocol::{SessionInboundMessage as Request, SessionOutboundMessage as Answer};

use super::{Reply, not_done};
use crate::outbox::Outbox;
use crate::{Daemon, plugin_calls};

macro_rules! answer {
    ($name:ident, $payload:ident { $($field:ident $(: $value:expr)?),* $(,)? }) => {
        Answer::$name(Box::new($name {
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
