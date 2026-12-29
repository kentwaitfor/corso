//! The address where agents reach the daemon's tools. It checks by itself who asks: an agent has
//! a secret of its own, and the user comes through their socket or with the password.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::Context;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, OriginalUri, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any};
use axum::{Extension, Router};
use corso_agents::agent_tools::{Body, Reply, Rules, Switches, answer, refuse};
use corso_core::access::Refusal;
use corso_system::log_values::Json;
use futures_util::StreamExt;
use futures_util::stream::{once, unfold};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::Daemon;
use super::given_tools::Given;
use super::guard::{self, Peer, bearer};
use super::terminal_reports;
use super::tool_requests::Tools;

pub const PATH: &str = "/_internal/mcp/agents";
/// The longest request that Paseo reads here.
const LONGEST: usize = 100 * 1024;
/// How often a client that listens hears from the daemon.
const SIGN_OF_LIFE: Duration = Duration::from_secs(15);
/// Whether the user wants the requests of agents in the log, besides its level.
static DEBUG: LazyLock<bool> =
    LazyLock::new(|| std::env::var("MCP_DEBUG").is_ok_and(|value| value == "1"));
/// Of a list with more requests than this, the log has only the first.
const SHOWN: usize = 10;
const STREAM: [(&str, &str); 2] = [
    ("cache-control", "no-cache, no-transform"),
    ("x-accel-buffering", "no"),
];

pub fn route() -> MethodRouter<Arc<Daemon>> {
    any(serve).layer(DefaultBodyLimit::max(LONGEST))
}

/// The address for agents, which run on this machine. A daemon that listens elsewhere only, or at a
/// socket, needs a second listener for them. Returns the start of its URL too.
pub async fn place(listen: Option<SocketAddr>) -> anyhow::Result<(Option<TcpListener>, String)> {
    let near = listen.and_then(near);
    if let Some(reached) = near {
        return Ok((None, format!("http://{reached}")));
    }
    let own = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
    let own = own.context("cannot listen for agents")?;
    let reached = own.local_addr()?;
    Ok((Some(own), format!("http://{reached}")))
}

/// Where this machine reaches a listener, if it does so without its network.
fn near(listen: SocketAddr) -> Option<SocketAddr> {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    let here = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    here.contains(&ip)
        .then(|| SocketAddr::new(ip, listen.port()))
}

/// Only what agents and the programs in terminals need, for the second listener.
pub fn alone(daemon: Arc<Daemon>) -> Router {
    Router::new()
        .route(PATH, route())
        .route(terminal_reports::PATH, terminal_reports::route())
        .layer(axum::middleware::from_fn(only_here))
        .layer(Extension(Peer::Network))
        .with_state(daemon)
}

/// A web page can point a name of its own at this machine.
async fn only_here(request: Request, next: Next) -> Response {
    let host = request.headers().get(header::HOST);
    let host = host.and_then(|host| host.to_str().ok());
    let name = host.map(|host| guard::without_port(host.trim()).to_lowercase());
    match name.as_deref() {
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]") => next.run(request).await,
        _ => guard::refuse(StatusCode::FORBIDDEN, "Invalid Host header"),
    }
}

/// Who asks.
struct Caller {
    /// `None` is the user, unless they speak for an agent.
    agent: Option<String>,
    provider: Option<String>,
}

async fn serve(
    State(daemon): State<Arc<Daemon>>,
    Extension(peer): Extension<Peer>,
    Query(query): Query<HashMap<String, String>>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let named = query.get("callerAgentId").cloned();
    let caller = match caller(&daemon, peer, &headers, named).await {
        Ok(caller) => caller,
        Err(refused) => return refused,
    };
    // Nobody hears what the daemon does here before they may.
    let settings = daemon.settings.chosen();
    if !Switches::read(&settings).are_served {
        return guard::refuse(StatusCode::NOT_FOUND, "Agent MCP endpoint disabled");
    }
    if *DEBUG {
        tracing::debug!(
            method = method.as_str(),
            url = %uri,
            sessionId = headers.get("mcp-session-id").and_then(|id| id.to_str().ok()),
            body = ?Json(described(&body)),
            "Agent MCP request"
        );
    }
    if method != Method::POST {
        let status = StatusCode::METHOD_NOT_ALLOWED;
        return written(refuse(status, -32000, "Method not allowed", &Value::Null));
    }
    let rules = Rules::read(&settings, caller.provider.as_deref());
    let given = match &caller.agent {
        Some(agent) => daemon.agents.given_tools(agent).await,
        None => vec![],
    };
    // It is dropped with this request, if the caller leaves.
    let (_stays, stays) = watch::channel(());
    let tools = Tools {
        given: Given::new(given, &rules, stays),
        rules,
        caller: caller.agent,
        daemon,
    };
    // An agent can end itself with a tool. Its connection goes then, but the work goes on.
    let work = tokio::spawn(async move { answer(&headers, &body, &tools).await });
    written(work.await.unwrap_or_else(|error| {
        tracing::error!(%error, "a tool failed");
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        refuse(status, -32603, "Internal MCP server error", &Value::Null)
    }))
}

