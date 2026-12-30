use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use super::notes::UnreadNote;
use super::turns::turn;

use corso_system::log_values::{Json, Shared};
use corso_system::starting::Start;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const LIMIT: Duration = Duration::from_secs(30);
/// For a command that changes something. It can take a while, for example because of the user's hooks.
const LONG_LIMIT: Duration = Duration::from_secs(120);
/// How much a command may print, in bytes.
pub const LONGEST: usize = 20 * 1024 * 1024;
const LONGEST_ERROR: usize = 2048;

/// Settings that no repository can change.
const SETTINGS: [&str; 6] = [
    "-c",
    "core.quotepath=false",
    // A repository could name a program here, and Git would run it.
    "-c",
    "core.fsmonitor=false",
    // A folder that only looks like a repository could bring such settings along.
    "-c",
    "safe.bareRepository=explicit",
];

/// Why a command said nothing useful. The texts are Paseo's, because clients show them.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error("Git command failed: git {command} (exit code: {code}, signal: {signal})\n{said}")]
    Refused {
        command: String,
        code: String,
        signal: String,
        said: String,
        /// What it printed besides its errors.
        printed: String,
    },
    #[error("Git command timed out after {}ms: git {command}", limit.as_millis())]
    TookTooLong { command: String, limit: Duration },
    #[error("{0} exceeded the git output limit")]
    TooLong(&'static str),
    /// The folder is gone, or there is no Git.
    #[error("spawn git ENOENT")]
    NotStarted,
    /// What Paseo wrote down about the worktree is no use.
    #[error(transparent)]
    Note(#[from] UnreadNote),
    #[error(transparent)]
    System(#[from] std::io::Error),
}

pub struct Printed {
    pub bytes: Vec<u8>,
    /// The command printed more than this.
    pub is_cut: bool,
}

impl Printed {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    /// The text, if this is all of it. `what` names it for the user.
    pub fn whole(self, what: &'static str) -> Result<String, Failure> {
        match self.is_cut {
            true => Err(Failure::TooLong(what)),
            false => Ok(self.text()),
        }
    }
}

/// A command, which only reads unless it [`Call::changes`].
pub struct Call<'a> {
    folder: &'a str,
    args: Vec<String>,
    index: Option<&'a Path>,
    input: String,
    also_fine: Option<i32>,
    longest: usize,
    limit: Duration,
    changes: bool,
    /// Nobody may be asked for a password.
    alone: bool,
    /// Somebody reads what Git says when it fails.
    in_english: bool,
    /// How much of that is kept, in bytes.
    longest_error: usize,
    variables: Vec<(&'static str, OsString)>,
    /// The log tells about it at the lowest level.
    traced: bool,
}

/// Runs a command as it is.
pub async fn run(folder: &str, args: &[&str]) -> Result<Printed, Failure> {
    Call::new(folder, args).run().await
}

impl<'a> Call<'a> {
    pub fn new(folder: &'a str, args: &[&str]) -> Self {
        Self {
            folder,
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
            index: None,
            input: String::new(),
            also_fine: None,
            longest: LONGEST,
            limit: LIMIT,
            changes: false,
            alone: false,
            in_english: false,
            longest_error: LONGEST_ERROR,
            variables: Vec::new(),
            traced: false,
        }
    }

    pub fn and(mut self, args: &[&str]) -> Self {
        self.args.extend(args.iter().map(|&arg| arg.to_owned()));
        self
    }

    /// Only these files. Nothing in their names has a meaning of its own.
    pub fn about<'b>(mut self, paths: impl IntoIterator<Item = &'b str>) -> Self {
        self.args.push("--".into());
        let paths = paths.into_iter().map(|path| format!(":(literal){path}"));
        self.args.extend(paths);
        self
    }

    /// Reads this index, and not the one of the user.
    pub fn index(mut self, file: Option<&'a Path>) -> Self {
        self.index = file;
        self
    }

    pub fn input(mut self, text: String) -> Self {
        self.input = text;
        self
    }

    /// The command does not fail if it ends with this code.
    pub fn also_fine(mut self, code: i32) -> Self {
        self.also_fine = Some(code);
        self
    }

    /// The command changes something for the user.
    pub fn changes(mut self) -> Self {
        self.changes = true;
        self.limit = LONG_LIMIT;
        self
    }

    /// Like [`Self::changes`], but for this long at most.
    pub fn changes_within(mut self, limit: Duration) -> Self {
        self.changes = true;
        self.limit = limit;
        self
    }

    /// Like [`Self::changes`], but without asking the user for anything, and for this long at most.
    pub fn alone(mut self, limit: Duration) -> Self {
        self.changes = true;
        self.alone = true;
        self.limit = limit;
        self
    }

    pub fn in_english(mut self) -> Self {
        self.in_english = true;
        self
    }

    /// Keeps this much of what Git says when it fails.
    pub fn hears(mut self, bytes: usize) -> Self {
        self.longest_error = bytes;
        self
    }

    pub fn variables(
        mut self,
        variables: impl IntoIterator<Item = (&'static str, OsString)>,
    ) -> Self {
        self.variables.extend(variables);
        self
    }

    /// Tells the log when it starts and how it ends, as Paseo does for some commands. The log shows
    /// all arguments, but nothing secret in an address.
    pub fn traced(mut self) -> Self {
        self.traced = true;
        self
    }

    /// Stops the command after so many bytes.
    pub fn at_most(mut self, bytes: usize) -> Self {
        self.longest = bytes;
        self
    }

    pub async fn run(self) -> Result<Printed, Failure> {
        // The time only counts from when the command starts.
        let _turn = turn().await;
        let trace = Trace::of(&self);
        let done = tokio::time::timeout(self.limit, self.read(trace.as_ref())).await;
        if done.is_err()
            && let Some(trace) = &trace
        {
            trace.closed(None, 0, 0, false);
        }
        done.unwrap_or_else(|_| {
            Err(Failure::TookTooLong {
                command: self.args.join(" "),
                limit: self.limit,
            })
        })
    }

    async fn read(&self, trace: Option<&Trace>) -> Result<Printed, Failure> {
        let mut command = Command::new("git");
        command
            .args(SETTINGS)
            .args(&self.args)
            .current_dir(self.folder)
            .env("GIT_TERMINAL_PROMPT", "0")
            // With this, the mark for a plain path would be part of the path.
            .env_remove("GIT_LITERAL_PATHSPECS")
            .stdin(match self.input.is_empty() {
                true => Stdio::null(),
                false => Stdio::piped(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if !self.changes {
            // Without this, reading can take a lock that the user's own Git command needs.
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        if self.in_english {
            command.env("LC_ALL", "C");
        }
        if self.alone {
            command
                .env("GIT_ASKPASS", "")
                .env("SSH_ASKPASS", "")
                .env("SSH_ASKPASS_REQUIRE", "never")
                .env("GCM_INTERACTIVE", "0");
        }
        if let Some(index) = self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        command.envs(self.variables.iter().map(|(name, value)| (name, value)));
        let mut child = command.start().map_err(|error| {
            if let Some(trace) = trace {
                trace.failed(&error);
            }
            match error.kind() {
                ErrorKind::NotFound => Failure::NotStarted,
                _ => error.into(),
            }
        })?;
        let stdin = child.stdin.take();
        let write = async {
            if let Some(mut stdin) = stdin {
                // A command that has read enough closes this early, and then says how it went.
                let _ = stdin.write_all(self.input.as_bytes()).await;
            }
            Ok(())
        };
        let (printed, said, ()) = tokio::try_join!(
            up_to(self.longest, child.stdout.take()),
            start_of(self.longest_error, child.stderr.take()),
            write,
        )?;
        let closed = |status| {
            if let Some(trace) = trace {
                let (out, err) = (printed.bytes.len(), said.bytes.len());
                trace.closed(status, out, err, printed.is_cut);
            }
        };
        if printed.is_cut {
            closed(None);
            // The command waits until somebody reads the rest, and ends when it is dropped.
            return Ok(printed);
        }
        let status = child.wait().await?;
        closed(Some(status));
        if status.success() || (self.also_fine.is_some() && status.code() == self.also_fine) {
            return Ok(printed);
        }
        let or = |number: Option<i32>, none: &str| number.map_or(none.into(), |it| it.to_string());
        let said = said.text();
        Err(Failure::Refused {
            command: self.args.join(" "),
            code: or(status.code(), "null"),
            signal: or(status.signal(), "none"),
            printed: printed.text(),
            said: match said.trim() {
                "" => "(no stderr)".into(),
                said => said.into(),
            },
        })
    }
}

/// A command that the log tells about, with the words and names of Paseo.
struct Trace {
    shared: Shared,
    since: Instant,
}

impl Trace {
    /// `None` if nobody reads it.
    fn of(call: &Call) -> Option<Self> {
        if !call.traced || !tracing::enabled!(tracing::Level::TRACE) {
            return None;
        }
        let mut variables: Vec<_> = call.variables.iter().map(|(name, _)| *name).collect();
        variables.extend((!call.changes).then_some("GIT_OPTIONAL_LOCKS"));
        variables.extend(call.in_english.then_some("LC_ALL"));
        variables.sort_unstable();
        let args: Vec<_> = call.args.iter().map(|arg| without_secrets(arg)).collect();
        let fine: Vec<_> = [0].into_iter().chain(call.also_fine).collect();
        let shared = Shared::of([
            ("command", "git".into()),
            ("args", args.into()),
            ("cwd", call.folder.into()),
            ("timeout", millis(call.limit).into()),
            ("maxOutputBytes", call.longest.into()),
            ("acceptExitCodes", fine.into()),
            ("envOverlayKeys", variables.into()),
        ]);
        tracing::trace!(module = SERVICE, ?shared, "Spawning git command");
        Some(Self {
            shared,
            since: Instant::now(),
        })
    }

    /// `status` is `None` if the daemon stopped it. `err` counts only what is kept.
    fn closed(&self, status: Option<ExitStatus>, out: usize, err: usize, truncated: bool) {
        tracing::trace!(
            module = SERVICE,
            shared = ?self.shared,
            durationMs = millis(self.since.elapsed()),
            exitCode = ?Json(status.and_then(|status| status.code())),
            signal = ?Json(status.and_then(|status| status.signal())),
            truncated,
            stdoutBytes = out,
            stderrBytes = err,
            "Git command closed"
        );
    }

    fn failed(&self, error: &std::io::Error) {
        tracing::trace!(
            module = SERVICE,
            shared = ?self.shared,
            %error,
            durationMs = millis(self.since.elapsed()),
            "Git command process error"
        );
    }
}

/// What the log shows of an argument. An address can hold a password or a token, as in
/// `https://name:token@host/path?token=1`. Paseo writes that down, and we leave it out.
fn without_secrets(arg: &str) -> String {
    let (scheme, rest) = match arg.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        // In `git@host:path` there is nothing to hide, but in `name:token@host:path` there is.
        None => match arg.rsplit_once('@') {
            Some((user, place)) if user.contains(':') => return format!("{HIDDEN}@{place}"),
            _ => return arg.into(),
        },
    };
    // Whatever is before the last of these can be part of a password that nobody encoded.
    let (user, place) = match rest.rsplit_once('@') {
        Some((_, place)) => (format!("{HIDDEN}@"), place),
        None => (String::new(), rest),
    };
    match place.find(['?', '#']) {
        Some(end) => format!("{scheme}{user}{}?{HIDDEN}", &place[..end]),
        None => format!("{scheme}{user}{place}"),
    }
}

const HIDDEN: &str = "[hidden]";

/// Paseo's name for the part that looks at repositories.
const SERVICE: &str = "workspace-git-service";

fn millis(time: Duration) -> u64 {
    time.as_millis() as u64
}

/// Reads everything but only keeps the start. A hook can print a lot, and it fails if nobody reads that.
async fn start_of(
    limit: usize,
    mut from: Option<impl AsyncRead + Unpin>,
) -> std::io::Result<Printed> {
    let start = up_to(limit, from.as_mut()).await?;
    if let Some(mut rest) = from {
        tokio::io::copy(&mut rest, &mut tokio::io::sink()).await?;
    }
    Ok(start)
}

async fn up_to(limit: usize, from: Option<impl AsyncRead + Unpin>) -> std::io::Result<Printed> {
    let mut bytes = Vec::new();
    if let Some(from) = from {
        from.take(limit as u64 + 1).read_to_end(&mut bytes).await?;
    }
    let is_cut = bytes.len() > limit;
    bytes.truncate(limit);
    Ok(Printed { bytes, is_cut })
}

#[cfg(test)]
mod tests {
    use corso_system::files::TestFolder;

    use super::*;

    #[tokio::test]
    async fn says_what_went_wrong() {
        let folder = TestFolder::new();
        let error = run(folder.0.to_str().unwrap(), &["log", "-1"]).await;
        let error = error.err().unwrap().to_string();
        let (first, second) = error.split_once('\n').unwrap();
        assert_eq!(
            first,
            "Git command failed: git log -1 (exit code: 128, signal: none)"
        );
        assert!(second.contains("not a git repository"));
    }

    #[test]
    fn the_log_shows_no_secrets_of_an_address() {
        for (arg, shown) in [
            ("clone", "clone"),
            ("git@host:me/it.git", "git@host:me/it.git"),
            ("https://host/me/it.git", "https://host/me/it.git"),
            ("https://token@host/it", "https://[hidden]@host/it"),
            ("https://me:pass@host/it", "https://[hidden]@host/it"),
            ("https://me:p@s/s?@host/it", "https://[hidden]@host/it"),
            ("ssh://me:pass@host:22/it", "ssh://[hidden]@host:22/it"),
            ("me:pass@host:it", "[hidden]@host:it"),
            ("https://host/it?token=a", "https://host/it?[hidden]"),
        ] {
            assert_eq!(without_secrets(arg), shown);
        }
    }

    #[tokio::test]
    async fn a_repository_cannot_have_a_program_run() {
        let folder = TestFolder::new();
        let path = folder.0.to_str().unwrap();
        run(path, &["init", "-q"]).await.unwrap();
        let ran = folder.0.join("ran");
        let program = format!("touch {}", ran.display());
        let set = ["config", "core.fsmonitor", &program];
        run(path, &set).await.unwrap();
        run(path, &["status"]).await.unwrap();
        assert!(!ran.exists());
    }

    #[tokio::test]
    async fn a_long_text_is_cut() {
        for (limit, expected, is_cut) in [(3, "123", true), (4, "1234", false)] {
            let read = up_to(limit, Some(&b"1234"[..])).await.unwrap();
            assert_eq!((read.text().as_str(), read.is_cut), (expected, is_cut));
        }
    }

    #[tokio::test]
    async fn many_words_beside_the_answer_do_no_harm() {
        let loud = "alias.loud=!seq 100000 >&2 && echo done";
        let printed = run("/", &["-c", loud, "loud"]).await.unwrap();
        assert_eq!(printed.text(), "done\n");
    }

    #[tokio::test]
    async fn reads_long_input_and_accepts_a_code() {
        let folder = TestFolder::new();
        let path = folder.0.to_str().unwrap();
        run(path, &["init", "-q"]).await.unwrap();
        let input = "HEAD\n".repeat(100_000);
        let call = Call::new(path, &["cat-file", "--batch-check"]);
        let printed = call.input(input).run().await.unwrap();
        assert_eq!(printed.text().lines().count(), 100_000);
        let quiet = || Call::new(path, &["rev-parse", "--verify", "--quiet", "HEAD"]);
        assert!(quiet().run().await.is_err());
        assert!(quiet().also_fine(1).run().await.is_ok());
    }
}
