//! The port for whoever opens tunnels: the ones that are built in, and later those of plugins.

use std::fmt;

use corso_protocol::{TunnelProviderAvailability, TunnelStability};
use futures_util::future::BoxFuture;
use tokio::sync::watch;

use crate::target::Target;

/// How a provider is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub id: String,
    /// The plugin that it is from. Those that are built in have the names of Paseo's plugins.
    pub plugin: String,
    pub label: String,
    pub description: Option<String>,
    pub docs: Option<String>,
}

/// Something new about a tunnel that is open or about to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Connecting {
        detail: Option<String>,
    },
    Ready {
        url: String,
        stability: Option<TunnelStability>,
        detail: Option<String>,
    },
    Reconnecting {
        reason: Option<String>,
    },
    Failed {
        message: String,
        /// Whether the tunnel may still come back.
        recoverable: bool,
    },
    Closed {
        reason: Option<String>,
    },
}

/// Takes the news about one tunnel.
pub struct Report(Box<dyn Fn(News) + Send + Sync>);

impl Report {
    pub fn new(take: impl Fn(News) + Send + Sync + 'static) -> Self {
        Self(Box::new(take))
    }

    pub fn tell(&self, news: News) {
        (self.0)(news);
    }
}

/// Asks a tunnel to close, which happens when this is dropped.
#[derive(Debug)]
pub struct Hold {
    _held: watch::Sender<()>,
}

/// Tells a provider when its tunnel has to close.
#[derive(Debug, Clone)]
pub struct Stop(watch::Receiver<()>);

impl Stop {
    pub fn new() -> (Hold, Self) {
        let (held, stop) = watch::channel(());
        (Hold { _held: held }, Self(stop))
    }

    pub fn is_asked(&self) -> bool {
        self.0.has_changed().is_err()
    }

    pub async fn asked(&mut self) {
        while self.0.changed().await.is_ok() {}
    }
}

/// Why a tunnel did not open or ended, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Broken(pub String);

impl Broken {
    pub fn new(why: impl fmt::Display) -> Self {
        Self(why.to_string())
    }
}

pub trait TunnelProvider: Send + Sync {
    fn about(&self) -> &About;

    /// Whether it can open tunnels now.
    fn status(&self) -> BoxFuture<'_, Result<TunnelProviderAvailability, Broken>>;

    /// Opens a tunnel. This returns when the tunnel is gone, and that is soon after `stop` asks for it.
    fn open<'a>(
        &'a self,
        target: &'a Target,
        report: &'a Report,
        stop: Stop,
    ) -> BoxFuture<'a, Result<(), Broken>>;
}
