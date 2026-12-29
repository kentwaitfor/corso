//! Lets others change how a program starts: its variables, and another program that runs it, such as a sandbox.

use std::collections::BTreeMap;
use std::path::Path;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

pub type Variables = BTreeMap<String, String>;

/// A program that runs another one, which comes after its own arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub struct Wrap {
    /// A whole path.
    program: String,
    arguments: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("wrap executable must be an absolute path")]
pub struct NotWhole;

impl TryFrom<Vec<String>> for Wrap {
    type Error = NotWhole;

    fn try_from(parts: Vec<String>) -> Result<Self, NotWhole> {
        let mut parts = parts.into_iter();
        let program = parts.next().filter(|path| Path::new(path).is_absolute());
        Ok(Self {
            program: program.ok_or(NotWhole)?,
            arguments: parts.collect(),
        })
    }
}

impl From<Wrap> for Vec<String> {
    fn from(wrap: Wrap) -> Self {
        [vec![wrap.program], wrap.arguments].concat()
    }
}

impl Wrap {
    /// What to start for this program, with all arguments.
    pub fn around(&self, program: String, own: Vec<String>) -> (String, Vec<String>) {
        let before = self.arguments.iter().cloned();
        let arguments = before.chain([program]).chain(own).collect();
        (self.program.clone(), arguments)
    }
}

/// How a program starts after others had their say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Prepared {
    #[serde(rename = "env")]
    pub variables: Variables,
    #[serde(default)]
    pub wrap: Option<Wrap>,
}

impl Prepared {
    /// What to start for this program, with all arguments.
    pub fn launch(&self, program: &str, arguments: &[&str]) -> (String, Vec<String>) {
        let own = arguments.iter().map(|&one| one.to_owned()).collect();
        match &self.wrap {
            None => (program.to_owned(), own),
            Some(wrap) => wrap.around(program.to_owned(), own),
        }
    }
}

impl From<Variables> for Prepared {
    fn from(variables: Variables) -> Self {
        Self {
            variables,
            wrap: None,
        }
    }
}

/// Who wants a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalSource {
    Client,
    Agent,
    /// A script of the project.
    Script,
    /// What the project wants to have open in a new worktree.
    Worktree,
}

/// A terminal that is about to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTerminal {
    pub workspace_id: String,
    pub cwd: String,
    pub source: TerminalSource,
    pub name: Option<String>,
    /// Without one, the user's shell.
    pub command: Option<String>,
    pub args: Vec<String>,
    /// What is typed into it at the start.
    pub input: Option<String>,
    pub env: Variables,
}

/// What a command of a project is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// Prepares a new worktree.
    Setup,
    /// Cleans up before a worktree is deleted.
    Teardown,
    /// Finds a port for a service.
    Port,
}

/// A command of a project that is about to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewCommand {
    pub workspace_id: Option<String>,
    pub cwd: String,
    pub purpose: Purpose,
    pub command: String,
    pub env: Variables,
}

/// Is asked before programs start. An error says why one must not.
pub trait Preparing: Send + Sync {
    fn terminal(&self, new: NewTerminal) -> BoxFuture<'_, Result<Prepared, String>>;

    fn command(&self, new: NewCommand) -> BoxFuture<'_, Result<Prepared, String>>;
}

/// Everything starts as it is.
pub struct AsItIs;

impl Preparing for AsItIs {
    fn terminal(&self, new: NewTerminal) -> BoxFuture<'_, Result<Prepared, String>> {
        Box::pin(async { Ok(new.env.into()) })
    }

    fn command(&self, new: NewCommand) -> BoxFuture<'_, Result<Prepared, String>> {
        Box::pin(async { Ok(new.env.into()) })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;

    #[test]
    fn a_wrap_comes_before_the_program() {
        let prepared = json!({ "env": { "A": "1" }, "wrap": ["/bin/box", "-x"] });
        let prepared: Prepared = from_value(prepared).unwrap();
        let (program, arguments) = prepared.launch("bash", &["-c", "true"]);
        assert_eq!(program, "/bin/box");
        assert_eq!(arguments, ["-x", "bash", "-c", "true"]);
        let plain = Prepared::from(Variables::new());
        assert_eq!(plain.launch("sh", &["a"]), ("sh".into(), vec!["a".into()]));
        for wrap in [json!([]), json!(["box"])] {
            let error = from_value::<Prepared>(json!({ "env": {}, "wrap": wrap })).unwrap_err();
            assert!(error.to_string().contains("must be an absolute path"));
        }
    }
}
