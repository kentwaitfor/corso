//! AI providers that plugins bring. Each is an adapter for the daemon's port, and speaks with the plugin in Paseo's
//! messages.

mod adapter;
mod connection;
mod icon;
mod launch;
mod registry;
mod settings;
mod talk;
pub(crate) mod wire;

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use corso_core::program_updates::Piece;
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};

pub(crate) use self::connection::Connections;
pub use self::registry::{Chosen, Made, PluginProviders};

use self::connection::Connection;
use self::launch::Start;
use self::wire::{Asking, Availability, ProviderOffer, ToProvider};
use crate::listeners::Listeners;
use crate::messages::{Content, ToPlugin};
use crate::process::Process;
use crate::running::{Calls, NoAnswer};
use crate::sessions::PluginId;

/// What it takes to reach the providers of a plugin that runs.
#[derive(Debug, Clone)]
pub(crate) struct Way {
    pub plugin: PluginId,
    /// The daemon's version.
    pub version: String,
    pub process: Weak<Process>,
    pub calls: Arc<Calls>,
    pub connections: Arc<Connections>,
    /// What the updaters of programs print.
    pub updates: Arc<Listeners<Piece>>,
}

impl Way {
    /// Asks something outside of a connection. `what` names the question.
    pub async fn ask(
        &self,
        what: &str,
        ask: impl FnOnce(String) -> ToProvider,
    ) -> Result<serde_json::Value, String> {
        let gone = || NoAnswer::Ended(self.plugin.clone()).to_string();
        let process = self.process.upgrade().ok_or_else(gone)?;
        let ask = |request| ToPlugin::ToProvider(Box::new(ask(request)));
        let is_about_program = what.starts_with("provider.installation.");
        let forget = |request_id| {
            let cancel = ToProvider::CancelInstallation { request_id };
            is_about_program.then(|| ToPlugin::ToProvider(Box::new(cancel)))
        };
        let answer = self.calls.ask(&self.plugin, &process, what, ask, forget);
        match answer.await.map_err(|error| error.to_string())? {
            Content::Json(answer) => Ok(answer.unwrap_or_default()),
            Content::Bytes(_) => Err(format!("The plugin answered {what} with bytes")),
        }
    }
}

/// Why a provider cannot be used now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotAvailable {
    /// This is what is not there.
    Missing(String),
    /// What the provider says itself.
    Says(String),
    /// Finding out did not work.
    Broken(String),
}

impl NotAvailable {
    fn text(self) -> String {
        match self {
            Self::Missing(what) => what,
            Self::Says(why) | Self::Broken(why) => why,
        }
    }
}

type Connecting = Shared<BoxFuture<'static, Result<Arc<Connection>, String>>>;

/// A provider of a plugin with one set of the user's settings. All its conversations share a connection.
pub(crate) struct Runtime {
    pub id: String,
    pub offer: ProviderOffer,
    pub way: Way,
    pub start: Option<Start>,
    connecting: Mutex<Option<Connecting>>,
    /// Stays, also after it failed. Then only starting the plugin again helps.
    connection: OnceLock<Arc<Connection>>,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.get() {
            connection.leave();
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Runtime {
    fn new(offer: ProviderOffer, way: Way, start: Option<Start>) -> Self {
        Self {
            id: offer.id.clone(),
            offer,
            way,
            start,
            connecting: Mutex::default(),
            connection: OnceLock::new(),
        }
    }

    /// The connection, if there is one already.
    fn connected(&self) -> Option<&Arc<Connection>> {
        self.connection.get()
    }

    /// Connects if there is no connection yet. Everybody who comes meanwhile waits for the same attempt.
    async fn connection(self: &Arc<Self>) -> Result<Arc<Connection>, String> {
        if let Some(connection) = self.connected() {
            return Ok(Arc::clone(connection));
        }
        let attempt = {
            let mut connecting = lock(&self.connecting);
            let attempt = connecting.get_or_insert_with(|| {
                let own = Arc::clone(self);
                let work = tokio::spawn(async move { own.connect().await });
                let done = async { work.await.unwrap_or_else(|error| Err(error.to_string())) };
                done.boxed().shared()
            });
            attempt.clone()
        };
        attempt.await
    }

    async fn connect(&self) -> Result<Arc<Connection>, String> {
        let connected = async {
            let launch = self.find().await.map_err(NotAvailable::text)?;
            let launch = launch.map(|found| found.program);
            Connection::open(&self.way, &self.id, launch).await
        };
        let connected = connected.await;
        if let Ok(connection) = &connected {
            let _ = self.connection.set(Arc::clone(connection));
        }
        // The next one tries again if it failed.
        *lock(&self.connecting) = None;
        connected
    }

    /// The provider's program. `None` if it has none.
    async fn find(&self) -> Result<Option<wire::MaybeProgram>, NotAvailable> {
        let Some(start) = &self.start else {
            return Ok(None);
        };
        let found = start.program();
        // The provider itself says more about whether it works.
        if !found.resolved || !self.offer.has_status && !start.runs().await {
            let program = start.name();
            return Err(NotAvailable::Missing(format!(
                "{program} not found on PATH"
            )));
        }
        Ok(Some(found))
    }

    /// Whether it can be used now, and what it says about that.
    async fn status(self: &Arc<Self>) -> Result<Option<String>, NotAvailable> {
        let launch = self.find().await?.map(|found| found.program);
        if !self.offer.has_status {
            if self.start.is_none() {
                self.connection().await.map_err(NotAvailable::Missing)?;
            }
            return Ok(None);
        }
        let ask = |request_id| ToProvider::Status {
            request_id,
            provider_id: self.id.clone(),
            request: Asking { launch },
        };
        let answer = self.way.ask("provider.status", ask).await;
        let answer = answer.map_err(NotAvailable::Broken)?;
        let status = serde_json::from_value::<Availability>(answer);
        let status = status.map_err(|error| NotAvailable::Broken(error.to_string()))?;
        match status.available {
            true => Ok(status.diagnostic),
            false => Err(NotAvailable::Says(status.diagnostic.unwrap_or_default())),
        }
    }
}
