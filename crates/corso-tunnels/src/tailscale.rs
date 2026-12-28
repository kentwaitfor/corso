//! Tailscale's Funnel, which gives this computer a lasting address. The user installs Tailscale and signs in.
//!
//! The program stays in the foreground, so that Tailscale takes the tunnel down when it ends for any reason. With
//! `--bg` a target could stay public without anybody who looks after it.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use corso_protocol::{TunnelProviderAvailability as Availability, TunnelStability};
use futures_util::future::BoxFuture;
use serde_json::Value;
use tokio::sync::Mutex as Turn;

use crate::port::{About, Broken, News, Report, Stop, TunnelProvider};
use crate::programs::{Trouble, ask, available, keep, unavailable};
use crate::target::Target;

const DOCS: &str = "https://tailscale.com/kb/1223/funnel";
const INSTALL: &str = "https://tailscale.com/download";
/// Tailscale offers no others for this.
const PORTS: [u64; 3] = [443, 8443, 10000];

pub struct Tailscale {
    about: About,
    program: String,
    /// The ports that our own tunnels have.
    ours: Mutex<BTreeSet<u64>>,
    /// Held while somebody looks for a port.
    turn: Turn<()>,
}

impl Default for Tailscale {
    fn default() -> Self {
        Self::new("tailscale".into())
    }
}

/// Why Tailscale cannot open a tunnel now.
struct Refused {
    reason: String,
    install: Option<&'static str>,
    hint: &'static str,
}

/// A port that is ours until this is dropped.
struct Taken<'a> {
    port: u64,
    ours: &'a Mutex<BTreeSet<u64>>,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        lock(self.ours).remove(&self.port);
    }
}

fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Every change is a single step, so what is inside is whole after a panic.
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tailscale {
    fn new(program: String) -> Self {
        Self {
            about: About {
                id: "tailscale-funnel".into(),
                plugin: "tailscale-funnel".into(),
                label: "Tailscale Funnel".into(),
                description: Some(
                    "Expose local HTTP endpoints on your Tailscale MagicDNS hostname via Funnel."
                        .into(),
                ),
                docs: Some(DOCS.into()),
            },
            program,
            ours: Mutex::default(),
            turn: Turn::default(),
        }
    }

    /// The name of this computer, if it may have a funnel.
    async fn name(&self) -> Result<String, Refused> {
        let refused = |reason: String, install, hint| Refused {
            reason,
            install,
            hint,
        };
        let program = &self.program;
        let printed = ask(program, &["status", "--json"]).await;
        let printed = printed.map_err(|trouble| match trouble {
            Trouble::Missing(_) => refused(
                format!("{program} CLI is not installed or not on PATH."),
                Some(INSTALL),
                "Install Tailscale and make sure the tailscale CLI is on PATH.",
            ),
            trouble => refused(
                format!("Tailscale is not running or could not be queried: {trouble}"),
                None,
                "Start Tailscale and run `tailscale status` to verify connectivity.",
            ),
        })?;
        let status: Value = serde_json::from_str(&printed.output).map_err(|_| {
            refused(
                "Could not parse output from `tailscale status --json`.".into(),
                None,
                "Verify that your Tailscale CLI is up to date.",
            )
        })?;
        let state = status["BackendState"].as_str().unwrap_or("unknown");
        if state != "Running" {
            return Err(refused(
                format!("Tailscale is not connected (state: {state})."),
                None,
                "Run `tailscale up` and sign in to your tailnet.",
            ));
        }
        let this = &status["Self"];
        let name = this["DNSName"].as_str().unwrap_or_default();
        let name = name.trim().trim_end_matches('.');
        if name.is_empty() {
            return Err(refused(
                "MagicDNS is not enabled for this Tailscale node.".into(),
                None,
                "Enable MagicDNS in the Tailscale admin console.",
            ));
        }
        if !may_funnel(this) {
            return Err(refused(
                "Tailscale Funnel is not enabled for this node or tailnet.".into(),
                Some(DOCS),
                "Enable HTTPS certificates and Funnel in your Tailscale admin console and ACL policy.",
            ));
        }
        Ok(name.to_owned())
    }

    /// Finds a port that nobody uses. If Tailscale does not say which are in use, none counts as free, because a
    /// tunnel would replace what the user has there.
    async fn take_port(&self) -> Result<Taken<'_>, Broken> {
        let _turn = self.turn.lock().await;
        let printed = ask(&self.program, &["funnel", "status", "--json"]).await;
        let printed = printed.map_err(|why| {
            Broken(format!(
                "Could not read the current Tailscale Funnel configuration: {why}"
            ))
        })?;
        let status = match printed.output.trim() {
            "" => Value::Null,
            status => serde_json::from_str(status).map_err(|_| {
                Broken("Could not parse output from `tailscale funnel status --json`.".into())
            })?,
        };
        let used = used_ports(&status);
        let mut ours = lock(&self.ours);
        let mut free = PORTS.into_iter();
        let free = free.find(|port| !used.contains(port) && !ours.contains(port));
        let port = free.ok_or_else(|| {
            Broken(
                "All 3 Tailscale Funnel HTTPS ports (443, 8443, 10000) are already in use. \
                 Close an existing Funnel exposure before opening another."
                    .into(),
            )
        })?;
        ours.insert(port);
        let ours = &self.ours;
        Ok(Taken { port, ours })
    }

    async fn run(&self, target: &Target, report: &Report, mut stop: Stop) -> Result<(), Broken> {
        report.tell(News::Connecting { detail: None });
        let prepare = async {
            let name = self.name().await;
            let name = name.map_err(|refused| Broken(refused.reason))?;
            Ok((name, self.take_port().await?))
        };
        let (name, taken) = tokio::select! {
            prepared = prepare => prepared?,
            // There is no tunnel yet, so nobody hears of an end.
            () = stop.asked() => return Err(Broken("The operation was aborted".into())),
        };
        let port = taken.port;
        let public = match port {
            443 => format!("https://{name}"),
            port => format!("https://{name}:{port}"),
        };
        let (https, url) = (format!("--https={port}"), target.url());
        let (mut is_ready, mut last) = (false, String::new());
        let asked = stop.clone();
        let arguments = ["funnel", &https, &url];
        let ended = keep(&self.program, &arguments, &mut stop, |_, text| {
            for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
                line.clone_into(&mut last);
                let says_so = line
                    .to_ascii_lowercase()
                    .contains("available on the internet");
                if says_so && !is_ready && !asked.is_asked() {
                    is_ready = true;
                    report.tell(News::Ready {
                        url: public.clone(),
                        stability: Some(TunnelStability::Stable),
                        detail: None,
                    });
                }
            }
        })
        .await;
        if stop.is_asked() {
            let reason = Some("aborted".into());
            report.tell(News::Closed { reason });
            return Ok(());
        }
        let not_started = |why: &dyn fmt::Display| {
            Broken(format!(
                "Failed to start Tailscale Funnel on HTTPS port {port}{why}"
            ))
        };
        let code = ended.map_err(|trouble| not_started(&format_args!(": {trouble}")))?;
        let detail = match last.is_empty() {
            true => String::new(),
            false => format!(": {last}"),
        };
        let shown = code.map_or("null".into(), |code| code.to_string());
        if !is_ready {
            return Err(not_started(&format_args!(" (code {shown}){detail}")));
        }
        if code == Some(0) {
            report.tell(News::Closed { reason: None });
            return Ok(());
        }
        let message = format!("tailscale funnel exited with code {shown}{detail}");
        report.tell(News::Failed {
            message: message.clone(),
            recoverable: false,
        });
        Err(Broken(message))
    }
}

