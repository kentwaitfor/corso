//! Compiles plugins in TypeScript with Paseo's own compiler, which is a Node program. It runs only while there is
//! something to compile, because it takes a lot of memory.

use std::io;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use crate::messages::Unreadable;
use crate::node::NodeHost;
use crate::parcels::Parcel;
use crate::process::{News, Process};

/// How long the program waits for more to do. As in Paseo.
const IDLE: Duration = Duration::from_secs(1);

/// What a plugin says about itself. Paseo's code has checked it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: Option<String>,
    /// The versions of Paseo that it needs, as it wrote them.
    pub requirements: Option<Value>,
    /// Programs with their arguments that have to run before the plugin can be compiled.
    #[serde(default)]
    pub build: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compiled {
    pub manifest: Manifest,
    /// The part for the app.
    pub client_bundle: Option<String>,
    /// The part that runs beside the daemon.
    pub server_bundle: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum NotCompiled {
    #[error("The Node program for plugins is missing. Reinstall the daemon.")]
    NoProgram,
    #[error(transparent)]
    System(#[from] io::Error),
    #[error("Plugin compiler worker exited")]
    Ended,
    #[error("Plugin compiler worker sent an invalid message: {0}")]
    Unreadable(String),
    /// What is wrong with the plugin, in the compiler's words.
    #[error("{0}")]
    Wrong(String),
}

struct Task {
    message: Value,
    answer: oneshot::Sender<Result<Value, NotCompiled>>,
}

/// Does one task after the other.
#[derive(Debug, Clone)]
pub struct Compiler(mpsc::UnboundedSender<Task>);

impl Compiler {
    pub fn new(host: Option<NodeHost>) -> Self {
        let (tasks, waiting) = mpsc::unbounded_channel();
        tokio::spawn(work(host, waiting));
        Self(tasks)
    }

    /// Reads what a plugin says about itself.
    pub async fn read_manifest(&self, folder: &Path) -> Result<Manifest, NotCompiled> {
        self.manifest(folder, "").await
    }

    /// Reads what a plugin says about itself, and checks that it fits this version of the daemon.
    pub async fn manifest(&self, folder: &Path, version: &str) -> Result<Manifest, NotCompiled> {
        #[derive(Deserialize)]
        struct Read {
            manifest: Manifest,
        }
        let read: Read = self.run("manifest", folder, version).await?;
        Ok(read.manifest)
    }

    pub async fn compile(&self, folder: &Path, version: &str) -> Result<Compiled, NotCompiled> {
        self.run("directory", folder, version).await
    }

    /// Runs the programs that a plugin needs before it can be compiled, in its folder.
    pub async fn build(&self, folder: &Path, commands: &[Vec<String>]) -> Result<(), NotCompiled> {
        if commands.is_empty() {
            return Ok(());
        }
        // Node takes only text.
        let variables = std::env::vars_os().filter_map(|(name, value)| {
            Some((name.into_string().ok()?, value.into_string().ok()?.into()))
        });
        let variables: Map<String, Value> = variables.collect();
        self.ask(json!({
            "kind": "prepare",
            "directory": folder,
            "commands": commands,
            "environment": variables,
        }))
        .await
        .map(drop)
    }

    async fn run<T: for<'a> Deserialize<'a>>(
        &self,
        kind: &str,
        folder: &Path,
        version: &str,
    ) -> Result<T, NotCompiled> {
        let message = json!({"kind": kind, "directory": folder, "version": version});
        let value = self.ask(message).await?;
        serde_json::from_value(value).map_err(|error| NotCompiled::Unreadable(error.to_string()))
    }

    async fn ask(&self, message: Value) -> Result<Value, NotCompiled> {
        let (answer, is_done) = oneshot::channel();
        let _ = self.0.send(Task { message, answer });
        is_done.await.unwrap_or(Err(NotCompiled::Ended))
    }
}

/// What the program says.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Reply {
    Log {
        data: Value,
        message: String,
    },
    /// There is no value if a plugin was only built.
    Result {
        #[serde(default)]
        value: Value,
    },
    Error {
        error: Wrong,
    },
}

#[derive(Deserialize)]
struct Wrong {
    message: String,
}

impl TryFrom<Parcel> for Reply {
    type Error = Unreadable;

    fn try_from(parcel: Parcel) -> Result<Self, Unreadable> {
        let reply = serde_json::from_value(Value::Object(parcel.message));
        reply.map_err(|error| Unreadable(error.to_string()))
    }
}

struct Program {
    process: Process,
    news: mpsc::UnboundedReceiver<News<Reply>>,
}

impl Program {
    fn start(host: Option<&NodeHost>) -> Result<Self, NotCompiled> {
        let host = host.ok_or(NotCompiled::NoProgram)?;
        let (process, news) = Process::start(host.compiler())?;
        Ok(Self { process, news })
    }

    async fn run(&mut self, message: Value) -> Result<Value, NotCompiled> {
        let Value::Object(message) = message else {
            unreachable!("every task is an object")
        };
        let bytes = None;
        self.process.tell(Parcel { message, bytes })?;
        while let Some(news) = self.news.recv().await {
            match news {
                News::Said(Reply::Log { data, message }) => {
                    tracing::info!(%data, "{message}");
                }
                News::Said(Reply::Result { value }) => return Ok(value),
                News::Said(Reply::Error { error }) => {
                    return Err(NotCompiled::Wrong(error.message));
                }
                News::Unreadable(error) => return Err(NotCompiled::Unreadable(error.to_string())),
                News::Printed(_, text) => {
                    let text = String::from_utf8_lossy(&text);
                    tracing::warn!("{}", text.trim_end());
                }
                News::Ended => break,
            }
        }
        Err(NotCompiled::Ended)
    }

    async fn end(self) {
        self.process.terminate();
        let _ = timeout(IDLE, self.process.has_ended()).await;
    }
}

async fn work(host: Option<NodeHost>, mut waiting: mpsc::UnboundedReceiver<Task>) {
    let mut program: Option<Program> = None;
    loop {
        let task = match program.take() {
            None => waiting.recv().await,
            Some(idle) => match timeout(IDLE, waiting.recv()).await {
                Ok(task) => {
                    program = Some(idle);
                    task
                }
                Err(_) => {
                    idle.end().await;
                    continue;
                }
            },
        };
        let Some(Task { message, answer }) = task else {
            return;
        };
        let started = program
            .take()
            .map_or_else(|| Program::start(host.as_ref()), Ok);
        let result = match started {
            Ok(mut running) => {
                let result = running.run(message).await;
                // Another task can only go to one that still works.
                if matches!(result, Ok(_) | Err(NotCompiled::Wrong(_))) {
                    program = Some(running);
                } else {
                    running.end().await;
                }
                result
            }
            Err(error) => Err(error),
        };
        let _ = answer.send(result);
    }
}
