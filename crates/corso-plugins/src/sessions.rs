//! A plugin is also a client of the daemon, as if it had connected to it. This is the way there.

use std::fmt;

use corso_events::PluginNotice;
use futures_util::future::BoxFuture;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::messages::Frame;

/// The name of a plugin, which it has in all of its versions.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginId(String);

/// How the name of each client that is a plugin begins. No other client may have such a name.
const CLIENT: &str = "plugin:";

impl PluginId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether a plugin of the user can have this name.
    pub fn is_valid(&self) -> bool {
        let is_small = |byte: u8| byte.is_ascii_lowercase();
        let is_fine = |byte: u8| is_small(byte) || byte.is_ascii_digit() || byte == b'-';
        self.0.bytes().next().is_some_and(is_small) && self.0.bytes().all(is_fine)
    }

    /// The plugin that has this name as a client.
    pub fn of_client(client: &str) -> Option<Self> {
        client.strip_prefix(CLIENT).map(Self::new)
    }

    /// The name that the plugin has as a client.
    pub fn client(&self) -> String {
        format!("{CLIENT}{self}")
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        to.write_str(&self.0)
    }
}

/// Whether only a plugin may have this name as a client.
pub fn is_plugins(client: &str) -> bool {
    client.starts_with(CLIENT)
}

/// The part of the daemon that serves clients.
pub trait Server: Send + Sync + 'static {
    /// Takes a plugin as a client, which has yet to say hello.
    fn attach(&self, plugin: &PluginId) -> Result<Connection, NotAttached>;

    /// Tells the user what a plugin says, at once. Returns `false` if they look at what it is about already.
    fn notify(&self, notice: PluginNotice) -> bool;

    /// Plugins brought other AI providers than before, or took some away.
    fn providers_changed(&self) -> BoxFuture<'_, ()>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Cannot attach plugin session while shutting down: {0}")]
pub struct NotAttached(pub PluginId);

/// A connection of a plugin, from its side. It ends when `to_daemon` is dropped, or when the daemon ends it.
#[derive(Debug)]
pub struct Connection {
    pub to_daemon: mpsc::UnboundedSender<Frame>,
    /// The daemon waits while there is something in it, so that it notices a plugin that takes nothing.
    pub from_daemon: mpsc::Receiver<Frame>,
    /// Done once the daemon has nothing left of the connection.
    pub closed: JoinHandle<()>,
}
