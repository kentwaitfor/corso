//! The tunnels that plugins open, as an adapter for the daemon's tunnels.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use corso_protocol::TunnelProviderAvailability;
use corso_tunnels::{About, Broken, Report, Stop, Target, TunnelProvider};
use futures_util::future::BoxFuture;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::messages::{Content, OfTunnel, ToPlugin, TunnelOffer};
use crate::process::Process;
use crate::running::{Calls, NoAnswer};
use crate::sessions::PluginId;

/// How long a plugin has to close a tunnel. After that it counts as closed.
const GRACE: Duration = Duration::from_secs(5);

/// The tunnels that a plugin has open, by name.
#[derive(Debug, Default)]
pub(crate) struct OpenTunnels {
    /// `None` once the plugin has ended.
    all: Mutex<Option<HashMap<String, mpsc::UnboundedSender<OfTunnel>>>>,
}

impl OpenTunnels {
    fn all(&self) -> MutexGuard<'_, Option<HashMap<String, mpsc::UnboundedSender<OfTunnel>>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin(&self) {
        *self.all() = Some(HashMap::new());
    }

    /// Whoever has a tunnel open learns that the plugin has ended.
    pub fn end(&self) {
        *self.all() = None;
    }

    pub fn hear(&self, id: &str, what: OfTunnel) {
        // Nobody may know the tunnel any more.
        if let Some(hears) = self.all().as_ref().and_then(|all| all.get(id)) {
            let _ = hears.send(what);
        }
    }
}

/// What it takes to open tunnels with a plugin that runs.
#[derive(Debug, Clone)]
pub(crate) struct Door {
    pub plugin: PluginId,
    pub process: Weak<Process>,
    pub calls: Arc<Calls>,
    pub open: Arc<OpenTunnels>,
}

impl Door {
    pub fn provider(&self, offer: TunnelOffer) -> Arc<dyn TunnelProvider> {
        Arc::new(OfPlugin {
            about: About {
                id: offer.id,
                plugin: self.plugin.to_string(),
                label: offer.label,
                description: offer.description,
                docs: offer.docs,
            },
            door: self.clone(),
        })
    }

    fn is_gone(&self) -> Broken {
        Broken::new(NoAnswer::Ended(self.plugin.clone()))
    }

    fn tell(&self, message: ToPlugin) -> Result<(), Broken> {
        let process = self.process.upgrade().ok_or_else(|| self.is_gone())?;
        process.tell(message).map_err(Broken::new)?;
        Ok(())
    }
}

struct OfPlugin {
    about: About,
    door: Door,
}

/// Forgets the tunnel when it is gone, or when nobody wants it any more.
struct Held<'a> {
    id: &'a str,
    open: &'a OpenTunnels,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if let Some(all) = &mut *self.open.all() {
            all.remove(self.id);
        }
    }
}

impl TunnelProvider for OfPlugin {
    fn about(&self) -> &About {
        &self.about
    }

    fn status(&self) -> BoxFuture<'_, Result<TunnelProviderAvailability, Broken>> {
        Box::pin(async {
            let door = &self.door;
            let process = door.process.upgrade().ok_or_else(|| door.is_gone())?;
            let ask = |request| ToPlugin::TunnelStatus {
                request,
                provider: self.about.id.clone(),
            };
            let forget = |request| Some(ToPlugin::ForgetTunnelStatus { request });
            let calls = &door.calls;
            let answer = calls.ask(&door.plugin, &process, "tunnel.status", ask, forget);
            match answer.await.map_err(Broken::new)? {
                Content::Json(Some(answer)) => serde_json::from_value(answer).map_err(Broken::new),
                _ => Err(Broken::new(
                    "The plugin did not say whether it is available",
                )),
            }
        })
    }

    fn open<'a>(
        &'a self,
        target: &'a Target,
        report: &'a Report,
        mut stop: Stop,
    ) -> BoxFuture<'a, Result<(), Broken>> {
        Box::pin(async move {
            let (door, id) = (&self.door, &target.id);
            let (hears, mut heard) = mpsc::unbounded_channel();
            let all = &door.open;
            let known = all.all().as_mut().map(|all| all.insert(id.clone(), hears));
            known.ok_or_else(|| door.is_gone())?;
            let _held = Held { id, open: all };
            door.tell(ToPlugin::OpenTunnel {
                provider: self.about.id.clone(),
                target: target.clone(),
            })?;
            let end = async {
                loop {
                    match heard.recv().await {
                        Some(OfTunnel::News(news)) => report.tell(news),
                        Some(OfTunnel::Gone(None)) => return Ok(()),
                        Some(OfTunnel::Gone(Some(error))) => return Err(Broken(error)),
                        None => return Err(door.is_gone()),
                    }
                }
            };
            tokio::pin!(end);
            tokio::select! {
                biased;
                ended = &mut end => return ended,
                () = stop.asked() => {}
            }
            door.tell(ToPlugin::CloseTunnel(id.clone()))?;
            timeout(GRACE, end).await.unwrap_or(Ok(()))
        })
    }
}
