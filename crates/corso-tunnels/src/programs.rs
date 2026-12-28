//! Runs the programs that open tunnels.

use std::io;
use std::process::Stdio;
use std::time::Duration;

use corso_protocol::{
    TunnelProviderAvailability as Availability, TunnelProviderAvailabilityAvailable as Available,
    TunnelProviderAvailabilityUnavailable as Unavailable,
};
use corso_system::launch;
use corso_system::starting::{Start, output_of};
use rustix::process::{Pid, Signal, kill_process};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio::time::Instant;

use crate::port::Stop;

/// How long a program may take to answer a question.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long one that has to stop may take before it is made to.
const GRACE: Duration = Duration::from_secs(2);

/// Why a program did not do what it should. The texts are those of Node.js, which users know from Paseo.
#[derive(Debug, thiserror::Error)]
pub enum Trouble {
    #[error("spawn {0} ENOENT")]
    Missing(String),
    #[error("{0}")]
    Other(String),
}

impl Trouble {
    fn starting(program: &str, error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Missing(program.into()),
            io::ErrorKind::PermissionDenied => Self::Other(format!("spawn {program} EACCES")),
            _ => Self::Other(error.to_string()),
        }
    }
}

#[derive(Debug)]
pub struct Printed {
    pub output: String,
    pub errors: String,
}

/// Runs a program that only answers a question.
pub async fn ask(program: &str, arguments: &[&str]) -> Result<Printed, Trouble> {
    let mut command = launch::command(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let failed = |errors: &str| {
        let arguments = arguments.join(" ");
        Trouble::Other(format!("Command failed: {program} {arguments}\n{errors}"))
    };
    let answered = tokio::time::timeout(PATIENCE, output_of(&mut command)).await;
    let answered = answered.map_err(|_| failed(""))?;
    let answered = answered.map_err(|error| Trouble::starting(program, &error))?;
    let printed = Printed {
        output: String::from_utf8_lossy(&answered.stdout).into_owned(),
        errors: String::from_utf8_lossy(&answered.stderr).into_owned(),
    };
    match answered.status.success() {
        true => Ok(printed),
        false => Err(failed(&printed.errors)),
    }
}

/// Where a program printed something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Output,
    Errors,
}