/// Whether the user's network lets this computer have a funnel.
fn may_funnel(this: &Value) -> bool {
    let is_funnel = |name: &str| name.to_ascii_lowercase().contains("funnel");
    let listed = this["Capabilities"].as_array().into_iter().flatten();
    let mut listed = listed.filter_map(Value::as_str);
    let mapped = this["CapMap"].as_object().into_iter().flatten();
    let mut mapped = mapped.filter(|(_, value)| !value.is_null() && **value != false);
    listed.any(is_funnel) || mapped.any(|(name, _)| is_funnel(name))
}

/// The ports that Tailscale serves something on already.
fn used_ports(status: &Value) -> BTreeSet<u64> {
    let names = |list: &str| status[list].as_object().into_iter().flatten();
    let is_on = |value: &Value| match value {
        Value::Null | Value::Bool(false) => false,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        _ => true,
    };
    let served = names("TCP").chain(names("Web"));
    let allowed = names("AllowFunnel").filter(|(_, value)| is_on(value));
    let port_of = |name: &str| {
        let name = name.trim();
        let port = name.rsplit_once(':').map_or(name, |(_, port)| port);
        let is_number = port.bytes().all(|one| one.is_ascii_digit());
        port.parse().ok().filter(|_| is_number)
    };
    let all = served.chain(allowed);
    all.filter_map(|(name, _)| port_of(name)).collect()
}

impl TunnelProvider for Tailscale {
    fn about(&self) -> &About {
        &self.about
    }

    fn status(&self) -> BoxFuture<'_, Result<Availability, Broken>> {
        Box::pin(async {
            Ok(match self.name().await {
                Ok(name) => available(name),
                Err(it) => unavailable(it.reason, it.install, Some(it.hint)),
            })
        })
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

    /// A stand-in whose funnels are files with their target, as long as they run. It writes down how it was called.
    fn with(folder: &TestFolder, status: &Value, funnels: &str) -> Arc<Tailscale> {
        fs::write(folder.0.join("status"), status.to_string()).unwrap();
        fs::create_dir_all(folder.0.join("ports")).unwrap();
        let text = format!(
            r#"cd '{}'
echo "$*" >> calls
case "$1 $2" in
"status --json") cat status ;;
"funnel status") {funnels} ;;
"funnel --https="*)
    port="ports/${{2#--https=}}"
    echo "$3" > "$port"
    trap 'rm "$port"; exit' TERM
    echo "Available on the internet:"
    while :; do sleep 0.05; done ;;
