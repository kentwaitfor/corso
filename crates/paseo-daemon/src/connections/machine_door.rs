//! What the user's own commands ask about the daemons on other machines that may connect here. It is only on the socket
//! that nobody else can open. Each connection asks one question and gets one answer.

use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use paseo_core::machines::{CODE_LASTS, Machine, MachineId};
use serde::{Deserialize, Serialize};

use super::{Daemon, Peer};
use crate::machines::NoEntry;

pub const PATH: &str = "/api/machines";

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Question {
    Invite,
    List,
    Remove { id: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Answer {
    #[serde(rename_all = "camelCase")]
    Invitation {
        key: String,
        code: String,
        seconds: u64,
        /// Where the daemon listens.
        listen: String,
        host_name: String,
    },
    #[serde(rename_all = "camelCase")]
    Machines {
        machines: Vec<Listed>,
        /// Without one, a daemon that was removed can come again.
        has_password: bool,
    },
    #[serde(rename_all = "camelCase")]
    Removed {
        was_known: bool,
        has_password: bool,
    },
    Failed {
        error: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub added_at: String,
    pub last_seen_at: String,
}

impl From<Machine> for Listed {
    fn from(machine: Machine) -> Self {
        Self {
            id: machine.id.0,
            name: machine.name,
            added_at: machine.added,
            last_seen_at: machine.last_seen,
        }
    }
}

pub async fn open(
    State(daemon): State<Arc<Daemon>>,
    Extension(peer): Extension<Peer>,
    upgrade: WebSocketUpgrade,
) -> Response {
    if peer != Peer::Owner {
        return StatusCode::NOT_FOUND.into_response();
    }
    upgrade.on_upgrade(move |socket| async move {
        if let Err(error) = talk(&daemon, socket).await {
            tracing::debug!(%error, "a command left early");
        }
    })
}

async fn talk(daemon: &Daemon, mut socket: WebSocket) -> Result<(), axum::Error> {
    let Some(Message::Text(text)) = socket.next().await.transpose()? else {
        return Ok(());
    };
    let answer = match serde_json::from_str(&text) {
        Ok(question) => answer(daemon, question).unwrap_or_else(|error| Answer::Failed {
            error: format!("Cannot do this: {error}"),
        }),
        Err(_) => Answer::Failed {
            error: "The daemon does not know this question".into(),
        },
    };
    let answer = serde_json::to_string(&answer).map_err(axum::Error::new)?;
    socket.send(Message::Text(answer.into())).await?;
    // Until the command has read it.
    while let Some(Ok(_)) = socket.next().await {}
    Ok(())
}

fn answer(daemon: &Daemon, question: Question) -> Result<Answer, NoEntry> {
    let passwords = &daemon.passwords;
    let has_password = passwords.is_set();
    Ok(match question {
        Question::Invite => Answer::Invitation {
            key: daemon.machines.keys.public().write(),
            code: daemon.machines.invite(passwords)?.0,
            seconds: CODE_LASTS.as_secs(),
            listen: daemon.listen.clone(),
            host_name: daemon.identity.host_name.clone(),
        },
        Question::List => Answer::Machines {
            machines: daemon
                .machines
                .all(passwords)?
                .into_iter()
                .map(Into::into)
                .collect(),
            has_password,
        },
        Question::Remove { id } => Answer::Removed {
            was_known: daemon.machines.remove(&MachineId(id), passwords)?,
            has_password,
        },
    })
}