/// Runs a program that is the tunnel, and returns its exit code once it is gone and has printed everything. `None`
/// stands for a signal.
pub async fn keep(
    program: &str,
    arguments: &[&str],
    stop: &mut Stop,
    mut printed: impl FnMut(Channel, &str),
) -> Result<Option<i32>, Trouble> {
    let mut child = launch::command(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .start()
        .map_err(|error| Trouble::starting(program, &error))?;
    // Open as long as the program runs, because some end with their input.
    let _input = child.stdin.take();
    let (mut output, mut errors) = (child.stdout.take(), child.stderr.take());
    let (mut said, mut complained) = ([0; 8192], [0; 8192]);
    let mut status = None;
    let mut is_stopping = false;
    let mut kill_at = None;
    while status.is_none() || output.is_some() || errors.is_some() {
        tokio::select! {
            count = part(&mut output, &mut said), if output.is_some() => match count {
                0 => output = None,
                count => printed(Channel::Output, &String::from_utf8_lossy(&said[..count])),
            },
            count = part(&mut errors, &mut complained), if errors.is_some() => match count {
                0 => errors = None,
                count => printed(Channel::Errors, &String::from_utf8_lossy(&complained[..count])),
            },
            ended = child.wait(), if status.is_none() => {
                let ended = ended.map_err(|error| Trouble::Other(error.to_string()))?;
                status = Some(ended.code());
            }
            () = stop.asked(), if !is_stopping => {
                is_stopping = true;
                signal(&child, Signal::TERM);
                kill_at = Some(Instant::now() + GRACE);
            }
            () = until(kill_at), if kill_at.is_some() => {
                kill_at = None;
                signal(&child, Signal::KILL);
            }
        }
    }
    Ok(status.flatten())
}

/// How many bytes came. None come after the end, or if they cannot be read.
async fn part(from: &mut Option<impl AsyncRead + Unpin>, into: &mut [u8]) -> usize {
    match from {
        Some(from) => from.read(into).await.unwrap_or(0),
        None => 0,
    }
}

async fn until(time: Option<Instant>) {
    match time {
        Some(time) => tokio::time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

/// Only the program itself, as in Paseo.
fn signal(child: &Child, signal: Signal) {
    // It has no id any more once it has ended.
    if let Some(program) = child.id().and_then(|id| Pid::from_raw(id.cast_signed())) {
        let _ = kill_process(program, signal);
    }
}

pub fn available(detail: String) -> Availability {
    Availability::Available(Box::new(Available {
        status: Default::default(),
        detail: Some(detail),
    }))
}

/// What the user can do is in `hint`, and where to get what is missing in `install`.
pub fn unavailable(reason: String, install: Option<&str>, hint: Option<&str>) -> Availability {
    Availability::Unavailable(Box::new(Unavailable {
        status: Default::default(),
        reason,
        install_url: install.map(str::to_owned),
        fix_hint: hint.map(str::to_owned),
    }))
}

#[cfg(test)]
pub(crate) mod stand_ins {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::Arc;

    use corso_protocol::TunnelProviderAvailability;
    use corso_system::files::TestFolder;
    use tokio::sync::mpsc;

    use crate::port::{Broken, Hold, News, Report, Stop, TunnelProvider};
    use crate::target::{Host, Target};

    /// Puts a shell script in the place of a program and returns its path.
    pub fn program(folder: &TestFolder, name: &str, text: &str) -> String {
        let program = folder.0.join(name);
        fs::write(&program, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program.to_str().unwrap().to_owned()
    }

    pub fn lines(file: &Path) -> Vec<String> {
        let text = fs::read_to_string(file).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    pub fn reason(status: Result<TunnelProviderAvailability, Broken>) -> String {
        match status.unwrap() {
            TunnelProviderAvailability::Unavailable(it) => it.reason,
            it => panic!("{it:?}"),
        }
    }

    /// A tunnel that a provider was asked for.
    pub struct Opened {
        pub hold: Hold,
        pub news: mpsc::UnboundedReceiver<News>,
        pub done: tokio::task::JoinHandle<Result<(), Broken>>,
    }

    pub fn open(provider: &Arc<impl TunnelProvider + 'static>, host: &str, port: u16) -> Opened {
        let (hold, stop) = Stop::new();
        let (told, news) = mpsc::unbounded_channel();
        let provider = Arc::clone(provider);
        let target = Target {
            host: Host::read(host).unwrap(),
            port: port.try_into().unwrap(),
        };
        let done = tokio::spawn(async move {
            let report = Report::new(move |news| drop(told.send(news)));
            provider.open(&target, &report, stop).await
        });
        Opened { hold, news, done }
    }

    impl Opened {
        /// The address, once it is ready.
        pub async fn url(&mut self) -> String {
            let first = self.news.recv().await;
            assert_eq!(first, Some(News::Connecting { detail: None }));
            match self.news.recv().await {
                Some(News::Ready { url, .. }) => url,
                other => panic!("{other:?}"),
            }
        }

        /// Closes it, and returns what was told since.
        pub async fn close(mut self) -> Vec<News> {
            drop(self.hold);
            assert_eq!(self.done.await.unwrap(), Ok(()));
            let mut news = vec![];
            while let Ok(one) = self.news.try_recv() {
                news.push(one);
            }
            news
        }
    }

    pub fn aborted() -> News {
        News::Closed {
            reason: Some("aborted".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use corso_system::files::TestFolder;

    use super::stand_ins::program;
    use super::*;

    #[tokio::test]
    async fn a_program_that_does_not_listen_is_made_to_stop() {
        let folder = TestFolder::new();
        let stubborn = program(
            &folder,
            "stubborn",
            "trap '' TERM\necho ready\nwhile :; do sleep 0.1; done",
        );
        let (hold, mut stop) = Stop::new();
        let mut hold = Some(hold);
        let started = Instant::now();
        let ended = keep(&stubborn, &[], &mut stop, |channel, text| {
            assert_eq!((channel, text), (Channel::Output, "ready\n"));
            drop(hold.take());
        });
        assert_eq!(ended.await.unwrap(), None);
        assert!(started.elapsed() >= GRACE);
    }

    #[tokio::test]
    async fn trouble_is_told_as_in_node() {
        let folder = TestFolder::new();
        let failing = program(&folder, "failing", "echo no >&2\nexit 3");
        let why = ask(&failing, &["a", "b"]).await.unwrap_err();
        assert_eq!(
            why.to_string(),
            format!("Command failed: {failing} a b\nno\n")
        );
        let below = format!("{failing}/below");
        for missing in ["/nowhere/at/all", &below] {
            let why = ask(missing, &[]).await.unwrap_err();
            assert!(matches!(why, Trouble::Missing(_)), "{why}");
        }
        let folder = folder.0.to_str().unwrap();
        let why = ask(folder, &[]).await.unwrap_err();
        assert_eq!(why.to_string(), format!("spawn {folder} EACCES"));
    }
}
