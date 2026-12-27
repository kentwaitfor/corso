//! Uses the user's own `ssh`: it reads their settings, and it carries connections to daemons on other machines. This
//! daemon never sees a key or a password of SSH.

use std::io;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use corso_core::hosts::{SshPlace, Trouble};
use corso_core::remotes::plain_host;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::program::command;
use crate::adapters::starting::{Start, output_of};

const LIMIT: Duration = Duration::from_secs(5);
/// How long `ssh` may go on to bring what it still has after its connection is over.
const REST: Duration = Duration::from_secs(2);
/// How long the last words of `ssh` may take. What it starts itself can keep the pipe open.
const LAST_WORDS: Duration = Duration::from_secs(1);
/// How many of the last bytes that `ssh` says are kept.
const WORDS: usize = 8192;

/// The host that a name stands for, such as `work` in `git@work:owner/name`. It connects to nothing. A name that
/// stands for nothing else is returned as it is. `None` if `ssh` cannot say.
pub async fn host_of(name: &str) -> Option<String> {
    let mut ssh = command("ssh");
    ssh.args(["-G", "--", name])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let ran = tokio::time::timeout(LIMIT, output_of(&mut ssh))
        .await
        .ok()?
        .ok()?;
    if !ran.status.success() {
        return None;
    }
    host_in(&String::from_utf8_lossy(&ran.stdout))
}

fn host_in(settings: &str) -> Option<String> {
    let mut settings = settings
        .lines()
        .filter_map(|line| line.trim().split_once(' '));
    let (_, host) = settings.find(|(name, _)| name.eq_ignore_ascii_case("hostname"))?;
    Some(plain_host(host)).filter(|host| !host.is_empty())
}

/// A connection to a port on another machine that `ssh` carries. The daemon there sees one from its own machine.
pub struct Tunnel {
    /// `None` once it ends.
    running: Option<Running>,
}

struct Running {
    ssh: Child,
    input: ChildStdin,
    output: ChildStdout,
}

/// What `ssh` says about its connection.
pub struct Words {
    last: Arc<Mutex<Vec<u8>>>,
    listening: JoinHandle<()>,
}

impl Tunnel {
    pub fn open(place: &SshPlace) -> io::Result<(Self, Words)> {
        Self::through(command("ssh"), place)
    }

    fn through(mut ssh: Command, place: &SshPlace) -> io::Result<(Self, Words)> {
        let mut ssh = ssh
            .args(arguments(place))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .start()?;
        let pipes = (ssh.stdin.take(), ssh.stdout.take(), ssh.stderr.take());
        let (Some(input), Some(output), Some(errors)) = pipes else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let running = Some(Running { ssh, input, output });
        Ok((Self { running }, Words::of(errors)))
    }
}

/// It asks nobody anything, and it forwards nothing that the user's settings name.
fn arguments(place: &SshPlace) -> Vec<String> {
    let mut arguments = vec!["-T".to_owned()];
    for setting in [
        "BatchMode=yes",
        "ConnectTimeout=10",
        "ClearAllForwardings=yes",
        "ExitOnForwardFailure=yes",
    ] {
        arguments.extend(["-o".into(), setting.into()]);
    }
    if let Some(port) = place.port {
        arguments.extend(["-p".into(), port.to_string()]);
    }
    let there = format!("127.0.0.1:{}", place.daemon_port);
    arguments.extend(["-W".into(), there, place.host.clone()]);
    arguments
}

impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        buffer: &mut ReadBuf,
    ) -> Poll<io::Result<()>> {
        match &mut self.running {
            Some(running) => Pin::new(&mut running.output).poll_read(context, buffer),
            None => Poll::Ready(Ok(())),
        }
    }
}

impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.running {
            Some(running) => Pin::new(&mut running.input).poll_write(context, bytes),
            None => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        match &mut self.running {
            Some(running) => Pin::new(&mut running.input).poll_flush(context),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        match &mut self.running {
            Some(running) => Pin::new(&mut running.input).poll_shutdown(context),
            None => Poll::Ready(Ok(())),
        }
    }
}

/// What was written last can still be on its way through `ssh`, so it gets a moment to end by itself.
impl Drop for Tunnel {
    fn drop(&mut self) {
        // Without the runtime nobody can wait, and `ssh` ends at once.
        let runtime = tokio::runtime::Handle::try_current();
        if let (Some(running), Ok(runtime)) = (self.running.take(), runtime) {
            runtime.spawn(running.end());
        }
    }
}

impl Running {
    async fn end(self) {
        let Self {
            mut ssh,
            input,
            mut output,
        } = self;
        drop(input);
        let ending = async {
            // It could not end if nobody took what it brings.
            let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await;
            let _ = ssh.wait().await;
        };
        let _ = timeout(REST, ending).await;
    }
}

