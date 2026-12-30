//! Cloudflare's quick tunnels, which need no account. The user installs `cloudflared`.

use std::path::{Path, PathBuf};

use corso_protocol::{TunnelProviderAvailability as Availability, TunnelStability};
use futures_util::future::BoxFuture;
use serde_json::Value;

use crate::port::{About, Broken, News, Report, Stop, TunnelProvider};
use crate::programs::{Channel, Trouble, ask, available, keep, unavailable};
use crate::target::Target;

const PROGRAM: &str = "cloudflared";
const DOCS: &str = "https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/";
const INSTALL: &str =
    "https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/";
const DOMAIN: &str = ".trycloudflare.com";

pub struct Cloudflare {
    about: About,
    /// Where Paseo keeps the settings of the plugin that does this there.
    settings: PathBuf,
}

impl Cloudflare {
    pub fn new(home: &Path) -> Self {
        Self {
            about: About {
                id: "cloudflared".into(),
                plugin: "cloudflared-tunnel".into(),
                label: "Cloudflare Tunnel".into(),
                description: Some(
                    "Expose local HTTP targets with Cloudflare quick tunnels.".into(),
                ),
                docs: Some(DOCS.into()),
            },
            settings: home.join("plugin-settings/cloudflared-tunnel/cloudflared.json"),
        }
    }

    /// The program that the user chose, or the usual one.
    async fn program(&self) -> String {
        let settings = tokio::fs::read(&self.settings).await.unwrap_or_default();
        let settings: Value = serde_json::from_slice(&settings).unwrap_or_default();
        let chosen = settings["values"]["binaryPath"].as_str().map(str::trim);
        let chosen = chosen.filter(|chosen| settings["version"] == 1 && !chosen.is_empty());
        chosen.unwrap_or(PROGRAM).to_owned()
    }

    async fn look(&self) -> Availability {
        let program = self.program().await;
        match ask(&program, &["--version"]).await {
            Ok(printed) => {
                let mut lines = printed.output.lines().chain(printed.errors.lines());
                let version = lines.find(|line| !line.trim().is_empty());
                available(match version {
                    Some(version) => format!("{} (quick tunnel)", version.trim()),
                    None => "quick tunnel".into(),
                })
            }
            Err(Trouble::Missing(_)) => unavailable(
                format!("{program} is not installed or not on PATH."),
                Some(INSTALL),
                Some("Install cloudflared and make sure it is available on PATH."),
            ),
            Err(why) => unavailable(
                format!("Failed to query {program}: {why}"),
                Some(INSTALL),
                Some("Verify that cloudflared runs cleanly from your shell."),
            ),
        }
    }

    async fn run(&self, target: &Target, report: &Report, mut stop: Stop) -> Result<(), Broken> {
        let program = self.program().await;
        report.tell(News::Connecting { detail: None });
        let url = target.url();
        let arguments = ["tunnel", "--no-autoupdate", "--url", &url];
        let mut reading = Reading {
            report,
            stop: stop.clone(),
            is_ready: false,
            last: String::new(),
        };
        let mut rests = [String::new(), String::new()];
        let ended = keep(&program, &arguments, &mut stop, |channel, text| {
            let rest = &mut rests[usize::from(channel == Channel::Errors)];
            rest.push_str(text);
            while let Some(end) = rest.find('\n') {
                reading.line(&rest[..end]);
                rest.drain(..=end);
            }
        })
        .await;
        for rest in &rests {
            reading.line(rest);
        }
        let Reading { is_ready, last, .. } = reading;
        if stop.is_asked() {
            let reason = Some("aborted".into());
            report.tell(News::Closed { reason });
            return Ok(());
        }
        let code = ended.map_err(|trouble| match trouble {
            Trouble::Missing(_) => Broken(format!(
                "{program} is not installed or not on PATH. Install cloudflared and retry."
            )),
            trouble => Broken::new(trouble),
        })?;
        let detail = match last.is_empty() {
            true => String::new(),
            false => format!(": {last}"),
        };
        if !is_ready {
            let code = code.map_or("null".into(), |code| code.to_string());
            return Err(Broken(format!(
                "cloudflared exited before tunnel became ready (code {code}){detail}"
            )));
        }
        if let Some(code) = code.filter(|code| *code != 0) {
            let message = format!("cloudflared exited with code {code}{detail}");
            report.tell(News::Failed {
                message: message.clone(),
                recoverable: false,
            });
            return Err(Broken(message));
        }
        report.tell(News::Closed { reason: None });
        Ok(())
    }
}