/// What the log may show of a request. The rest can be secret, or somebody's text.
fn described(body: &[u8]) -> Value {
    let body: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let Value::Array(all) = &body else {
        return described_one(&body);
    };
    let sampled: Vec<_> = all.iter().take(SHOWN).map(described_one).collect();
    let skipped = all.len() - sampled.len();
    let mut shown = json!({ "shape": "batch", "count": all.len(), "sampled": sampled });
    if skipped > 0 {
        shown["skipped"] = skipped.into();
    }
    shown
}

fn described_one(request: &Value) -> Value {
    let Value::Object(request) = request else {
        let shape = match request {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) | Value::Object(_) => "object",
        };
        return json!({ "shape": shape });
    };
    let mut shown = Map::from_iter([("shape".to_owned(), "request".into())]);
    for name in ["jsonrpc", "method"] {
        if let Some(text) = request.get(name).filter(|value| value.is_string()) {
            shown.insert(name.into(), text.clone());
        }
    }
    shown.insert("hasId".into(), request.contains_key("id").into());
    shown.insert("hasParams".into(), request.contains_key("params").into());
    shown.into()
}

async fn caller(
    daemon: &Daemon,
    peer: Peer,
    headers: &HeaderMap,
    named: Option<String>,
) -> Result<Caller, Response> {
    let unauthorized = || guard::refuse(StatusCode::UNAUTHORIZED, "Unauthorized");
    let Some(secret) = bearer(headers) else {
        let owner = peer == Peer::Owner && !headers.contains_key(header::AUTHORIZATION);
        return match owner {
            true => Ok(for_user(daemon, named).await),
            false => Err(unauthorized()),
        };
    };
    if let Some(holder) = daemon.agent_keys.holder(&secret) {
        if named.is_some_and(|named| named != holder.agent) {
            let reason = "callerAgentId does not match token";
            return Err(guard::refuse(StatusCode::FORBIDDEN, reason));
        }
        return Ok(Caller {
            agent: Some(holder.agent),
            provider: Some(holder.provider),
        });
    }
    if !daemon.passwords.is_set() {
        return Err(unauthorized());
    }
    match daemon.passwords.check(secret).await {
        Ok(()) => Ok(for_user(daemon, named).await),
        Err(Refusal::Throttled) => Err(guard::refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many authentication attempts",
        )),
        Err(_) => Err(unauthorized()),
    }
}

/// The user, or the agent that they speak for.
async fn for_user(daemon: &Daemon, named: Option<String>) -> Caller {
    let agent = named.filter(|named| !named.is_empty());
    let provider = match &agent {
        Some(id) => {
            let known = daemon.agents.get(id).await;
            Some(known.map_or_else(|_| String::new(), |agent| agent.provider))
        }
        None => None,
    };
    Caller { agent, provider }
}

fn written(reply: Reply) -> Response {
    let typed = |kind| [(header::CONTENT_TYPE, HeaderValue::from_static(kind))];
    match reply.body {
        Body::Empty => reply.status.into_response(),
        Body::Json(text) => (reply.status, typed("application/json"), text).into_response(),
        Body::Events(text) => {
            (reply.status, typed("text/event-stream"), STREAM, text).into_response()
        }
        Body::Listening(text) => {
            let later = unfold((), |()| async {
                tokio::time::sleep(SIGN_OF_LIFE).await;
                Some((": keepalive\n\n".to_owned(), ()))
            });
            let all = once(async { text }).chain(later);
            let all = axum::body::Body::from_stream(all.map(Ok::<_, Infallible>));
            (reply.status, typed("text/event-stream"), STREAM, all).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_shows_only_the_form_of_a_request() {
        let secret = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"key":"secret"}}"#;
        let shown = json!({ "shape": "request", "jsonrpc": "2.0", "method": "tools/call", "hasId": true, "hasParams": true });
        assert_eq!(described(secret), shown);
        let many = serde_json::to_vec(&vec![Value::Null; 12]).unwrap();
        let shown = described(&many);
        assert_eq!(
            (&shown["count"], &shown["skipped"]),
            (&json!(12), &json!(2))
        );
        assert_eq!(shown["sampled"][0], json!({ "shape": "null" }));
    }
}