impl Words {
    fn of(mut errors: ChildStderr) -> Self {
        let last = Arc::new(Mutex::new(vec![]));
        let kept = Arc::clone(&last);
        // It goes on as long as `ssh` does, which would stop if nobody read this.
        let listening = tokio::spawn(async move {
            let mut part = [0; 1024];
            while let Ok(size @ 1..) = errors.read(&mut part).await {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.extend_from_slice(&part[..size]);
                let extra = kept.len().saturating_sub(WORDS);
                kept.drain(..extra);
            }
        });
        Self { last, listening }
    }

    /// Why no connection came about.
    pub async fn trouble(self) -> Trouble {
        let _ = timeout(LAST_WORDS, self.listening).await;
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        trouble_in(&String::from_utf8_lossy(&last))
    }
}

fn trouble_in(words: &str) -> Trouble {
    let words = words.to_lowercase();
    let says = |parts: [&str; 2]| parts.iter().any(|part| words.contains(part));
    if says([
        "host key verification failed",
        "remote host identification has changed",
    ]) {
        return Trouble::Ssh("SSH host key verification failed");
    }
    if says(["permission denied", "authentication failed"]) {
        return Trouble::Ssh("SSH authentication failed");
    }
    Trouble::Unreachable
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::adapters::files::TestFolder;

    #[test]
    fn finds_the_host_among_all_settings() {
        let settings = "user git\nhostname GitHub.com.\nport 22\n";
        assert_eq!(host_in(settings).as_deref(), Some("github.com"));
        assert_eq!(host_in("user git\n"), None);
    }

    fn place(host: &str, port: Option<u16>) -> SshPlace {
        SshPlace {
            host: host.into(),
            port,
            daemon_port: 6869,
        }
    }

    #[test]
    fn ssh_asks_nothing_and_leads_to_the_daemon() {
        let usual = "-T -o BatchMode=yes -o ConnectTimeout=10 -o ClearAllForwardings=yes \
            -o ExitOnForwardFailure=yes";
        let given = |host, port| arguments(&place(host, port)).join(" ");
        assert_eq!(
            given("me@b", Some(22)),
            format!("{usual} -p 22 -W 127.0.0.1:6869 me@b")
        );
        assert_eq!(given("b", None), format!("{usual} -W 127.0.0.1:6869 b"));
    }

    #[test]
    fn tells_a_refusal_from_a_machine_that_is_away() {
        let key = Trouble::Ssh("SSH host key verification failed");
        let user = Trouble::Ssh("SSH authentication failed");
        for (words, trouble) in [
            ("Host key verification failed.\r\n", &key),
            ("@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @", &key),
            ("me@b: Permission denied (publickey).", &user),
            (
                "ssh: connect to host b port 22: Connection refused",
                &Trouble::Unreachable,
            ),
            ("", &Trouble::Unreachable),
        ] {
            assert_eq!(&trouble_in(words), trouble, "{words}");
        }
    }

    /// A shell script in the place of `ssh`. The arguments for `ssh` come after it.
    fn stand_in(script: &str) -> (Tunnel, Words) {
        let mut shell = command("sh");
        shell.args(["-c", script, "ssh"]);
        Tunnel::through(shell, &place("b", None)).unwrap()
    }

    #[tokio::test]
    async fn carries_bytes_both_ways() {
        let (mut tunnel, _words) = stand_in("exec cat");
        tunnel.write_all(b"hello").await.unwrap();
        let mut back = [0; 5];
        tunnel.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"hello");
    }

    #[tokio::test]
    async fn hears_why_ssh_gave_up() {
        let script = "seq 5000 >&2; echo 'Permission denied (publickey).' >&2; exit 255";
        let (mut tunnel, words) = stand_in(script);
        let mut nothing = vec![];
        tunnel.read_to_end(&mut nothing).await.unwrap();
        assert!(nothing.is_empty());
        let trouble = words.trouble().await;
        assert_eq!(trouble, Trouble::Ssh("SSH authentication failed"));
    }

    #[tokio::test]
    async fn what_was_written_last_still_arrives() {
        let folder = TestFolder::new();
        let file = folder.0.join("arrived");
        let script = format!("sleep 0.3; cat > '{}'", file.display());
        let (mut tunnel, _words) = stand_in(&script);
        tunnel.write_all(b"last").await.unwrap();
        drop(tunnel);
        let arrives = async {
            while std::fs::read(&file).unwrap_or_default() != b"last" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(5), arrives).await.unwrap();
    }

    #[tokio::test]
    async fn an_ssh_that_does_not_end_is_stopped() {
        let (tunnel, words) = stand_in("exec sleep 60");
        drop(tunnel);
        // Its pipe closes with it.
        timeout(REST * 3, words.listening).await.unwrap().unwrap();
    }
}