/// What `cloudflared` said so far.
struct Reading<'a> {
    report: &'a Report,
    stop: Stop,
    is_ready: bool,
    /// The last line that was not empty.
    last: String,
}

impl Reading<'_> {
    fn line(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        line.clone_into(&mut self.last);
        if self.is_ready || self.stop.is_asked() {
            return;
        }
        if let Some(url) = address(line) {
            self.is_ready = true;
            self.report.tell(News::Ready {
                url: url.into(),
                stability: Some(TunnelStability::Ephemeral),
                detail: None,
            });
        }
    }
}

/// The address of a tunnel in a line. `api.trycloudflare.com` makes the tunnels and is none itself.
fn address(line: &str) -> Option<&str> {
    const START: &str = "https://";
    // Only letters of ASCII change, so the places stay the same.
    let small = line.to_ascii_lowercase();
    small.match_indices(START).find_map(|(at, _)| {
        let name = &small[at + START.len()..];
        let is_part = |letter: char| letter.is_ascii_alphanumeric() || letter == '-';
        let length = name.find(|letter| !is_part(letter))?;
        let is_tunnel =
            length > 0 && name[length..].starts_with(DOMAIN) && &name[..length] != "api";
        is_tunnel.then(|| &line[at..at + START.len() + length + DOMAIN.len()])
    })
}

impl TunnelProvider for Cloudflare {
    fn about(&self) -> &About {
        &self.about
    }

