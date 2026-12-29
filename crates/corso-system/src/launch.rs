//! Other programs: how they are named, found and prepared, and how they ended.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;

use tokio::process::Command;

use crate::preparing::Wrap;

/// About the daemon and the program that started it. An agent must not take them for its own.
const FOREIGN: [&str; 8] = [
    "PASEO_NODE_ENV",
    "PASEO_DESKTOP_MANAGED",
    "PASEO_SUPERVISED",
    "ELECTRON_RUN_AS_NODE",
    "ELECTRON_NO_ATTACH_CONSOLE",
    "ESBUILD_BINARY_PATH",
    "CLAUDECODE",
    "CLAUDE_CODE_SSE_PORT",
];

/// How to start a provider's program: as usual, or as the user's settings say.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    pub program: String,
    /// Whether the user chose the program.
    pub is_chosen: bool,
    /// Before the arguments that the daemon adds.
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    /// Another program that runs this one.
    pub wrap: Option<Wrap>,
    /// Whether a `PATH` of the user's settings is also for finding the program, and not only for the program.
    pub finds_in_own_path: bool,
}

impl Launch {
    /// More variables for the program, but none that an agent must not take for its own.
    pub fn add<'a>(&mut self, variables: impl Iterator<Item = (&'a str, &'a str)>) {
        let own = variables.filter(|(name, _)| !FOREIGN.contains(name));
        let own = own.map(|(name, value)| (name.to_owned(), value.to_owned()));
        self.environment.extend(own);
    }

    /// `chosen` is the user's own program with its arguments.
    pub fn new(
        usual: &str,
        chosen: Option<Vec<String>>,
        mut environment: BTreeMap<String, String>,
    ) -> Self {
        environment.retain(|name, _| !FOREIGN.contains(&name.as_str()));
        let mut chosen = chosen.into_iter().flatten().peekable();
        Self {
            is_chosen: chosen.peek().is_some(),
            program: chosen.next().unwrap_or_else(|| usual.into()),
            arguments: chosen.collect(),
            environment,
            wrap: None,
            finds_in_own_path: false,
        }
    }

    /// Who chose the program, in Paseo's words.
    pub fn source(&self) -> &'static str {
        if self.is_chosen {
            "override"
        } else {
            "default"
        }
    }

    /// The program as it was given.
    pub fn name(&self) -> &str {
        &self.program
    }

    /// The program's whole path. `None` if it is not installed.
    pub fn find(&self) -> Option<PathBuf> {
        if self.program.contains('/') {
            return Some(PathBuf::from(&self.program)).filter(can_run);
        }
        self.find_all().next()
    }

    /// All programs with this name that a shell could find.
    pub fn find_all(&self) -> impl Iterator<Item = PathBuf> {
        let own = self.setting("PATH").filter(|_| self.finds_in_own_path);
        let folders = own.map_or_else(|| std::env::var_os("PATH"), |own| Some(own.into()));
        let folders = folders.unwrap_or_default();
        let folders: Vec<_> = std::env::split_paths(&folders).collect();
        let programs = folders.into_iter().map(|folder| folder.join(&self.program));
        programs.filter(can_run)
    }

    /// The program as it is started.
    pub fn path(&self) -> String {
        let found = self.find();
        found.map_or_else(|| self.program.clone(), |path| path.display().to_string())
    }

    /// The same without what the user's settings add to the environment.
    pub fn without_environment(&self) -> Self {
        Self {
            environment: BTreeMap::new(),
            ..self.clone()
        }
    }

    pub fn command(&self) -> Command {
        let found = self.find();
        let mut command = match (&self.wrap, found) {
            (Some(wrap), _) => {
                let (program, arguments) = wrap.around(self.path(), vec![]);
                let mut command = command(program);
                command.args(arguments);
                command
            }
            (None, Some(program)) => command(program),
            (None, None) => command(&self.program),
        };
        command.args(&self.arguments).envs(&self.environment);
        command
    }

    /// A variable that the user's settings give this program.
    pub fn setting(&self, name: &str) -> Option<&str> {
        self.environment.get(name).map(String::as_str)
    }

    /// A variable as the program sees it.
    pub fn variable(&self, name: &str) -> Option<OsString> {
        let own = self.environment.get(name).map(OsString::from);
        own.or_else(|| std::env::var_os(name))
    }
}

pub fn can_run(program: &PathBuf) -> bool {
    program.is_file() && rustix::fs::access(program, rustix::fs::Access::EXEC_OK).is_ok()
}

/// The daemon's environment as a provider's program gets it.
pub fn environment() -> BTreeMap<OsString, OsString> {
    let is_own = |name: &OsString| FOREIGN.iter().any(|own| name == own);
    std::env::vars_os()
        .filter(|(name, _)| !is_own(name))
        .collect()
}

/// A program without the daemon's own variables.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    for name in FOREIGN {
        command.env_remove(name);
    }
    command
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum How {
    Code(i32),
    Signal(i32),
    /// The system did not say. This is why.
    Unknown(String),
}

impl How {
    /// Such as `SIGKILL`. Some signals have only a number.
    pub fn signal_name(&self) -> Option<String> {
        let text = self.to_string();
        let (_, name) = text.strip_suffix(')')?.split_once('(')?;
        matches!(self, Self::Signal(_)).then(|| name.to_owned())
    }
}

impl From<ExitStatus> for How {
    fn from(status: ExitStatus) -> Self {
        match (status.code(), status.signal()) {
            (Some(code), _) => Self::Code(code),
            (None, Some(signal)) => Self::Signal(signal),
            (None, None) => Self::Unknown(status.to_string()),
        }
    }
}

impl fmt::Display for How {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(code) => write!(f, "exit status: {code}"),
            // The system's number of a signal is also the whole status.
            Self::Signal(signal) => ExitStatus::from_raw(*signal).fmt(f),
            Self::Unknown(why) => f.write_str(why),
        }
    }
}
