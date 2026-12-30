//! What plugins send to the clients that asked them for it.

use corso_plugins::messages::Content;
use corso_protocol::{
    DaemonFrame, DaemonPermission as Permission, PluginRpcClosed, PluginRpcClosedPayload,
    PluginRpcEvent, PluginRpcEventPayload, SessionEventSubscription as Event,
    SessionOutboundMessage,
};
use tokio::sync::oneshot;

use super::{Outbox, Outgoing, Waiting};
use crate::plugin_frames;
use crate::server_info::{self, session};
use crate::wire;

impl Outbox {
    /// What it returns ends when the client wants no more news under this name.
    pub fn follow_plugin(&self, subscription: String) -> oneshot::Receiver<()> {
        let (wanted, ended) = oneshot::channel();
        let mut all = self.wanted();
        self.make_room(&mut all.plugins);
        all.plugins.push((subscription, wanted));
        ended
    }

    /// Ends all news from plugins if the client has no right to them any more. Bytes are not looked at one by one.
    pub fn revoke_plugins(&self) {
        if !self.session.rights().has(Permission::DaemonManage) {
            self.wanted().plugins.clear();
        }
    }

    /// The value of an event. Nothing goes out when the client has left.
    pub fn plugin_event(&self, subscription: &str, event: Content) {
        // Nobody can leave while this is held, so nothing comes after a client's goodbye.
        let wanted = self.wanted();
        if wanted.plugins.iter().all(|(id, _)| id != subscription) {
            return;
        }
        match event {
            Content::Json(event) => {
                let payload = PluginRpcEventPayload {
                    subscription_id: subscription.into(),
                    event: event.unwrap_or_default(),
                };
                let event = PluginRpcEvent {
                    r#type: Default::default(),
                    payload,
                };
                self.put_message(SessionOutboundMessage::PluginRpcEvent(Box::new(event)));
            }
            Content::Bytes(bytes) if self.session.rights().has(Permission::DaemonManage) => {
                match plugin_frames::event(subscription, &bytes) {
                    Ok(frame) => self.put_frame(frame),
                    Err(error) => tracing::error!(%error, "an event of a plugin is lost"),
                }
            }
            Content::Bytes(_) => {}
        }
    }

    /// Tells the client that the plugin ended the subscription.
    pub fn plugin_is_over(&self, subscription: &str, error: Option<String>) {
        let mut wanted = self.wanted();
        let before = wanted.plugins.len();
        wanted.plugins.retain(|(id, _)| id != subscription);
        if wanted.plugins.len() == before {
            return;
        }
        let closed = PluginRpcClosed {
            r#type: Default::default(),
            payload: PluginRpcClosedPayload {
                subscription_id: subscription.into(),
                error,
            },
        };
        self.put_message(SessionOutboundMessage::PluginRpcClosed(Box::new(closed)));
    }

    fn put_message(&self, message: SessionOutboundMessage) {
        let Some(text) = self.write(session(message)) else {
            return;
        };
        if text.len() > wire::LARGEST {
            tracing::error!(bytes = text.len(), "a message of a plugin is too large");
            return;
        }
        let size = text.len();
        self.put(Waiting::new(text, size, &self.waiting).map(Outgoing::Text));
    }

    /// Bytes that wait their turn like messages.
    pub fn put_frame(&self, frame: Vec<u8>) {
        let size = frame.len();
        self.put(Waiting::new(frame, size, &self.waiting).map(Outgoing::Frame));
    }

    pub(super) fn plugin(&self, plugin: &str) -> Vec<DaemonFrame> {
        self.of_plugins(
            Event::StatusPluginCatalogChanged,
            "plugin_catalog_changed",
            &[("pluginId", plugin)],
        )
    }

    pub(super) fn plugin_settings(&self, plugin: &str, settings: &str) -> Vec<DaemonFrame> {
        self.of_plugins(
            Event::StatusPluginSettingsChanged,
            "plugin_settings_changed",
            &[("pluginId", plugin), ("settingsId", settings)],
        )
    }

    fn of_plugins(&self, event: Event, name: &str, fields: &[(&str, &str)]) -> Vec<DaemonFrame> {
        let told = self.followers(event).into_iter().map(|subscription| {
            let id = subscription.map(|id| ("subscriptionId".to_owned(), id.into()));
            let fields = fields.iter();
            let fields = fields.map(|(name, value)| ((*name).to_owned(), (*value).into()));
            server_info::status(name, fields.chain(id).collect())
        });
        told.collect()
    }
}
