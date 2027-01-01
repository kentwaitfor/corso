//! What is known of the daemon. The page and its sheets look at the same.

use std::rc::Rc;
use std::time::Duration;

use corso_devices::Access;
use gpui::{Context, Task};

use crate::store::{DeviceStore, Offer};

/// As long as an offer is not asked for again.
const FRESH: Duration = Duration::from_mins(5);
/// Before the one other try.
const PAUSE: Duration = Duration::from_secs(1);

/// Whether the app is connected to the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Online,
    Connecting,
    Offline,
}

/// Somebody who shows the offer. It is asked for only while there is one.
pub(crate) struct Viewer(#[expect(dead_code, reason = "it counts by being there")] Rc<()>);

pub(crate) struct Daemon {
    pub(crate) store: Option<Rc<dyn DeviceStore>>,
    pub(crate) access: Access,
    pub(crate) reach: Reach,
    pub(crate) offer: Option<Offer>,
    /// Why the last question for one failed.
    pub(crate) problem: Option<String>,
    /// While the offer need not be asked for again.
    fresh: Option<Task<()>>,
    asking: Option<Task<()>>,
    viewers: Rc<()>,
    /// Counts the stores, so that nothing comes from an earlier one.
    pub(crate) era: u32,
}

impl Daemon {
    pub(crate) fn new() -> Self {
        Self {
            store: None,
            access: Access::default(),
            reach: Reach::Offline,
            offer: None,
            problem: None,
            fresh: None,
            asking: None,
            viewers: Rc::new(()),
            era: 0,
        }
    }

    pub(crate) fn set_store(&mut self, store: Option<Rc<dyn DeviceStore>>, cx: &mut Context<Self>) {
        self.store = store;
        self.era += 1;
        (self.offer, self.problem, self.fresh, self.asking) = (None, None, None, None);
        self.look(cx);
        cx.notify();
    }

    /// True if something is different.
    pub(crate) fn set_access(
        &mut self,
        access: Access,
        reach: Reach,
        cx: &mut Context<Self>,
    ) -> bool {
        if (self.access, self.reach) == (access, reach) {
            return false;
        }
        (self.access, self.reach) = (access, reach);
        self.look(cx);
        cx.notify();
        true
    }

    /// The settings of the daemon changed, and the offer with them.
    pub(crate) fn expect_other(&mut self, cx: &mut Context<Self>) {
        if self.offer.is_some() {
            self.ask(cx);
        }
    }

    pub(crate) fn watch(&mut self, cx: &mut Context<Self>) -> Viewer {
        let viewer = Viewer(self.viewers.clone());
        self.look(cx);
        viewer
    }

    pub(crate) const fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        if self.fresh.is_none() && self.asking.is_none() {
            self.ask(cx);
        }
    }

    /// Asks for the offer. Until the answer is there, what was known before stays.
    pub(crate) fn ask(&mut self, cx: &mut Context<Self>) {
        self.fresh = None;
        let has_viewer = Rc::strong_count(&self.viewers) > 1;
        let may_ask = has_viewer && self.reach == Reach::Online && self.access.offers_pairing;
        let Some(store) = self.store.clone().filter(|_| may_ask) else {
            self.asking = None;
            return;
        };
        self.asking = Some(cx.spawn(async move |daemon, cx| {
            let mut told = cx.update(|cx| store.offer(cx)).await;
            if told.is_err() {
                cx.background_executor().timer(PAUSE).await;
                told = cx.update(|cx| store.offer(cx)).await;
            }
            let _ = daemon.update(cx, |daemon, cx| daemon.hear(told, cx));
        }));
        cx.notify();
    }

    fn hear(&mut self, told: Result<Offer, String>, cx: &mut Context<Self>) {
        self.asking = None;
        match told {
            Ok(offer) => {
                (self.offer, self.problem) = (Some(offer), None);
                self.fresh = Some(cx.spawn(async move |daemon, cx| {
                    cx.background_executor().timer(FRESH).await;
                    let _ = daemon.update(cx, |daemon, _| daemon.fresh = None);
                }));
            }
            Err(why) => self.problem = Some(why),
        }
        cx.notify();
    }
}
