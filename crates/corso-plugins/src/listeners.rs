//! Who waits for news about something that a plugin has open, such as a tunnel or a subscription.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc;

type All<T> = HashMap<String, mpsc::UnboundedSender<T>>;

/// By the names that the daemon gave them.
#[derive(Debug)]
pub(crate) struct Listeners<T> {
    /// `None` while the plugin is not ready, and once it has ended.
    all: Mutex<Option<All<T>>>,
}

impl<T> Default for Listeners<T> {
    fn default() -> Self {
        Self {
            all: Mutex::default(),
        }
    }
}

impl<T> Listeners<T> {
    fn all(&self) -> MutexGuard<'_, Option<All<T>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin(&self) {
        *self.all() = Some(HashMap::new());
    }

    /// `None` if the plugin has ended.
    pub fn add(self: &Arc<Self>, name: &str) -> Option<Listener<T>> {
        let (hears, heard) = mpsc::unbounded_channel();
        self.all().as_mut()?.insert(name.into(), hears);
        Some(Listener {
            name: name.into(),
            heard,
            of: Arc::clone(self),
        })
    }

    pub fn tell(&self, name: &str, news: T) {
        // Nobody may want to know it any more.
        if let Some(hears) = self.all().as_ref().and_then(|all| all.get(name)) {
            let _ = hears.send(news);
        }
    }

    /// Nobody hears anything any more.
    pub fn close(&self) {
        self.all().take();
    }

    /// Everybody hears this last, and nobody hears anything after it.
    pub fn end(&self, last: impl Fn() -> T) {
        for hears in self.all().take().into_iter().flatten() {
            let _ = hears.1.send(last());
        }
    }
}

/// Hears no more once this is dropped.
#[derive(Debug)]
pub(crate) struct Listener<T> {
    pub name: String,
    heard: mpsc::UnboundedReceiver<T>,
    of: Arc<Listeners<T>>,
}

impl<T> Listener<T> {
    /// `None` after the last one.
    pub async fn next(&mut self) -> Option<T> {
        self.heard.recv().await
    }

    /// Whether the plugin still has it, as far as the daemon knows.
    pub fn is_known(&self) -> bool {
        let all = self.of.all();
        all.as_ref().is_some_and(|all| all.contains_key(&self.name))
    }

    pub fn forget(&self) {
        if let Some(all) = &mut *self.of.all() {
            all.remove(&self.name);
        }
    }
}

impl<T> Drop for Listener<T> {
    fn drop(&mut self) {
        self.forget();
    }
}