    fn status(&self) -> BoxFuture<'_, Result<Availability, Broken>> {
        Box::pin(async { Ok(self.look().await) })
    }

    fn open<'a>(
        &'a self,
        target: &'a Target,
        report: &'a Report,
        stop: Stop,
    ) -> BoxFuture<'a, Result<(), Broken>> {
        Box::pin(self.run(target, report, stop))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use corso_system::files::TestFolder;
    use serde_json::json;

    use super::*;
    use crate::programs::stand_ins::{aborted, lines, open, program, reason};

    /// A provider whose settings name a stand-in with this text.
    fn with(folder: &TestFolder, text: &str) -> Arc<Cloudflare> {
        let program = program(folder, "cloudflared", text);
        with_settings(
            folder,
            &json!({ "version": 1, "values": { "binaryPath": program } }),
        )
    }

    fn with_settings(folder: &TestFolder, settings: &Value) -> Arc<Cloudflare> {
        let provider = Cloudflare::new(&folder.0);
        fs::create_dir_all(provider.settings.parent().unwrap()).unwrap();
        fs::write(&provider.settings, settings.to_string()).unwrap();
        Arc::new(provider)
    }

    #[tokio::test]
    async fn a_missing_program_is_told_with_what_to_do() {
        let folder = TestFolder::new();
        let missing = json!({ "version": 1, "values": { "binaryPath": " /nowhere/cloudflared " } });
        let provider = with_settings(&folder, &missing);
        let expected = unavailable(
            "/nowhere/cloudflared is not installed or not on PATH.".into(),
            Some(INSTALL),
            Some("Install cloudflared and make sure it is available on PATH."),
        );
        assert_eq!(provider.status().await, Ok(expected));
        let opened = open(&provider, "127.0.0.1", 1);
        assert_eq!(
            opened.done.await.unwrap().unwrap_err().to_string(),
            "/nowhere/cloudflared is not installed or not on PATH. Install cloudflared and retry."
        );
    }

    #[tokio::test]
    async fn a_quick_tunnel_opens_and_closes() {
        let folder = TestFolder::new();
        let started = folder.0.join("started");
        let provider = with(
            &folder,
            &format!(
                r#"if [ "$1" = --version ]; then echo; echo "cloudflared version 1 (built then)"; exit; fi
printf '%s\n' $$ "$@" > '{}'
echo "INF +-----------------+" >&2
printf "INF |  https://quick-demo-" >&2
sleep 0.1
echo "123.trycloudflare.com   |" >&2
exec sleep 60"#,
                started.display()
            ),
        );
        let detail = "cloudflared version 1 (built then) (quick tunnel)";
        assert_eq!(provider.status().await, Ok(available(detail.into())));

        for (host, address) in [
            ("127.0.0.1", "http://127.0.0.1:4321"),
            ("::1", "http://[::1]:4321"),
        ] {
            let mut opened = open(&provider, host, 4321);
            let url = opened.url().await;
            assert_eq!(url, "https://quick-demo-123.trycloudflare.com");
            let started = lines(&started);
            assert_eq!(
                started[1..],
                ["tunnel", "--no-autoupdate", "--url", address]
            );
            assert_eq!(opened.close().await, [aborted()]);
            let id = rustix::process::Pid::from_raw(started[0].parse().unwrap()).unwrap();
            assert!(rustix::process::test_kill_process(id).is_err());
        }
    }

    #[tokio::test]
    async fn a_tunnel_that_ends_says_why() {
        let folder = TestFolder::new();
        let refused = r#"ERR failed to request quick Tunnel: Post "https://api.trycloudflare.com/tunnel": no such host"#;
        let provider = with(&folder, &format!("echo '{refused}' >&2\nexit 1"));
        let opened = open(&provider, "127.0.0.1", 1);
        assert_eq!(
            opened.done.await.unwrap(),
            Err(Broken(format!(
                "cloudflared exited before tunnel became ready (code 1): {refused}"
            )))
        );

        let ready = "echo https://a.trycloudflare.com";
        let provider = with(&folder, &format!("{ready}\nprintf 'lost it'\nexit 2"));
        let mut opened = open(&provider, "127.0.0.1", 1);
        opened.url().await;
        let message = "cloudflared exited with code 2: lost it".to_owned();
        assert_eq!(opened.done.await.unwrap(), Err(Broken(message.clone())));
        let recoverable = false;
        let failed = News::Failed {
            message,
            recoverable,
        };
        assert_eq!(opened.news.recv().await, Some(failed));

        // A signal has no code, and Paseo takes that for a usual end.
        for end in ["exit 0", "kill -KILL $$"] {
            let provider = with(&folder, &format!("{ready}\n{end}"));
            let mut opened = open(&provider, "127.0.0.1", 1);
            opened.url().await;
            assert_eq!(opened.done.await.unwrap(), Ok(()));
            assert_eq!(
                opened.news.recv().await,
                Some(News::Closed { reason: None })
            );
        }
    }

    #[tokio::test]
    async fn a_program_that_fails_is_told() {
        let folder = TestFolder::new();
        let provider = with(&folder, "echo broken >&2\nexit 1");
        let path = folder.0.join("cloudflared");
        let path = path.display();
        assert_eq!(
            reason(provider.status().await),
            format!("Failed to query {path}: Command failed: {path} --version\nbroken\n")
        );
    }

    #[tokio::test]
    async fn settings_that_are_not_right_count_as_none() {
        let folder = TestFolder::new();
        for wrong in [
            json!({ "version": 2, "values": { "binaryPath": "other" } }),
            json!({ "version": 1, "values": { "binaryPath": " " } }),
            json!({ "version": 1, "values": { "binaryPath": 1 } }),
            json!([]),
        ] {
            assert_eq!(with_settings(&folder, &wrong).program().await, PROGRAM);
        }
        assert_eq!(
            Cloudflare::new(Path::new("/nowhere")).program().await,
            PROGRAM
        );
    }

    #[test]
    fn only_the_address_of_a_tunnel_counts() {
        for (line, found) in [
            (
                "| https://a-1.trycloudflare.com |",
                Some("https://a-1.trycloudflare.com"),
            ),
            (
                "HTTPS://A.TryCloudflare.com/x",
                Some("HTTPS://A.TryCloudflare.com"),
            ),
            (
                "https://api.trycloudflare.com https://b.trycloudflare.com",
                Some("https://b.trycloudflare.com"),
            ),
            ("https://api.trycloudflare.com/tunnel", None),
            ("https://.trycloudflare.com", None),
            ("https://a.b.trycloudflare.com", None),
            ("https://trycloudflare", None),
            ("ä https://ö.trycloudflare.com", None),
        ] {
            assert_eq!(address(line), found, "{line}");
        }
    }
}