*) echo "unexpected: $*" >&2; exit 1 ;;
esac"#,
            folder.0.display()
        );
        let program = program(folder, "tailscale", &text);
        Arc::new(Tailscale::new(program))
    }

    /// Says which ports are in use, as Tailscale does it.
    const FUNNELS: &str = r#"list=; for it in $(ls ports); do list="$list\"$it\":{},"; done; echo "{\"TCP\":{${list%,}}}""#;

    fn running() -> Value {
        json!({
            "BackendState": "Running",
            "Self": {
                "DNSName": "devbox.tailnet.ts.net.",
                "Capabilities": ["https://tailscale.com/cap/funnel-v1"],
            },
        })
    }

    #[tokio::test]
    async fn what_is_missing_is_told_with_what_to_do() {
        let missing = Tailscale::new("/nowhere/tailscale".into());
        let expected = unavailable(
            "/nowhere/tailscale CLI is not installed or not on PATH.".into(),
            Some(INSTALL),
            Some("Install Tailscale and make sure the tailscale CLI is on PATH."),
        );
        assert_eq!(missing.status().await, Ok(expected));

        let folder = TestFolder::new();
        let this = |this: Value| json!({ "BackendState": "Running", "Self": this });
        for (status, why) in [
            (
                json!({ "BackendState": "NeedsLogin", "Self": {} }),
                "Tailscale is not connected (state: NeedsLogin).",
            ),
            (json!(null), "Tailscale is not connected (state: unknown)."),
            (
                this(json!({ "DNSName": "" })),
                "MagicDNS is not enabled for this Tailscale node.",
            ),
            (
                this(json!({ "DNSName": "a.", "Capabilities": [], "CapMap": { "funnel": null } })),
                "Tailscale Funnel is not enabled for this node or tailnet.",
            ),
        ] {
            let provider = with(&folder, &status, FUNNELS);
            assert_eq!(reason(provider.status().await), why);
            let opened = open(&provider, "127.0.0.1", 1);
            assert_eq!(opened.done.await.unwrap(), Err(Broken(why.into())));
        }
        let mapped = this(json!({ "DNSName": "a.b..", "CapMap": { "https://x/Funnel": [] } }));
        let provider = with(&folder, &mapped, FUNNELS);
        assert_eq!(provider.status().await, Ok(available("a.b".into())));
    }

    #[tokio::test]
    async fn there_are_three_ports_for_tunnels() {
        let folder = TestFolder::new();
        let provider = with(&folder, &running(), FUNNELS);
        let mut first = open(&provider, "127.0.0.1", 3001);
        assert_eq!(first.url().await, "https://devbox.tailnet.ts.net");
        let mut second = open(&provider, "127.0.0.1", 3002);
        assert_eq!(second.url().await, "https://devbox.tailnet.ts.net:8443");
        let mut third = open(&provider, "127.0.0.1", 3003);
        assert_eq!(third.url().await, "https://devbox.tailnet.ts.net:10000");
        let fourth = open(&provider, "127.0.0.1", 3004).done.await.unwrap();
        assert_eq!(
            fourth.unwrap_err().to_string(),
            "All 3 Tailscale Funnel HTTPS ports (443, 8443, 10000) are already in use. \
             Close an existing Funnel exposure before opening another."
        );

        assert_eq!(second.close().await, [aborted()]);
        let ports = folder.0.join("ports");
        assert!(!ports.join("8443").exists() && ports.join("443").exists());
        let mut again = open(&provider, "::1", 3004);
        assert_eq!(again.url().await, "https://devbox.tailnet.ts.net:8443");
        assert_eq!(lines(&ports.join("8443")), ["http://[::1]:3004"]);
        for opened in [first, third, again] {
            opened.close().await;
        }
        assert_eq!(fs::read_dir(ports).unwrap().count(), 0);
        let calls = lines(&folder.0.join("calls"));
        assert!(calls.contains(&"funnel --https=443 http://127.0.0.1:3001".to_owned()));
        assert!(!calls.iter().any(|call| call.contains("--bg")));
    }

    #[tokio::test]
    async fn no_port_counts_as_free_if_tailscale_does_not_say_so() {
        let folder = TestFolder::new();
        for (funnels, why) in [
            (
                "echo no >&2; exit 1",
                "Could not read the current Tailscale Funnel configuration: Command failed: ",
            ),
            (
                "echo no",
                "Could not parse output from `tailscale funnel status --json`.",
            ),
        ] {
            let provider = with(&folder, &running(), funnels);
            let failed = open(&provider, "127.0.0.1", 1).done.await.unwrap();
            let failed = failed.unwrap_err().to_string();
            assert!(failed.starts_with(why), "{failed}");
        }
        let calls = lines(&folder.0.join("calls"));
        assert!(!calls.iter().any(|call| call.contains("--https")));
        // Saying nothing means that there are none.
        let provider = with(&folder, &running(), ":");
        let mut opened = open(&provider, "127.0.0.1", 1);
        opened.url().await;
        opened.close().await;
    }

    #[test]
    fn the_ports_in_use_are_found_in_all_places() {
        let status = json!({
            "TCP": { "443": {}, "x": {} },
            "Web": { "devbox.ts.net:8443": {} },
            "AllowFunnel": { "devbox.ts.net:10000": true, "devbox.ts.net:1": false },
        });
        assert_eq!(used_ports(&status), BTreeSet::from(PORTS));
        for none in [json!(null), json!([]), json!({ "TCP": null })] {
            assert_eq!(used_ports(&none), BTreeSet::new());
        }
    }
}
