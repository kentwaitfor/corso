//! News that a plugin sends to a client that asked for them.

use std::sync::Weak;

use crate::listeners::Listener;
use crate::messages::{OfSubscription, ToPlugin};
use crate::process::Process;

/// The plugin stops with it when this is dropped.
#[derive(Debug)]
pub struct Subscription {
    news: Listener<OfSubscription>,
    process: Weak<Process>,
}

impl Subscription {
    pub(crate) fn new(news: Listener<OfSubscription>, process: Weak<Process>) -> Self {
        Self { news, process }
    }

    /// Nothing comes after [`OfSubscription::Over`].
    pub async fn next(&mut self) -> OfSubscription {
        let next = self.news.next().await;
        let next = next.unwrap_or(OfSubscription::Over(None));
        if matches!(next, OfSubscription::Over(_)) {
            self.forget();
        }
        next
    }

    /// The plugin does not have it any more, so it need not be told.
    pub(crate) fn forget(&self) {
        self.news.forget();
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if self.news.is_known()
            && let Some(process) = self.process.upgrade()
        {
            let _ = process.tell(ToPlugin::Unsubscribe(self.news.name.clone()));
        }
    }
}
