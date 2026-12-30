//! One client's way through a link: what it says goes out under its name here, and what comes back is only passed on
//! once the other daemon said that it is the right one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use paseo_protocol::{ClientFrame, DaemonPermission, decode};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio::time::{Instant, timeout_at};

use super::Fault;
use super::frames::Passed;
use super::link::{Came, Link, Opened};

/// Who wants to work on the other machine.
#[derive(Debug, Clone)]
pub struct Caller {
    pub source: String,
    /// The session here, or another name that stays the same.
    pub session: String,
    /// The caller's own name for the route.
    pub scope: String,
    pub permissions: Vec<DaemonPermission>,
}

/// The way there.
pub struct Speaker {
    link: Arc<Link>,
    route: String,
    own_server: String,
    caller: Caller,
    greeted: bool,
    verified: Arc<AtomicBool>,
}

/// The way back. The route ends when this is dropped.
pub struct Listener {
    link: Arc<Link>,
    route: String,
    server: String,
    counts: bool,
    count: i64,
    coming: mpsc::UnboundedReceiver<Came>,
    verified: Arc<AtomicBool>,
    until: Instant,
    _place: OwnedSemaphorePermit,
}

/// Tells the other daemon that a message is out, so that more can come.
pub struct Receipt(Option<(Arc<Link>, String, i64)>);

impl Receipt {
    pub fn give(self) {
        if let Some((link, route, sequence)) = self.0 {
            link.took(&route, sequence);
        }
    }
}

/// `until` is when the other daemon must have said who it is.
pub fn begin(
    link: Arc<Link>,
    opened: Opened,
    caller: Caller,
    own_server: String,
    server: String,
    until: Instant,
    place: OwnedSemaphorePermit,
) -> (Speaker, Listener) {
    let verified = Arc::<AtomicBool>::default();
    let speaker = Speaker {
        link: Arc::clone(&link),
        route: opened.route.clone(),
        own_server,
        caller,
        greeted: false,
        verified: Arc::clone(&verified),
    };
    let listener = Listener {
        link,
        route: opened.route,
        server,
        counts: opened.counts,
        count: 0,
        coming: opened.coming,
        verified,
        until,
        _place: place,
    };
    (speaker, listener)
}

impl Speaker {
    /// Whether anything but a hello can go out.
    pub fn is_ready(&self) -> bool {
        self.greeted && self.verified.load(Ordering::Acquire)
    }

    pub fn say(&mut self, what: Passed) -> Result<(), Fault> {
        let what = match self.greeted {
            true if !self.verified.load(Ordering::Acquire) => {
                let error = "Host identity has not been verified";
                return Err(Fault::new("host_offline", error));
            }
            true => what,
            false => self.greeting(what)?,
        };
        self.greeted = true;
        if self.link.pass(&self.route, what) {
            return Ok(());
        }
        let error = "Host buffer limit reached or transport unavailable";
        Err(Fault::new("resource_limit", error))
    }

    /// The caller's hello, with who it is here in place of what it says about that.
    fn greeting(&self, what: Passed) -> Result<Passed, Fault> {
        let no_hello = || Fault::new("invalid_message", "Expected hello");
        let Passed::Text(text) = what else {
            return Err(no_hello());
        };
        if let Ok(decoded) = decode::<ClientFrame>(&text)
            && let ClientFrame::TunnelHello(_) = decoded.message
        {
            // It shows a ticket of the other daemon, and nothing of this one goes with it.
            self.verified.store(true, Ordering::Release);
            return Ok(Passed::Text(text));
        }
        let mut hello: Map<String, Value> =
            serde_json::from_str(&text).map_err(|_| Fault::broken())?;
        if hello.get("type").is_none_or(|kind| kind != "hello") {
            return Err(no_hello());
        }
        let Caller {
            source,
            session,
            scope,
            permissions,
        } = &self.caller;
        let name = json!([self.own_server, source, session, scope]);
        let client = format!("route-{}", hashed(&name));
        hello.insert("clientId".into(), client.into());
        hello.insert("routed".into(), true.into());
        let producer = json!({ "serverId": self.own_server, "sourceId": source });
        hello.insert("producer".into(), producer);
        hello.insert("sessionPermissions".into(), json!(permissions));
        hello.remove("auth");
        Ok(Passed::Text(Value::Object(hello).to_string()))
    }
}

/// A name of one length that tells nothing about what it stands for.
pub fn hashed(name: &Value) -> String {
    let hash = Sha256::digest(name.to_string());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Listener {
    /// The next message for the caller. The error is why there are no more.
    pub async fn next(&mut self) -> Result<(Passed, Receipt), Fault> {
        loop {
            let is_verified = self.verified.load(Ordering::Acquire);
            let came = match is_verified {
                true => self.coming.recv().await,
                false => match timeout_at(self.until, self.coming.recv()).await {
                    Ok(came) => came,
                    // The caller can have changed that meanwhile.
                    Err(_) if self.verified.load(Ordering::Acquire) => continue,
                    Err(_) => return Err(Fault::new("host_offline", "Host handshake timed out")),
                },
            };
            let passed = match came {
                Some(Came::Passed(passed)) => passed,
                Some(Came::Closed) => return Err(Fault::broken_line()),
                None => return Err(self.link.why().unwrap_or_else(|| gone(&self.server))),
            };
            self.count += 1;
            let receipt = (Arc::clone(&self.link), self.route.clone(), self.count);
            let receipt = Receipt(self.counts.then_some(receipt));
            if self.verified.load(Ordering::Acquire) || self.verify(&passed)? {
                return Ok((passed, receipt));
            }
            receipt.give();
        }
    }

    /// Whether the message says that the right daemon speaks.
    fn verify(&self, passed: &Passed) -> Result<bool, Fault> {
        let info: Option<Value> = match passed {
            Passed::Text(text) => serde_json::from_str(text).ok(),
            Passed::Bytes(_) => None,
        };
        let info = info.ok_or_else(|| gone(&self.server))?;
        if info["type"] == "hello.rejected" {
            let error = "Replace the host credentials";
            return Err(Fault::new("authentication_failed", error));
        }
        let info = &info["message"]["payload"];
        if info["status"] != "server_info" {
            return Ok(false);
        }
        if info["serverId"] != *self.server {
            let error = "Host identity changed; explicit replacement required";
            return Err(Fault::new("server_id_mismatch", error));
        }
        if info["features"]["connectedHosts"] != true {
            let error = "Update the destination daemon";
            return Err(Fault::new("unsupported_capability", error));
        }
        self.verified.store(true, Ordering::Release);
        Ok(true)
    }
}

/// The connection to the host is lost.
pub fn gone(server: &str) -> Fault {
    Fault::new("host_offline", format!("Host {server} disconnected"))
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.link.leave(&self.route);
    }
}
