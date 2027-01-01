//! The tools that Paseo gives its agents, over the Model Context Protocol. Each request stands on
//! its own, so nothing is kept between two of them.

mod arguments;
mod browsing;
pub mod creation;
pub mod keys;
mod rules;
mod scheduling;
mod speech;

use std::borrow::Cow;
use std::sync::LazyLock;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use rules::{Rules, Switches};
pub use speech::{Body, Reply, answer, refuse};

/// How a tool is described to an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    /// A JSON schema.
    #[serde(rename = "inputSchema")]
    pub input: Value,
}

/// All tools that this daemon has, in Paseo's order and words.
pub static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    // The file is part of the program, and a test reads it.
    serde_json::from_str(include_str!("agent_tools/tools.json")).unwrap_or_default()
});

/// Those that the user has in another form than agents do.
static OF_THE_USER: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("agent_tools/tools-of-the-user.json")).unwrap_or_default()
});

/// The tools as one caller sees them.
fn tools(for_agents: bool) -> impl Iterator<Item = &'static Tool> {
    TOOLS.iter().map(move |tool| {
        let mut others = OF_THE_USER.iter().filter(|_| !for_agents);
        others.find(|other| other.name == tool.name).unwrap_or(tool)
    })
}

/// What a caller passes to a tool.
pub type Arguments = Map<String, Value>;

/// What a tool found out, or what the agent did wrong.
pub type Outcome = Result<Value, String>;

/// What a tool found out, for the model and for programs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub facts: Value,
    /// What the model reads. `None` if it reads the facts.
    pub said: Option<Said>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    /// A picture in PNG, as Base64.
    pub picture: Option<String>,
}

impl From<Value> for Found {
    fn from(facts: Value) -> Self {
        Self { facts, said: None }
    }
}

/// Why a tool did not work.
#[derive(Debug, Default, PartialEq)]
pub struct Failure {
    pub text: String,
    /// What programs tell the reasons apart by.
    pub code: Option<Cow<'static, str>>,
    /// Another daemon was asked for it, and nobody knows what became of it.
    pub is_unknown: bool,
    /// All of it in a form that a program can read.
    pub facts: Option<Box<Value>>,
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

/// What a tool that is not the daemon's own answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OtherAnswer {
    pub text: Option<String>,
    pub facts: Option<Value>,
    pub is_error: Option<bool>,
}

/// Does what one caller asks for.
pub trait Toolbox: Sync {
    /// The name of this daemon.
    fn server(&self) -> &str;

    /// Whether the caller is an agent, and not the user.
    fn is_for_an_agent(&self) -> bool;

    /// Whether the caller may see and use the tool.
    fn has(&self, tool: &str) -> bool;

    /// The arguments fit the tool's schema.
    fn call<'a>(
        &'a self,
        tool: &'a str,
        arguments: Map<String, Value>,
    ) -> BoxFuture<'a, Result<Found, Failure>>;

    /// The same on another daemon. Only the tools that work across daemons come here.
    fn call_on<'a>(
        &'a self,
        server: &'a str,
        tool: &'a str,
        arguments: Map<String, Value>,
    ) -> BoxFuture<'a, Result<Value, Failure>>;

    /// Tools that others give to the caller. Their names are not those of the daemon's own.
    fn others(&self) -> &[Tool] {
        &[]
    }

    /// Uses one of [`Self::others`].
    fn call_other<'a>(
        &'a self,
        tool: &'a str,
        _arguments: Map<String, Value>,
    ) -> BoxFuture<'a, OtherAnswer> {
        let text = Some(format!("Tool {tool} not found"));
        let is_error = Some(true);
        Box::pin(std::future::ready(OtherAnswer {
            text,
            is_error,
            facts: None,
        }))
    }
}
