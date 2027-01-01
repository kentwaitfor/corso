//! A machine of its own for a daemon: the port's own program, with data, projects and a home folder that nothing else
//! uses.

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use serde_json::{Value, json};

/// What agents and code hosts would use with somebody's account, as in the list of the comparison tool, and what could
/// open a tunnel. The two plugins for tunnels are a part of the daemon and can't be turned off, but do nothing without
/// their programs.
const HIDDEN: [&str; 20] = [
    "claude",
    "codex",
    "opencode",
    "copilot",
    "cursor-agent",
    "pi",
    "omp",
    "agy",
    "gemini",
    "goose",
    "hermes",
    "vibe-acp",
    "muse",
    "fx",
    "hoplite",
    "gh",
    "glab",
    "tea",
    "cloudflared",
    "tailscale",
];

/// All providers of Paseo that start a program. The one that answers without an AI service stays.
const PROVIDERS: [&str; 9] = [
    "claude",
    "codex",
    "copilot",
    "opencode",
    "pi",
    "omp",
    "antigravity",
    "mistral-vibe",
    "muse",
];

pub(super) struct Machine {
    folder: PathBuf,
    port: u16,
    _claim: TcpListener,
}

/// A port that stays free for the daemon while it restarts. It is below those that systems hand out, and whoever has the
/// port before it may use it. The tool that compares two daemons takes its ports in the same way.
fn free_port() -> (u16, TcpListener) {
    let first = 20_000 + 2 * (std::process::id() % 4_000) as u16;
    let others = (0..4_000).map(|more| 20_000 + (first - 20_000 + 2 * more) % 8_000);
    let bind = |port: u16| TcpListener::bind(("127.0.0.1", port)).ok();
    let mut free = others.filter_map(|port| {
        let claim = bind(port)?;
        bind(port + 1).map(|_| (port + 1, claim))
    });
    free.next().expect("a free port")
}

impl Machine {
    /// Its daemon runs, and knows no project.
    pub(super) fn start(name: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("corso-session-{name}-{}", std::process::id()));
        // One can be left over from a run that was stopped.
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        // The system's temporary folder can be a link, and the daemon tells where that leads.
        let folder = folder.canonicalize().unwrap();
        let (port, claim) = free_port();
        let nobody = claim.local_addr().unwrap().to_string();
        let machine = Self {
            folder,
            port,
            _claim: claim,
        };
        for own in [machine.home(), machine.data(), machine.programs()] {
            fs::create_dir_all(own).unwrap();
        }
        machine.link_programs();
        let off = PROVIDERS.map(|id| (id.to_owned(), json!({ "enabled": false })));
        let off = serde_json::Map::from_iter(off);
        // `start` leaves out what variables say about the address, and would take the usual port. The relay is off anyway
        // unless something turns it on, and then it is looked for where nobody answers.
        let relay = json!({ "enabled": false, "endpoint": nobody, "useTls": false });
        let settings = json!({
            "version": 1,
            "daemon": { "listen": format!("127.0.0.1:{port}"), "relay": relay },
            "features": { "dictation": { "enabled": false }, "voiceMode": { "enabled": false } },
            "agents": { "providers": off },
            "pluginsEnabled": false,
        });
        fs::write(machine.data().join("config.json"), settings.to_string()).unwrap();
        let who =
            "[user]\nname = Somebody\nemail = somebody@example.com\n[init]\ndefaultBranch = main\n";
        fs::write(machine.home().join(".gitconfig"), who).unwrap();
        machine.daemon("start");
        machine
    }

    /// Where the daemon listens.
    pub(super) fn port(&self) -> u16 {
        self.port
    }

    fn home(&self) -> PathBuf {
        self.folder.join("home")
    }

    fn data(&self) -> PathBuf {
        self.folder.join("data")
    }

    fn programs(&self) -> PathBuf {
        self.folder.join("programs")
    }

    /// Everything that the system came with, but nothing that could reach somebody's account.
    fn link_programs(&self) {
        for folder in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = entry.file_name();
                if HIDDEN.iter().all(|hidden| name != *hidden) {
                    // The first folder with a program wins, and some are the same folder.
                    let _ = symlink(entry.path(), self.programs().join(name));
                }
            }
        }
    }

    /// Runs a program as the daemon would, with none of the variables of whoever runs the tests.
    fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(program.as_ref());
        command
            .env_clear()
            .env("PATH", self.programs())
            .env("HOME", self.home())
            .env("SHELL", "/bin/sh")
            .env("LANG", "C.UTF-8")
            .env("TZ", "UTC")
            .env("PS1", "$ ")
            .env("PASEO_NODE_ENV", "development")
            .env("PASEO_HOME", self.data())
            .env("PASEO_SERVER_ID", SERVER);
        command
    }

    /// What its owner can tell the daemon to do: `start`, `stop` or `restart`.
    #[track_caller]
    pub(super) fn daemon(&self, order: &str) {
        done(&mut self.order(order));
    }

    fn order(&self, order: &str) -> Command {
        let program = program();
        assert!(program.exists(), "first: cargo build -p corso-daemon");
        let mut command = self.command(program);
        command.arg(order);
        command
    }

    #[track_caller]
    pub(super) fn git(&self, folder: &Path, arguments: &str) -> String {
        let git = self.programs().join("git");
        let done = done(
            self.command(git)
                .current_dir(folder)
                .args(arguments.split(' ')),
        );
        String::from_utf8(done.stdout).unwrap().trim().to_owned()
    }

    /// A repository with one commit, which has one file.
    pub(super) fn repository(&self, name: &str) -> PathBuf {
        let folder = self.home().join(name);
        fs::create_dir_all(&folder).unwrap();
        self.git(&folder, "init -q");
        fs::write(folder.join("README.md"), "# Hello\n").unwrap();
        self.git(&folder, "add .");
        self.git(&folder, "commit -qm First");
        folder
    }

    /// Another repository that this one is pushed to.
    pub(super) fn remote(&self, folder: &Path) -> PathBuf {
        let far = self.home().join("far.git");
        let path = far.to_str().unwrap();
        self.git(folder, &format!("init -q --bare {path}"));
        self.git(folder, &format!("remote add origin {path}"));
        self.git(folder, "push -qu origin main");
        far
    }
}

pub(super) const SERVER: &str = "srv_session";

impl Drop for Machine {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let log = fs::read_to_string(self.data().join("daemon.log")).unwrap_or_default();
            let start = |line: &str| line.chars().take(200).collect::<String>();
            let lines: Vec<_> = log.lines().map(start).collect();
            eprintln!("{}", lines[lines.len().saturating_sub(12)..].join("\n"));
        }
        // It ends the terminals too. The daemon may not even have started.
        let _ = self.order("stop").output();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// The daemon as Cargo built it last. Cargo knows where, because everybody can choose another folder for that.
fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let workspace = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
        let told = done(
            Command::new(env!("CARGO"))
                .args(["metadata", "--no-deps", "--format-version", "1"])
                .args(["--manifest-path", workspace]),
        );
        let told: Value = serde_json::from_slice(&told.stdout).unwrap();
        let built = told["target_directory"].as_str().unwrap();
        Path::new(built).join("debug/corso-daemon")
    })
}

#[track_caller]
fn done(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?} failed: {said}");
    output
}
