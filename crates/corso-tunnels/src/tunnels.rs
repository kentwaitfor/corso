//! The tunnels that are open, and what becomes of them.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use corso_events::{Event, EventBus};
use corso_protocol::{
    TunnelExposure, TunnelExposureState as State, TunnelExposureTarget, TunnelProviderInfo,
};
use corso_system::clock::now;
use futures_util::future::join_all;
use tokio::sync::{oneshot, watch};
use url::Url;
use uuid::Uuid;

use crate::port::{Broken, Hold, News, Report, Stop, TunnelProvider};
use crate::programs;
use crate::target::{Host, Target};

/// How long a new tunnel may take to be ready.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long one may take to close. After that it counts as closed.
const GRACE: Duration = Duration::from_secs(5);

/// Why there is no tunnel. The texts and codes are Paseo's, because clients show them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TunnelError {
    #[error("Unknown tunnel provider: {0}")]
    NoProvider(String),
    #[error("Tunnel provider ID is required")]
    NoProviderName,
    #[error("Tunnel provider \"{0}\" is already registered")]
    Taken(String),
    #[error("Tunnel exposure \"{0}\" is already active")]
    Duplicate(String),
    #[error("Tunnel target host must be a valid hostname or IP address (got \"{0}\")")]
    Host(String),
    #[error("Tunnel target port must be an integer between 1 and 65535 (got {0})")]
    Port(i64),
    #[error("Tunnel exposure ID must not be empty")]
    NoName,
    #[error("{0}")]
    Failed(String),
    #[error("Timed out waiting for tunnel provider \"{0}\" to become ready")]
    TooSlow(String),
    #[error("Tunnel exposure request was aborted")]
    Aborted,
}

impl TunnelError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoProvider(_) => "provider_not_found",
            Self::Taken(_) => "provider_duplicate",
            Self::Duplicate(_) => "exposure_duplicate",
            Self::Host(_) | Self::Port(_) | Self::NoName | Self::NoProviderName => "invalid_target",
            Self::Failed(_) => "open_failed",
            Self::TooSlow(_) => "open_timeout",
            Self::Aborted => "aborted",
        }
    }
}

/// The tunnel that somebody wants, as they said it.
#[derive(Debug, Clone, Default)]
pub struct Wish {
    /// One is made up if there is none.
    pub id: Option<String>,
    pub provider: String,
    pub host: String,
    pub port: i64,
    pub label: Option<String>,
    pub slug: Option<String>,
}

type Ready = oneshot::Sender<Result<TunnelExposure, TunnelError>>;

/// A tunnel that is not gone yet.
struct Open {
    /// Another tunnel can have the same id later.
    key: Uuid,
    shown: TunnelExposure,
    /// Empty once we asked it to close.
    hold: Option<Hold>,
    /// Whoever waits for the end hears of it when this is dropped.
    gone: watch::Sender<()>,
    /// Empty once it was ready or failed.
    ready: Option<Ready>,
}

/// Which tunnel some news is about.
#[derive(Debug, Clone)]
struct Which {
    id: String,
    key: Uuid,
}

/// By their names.
type Providers = BTreeMap<String, Arc<dyn TunnelProvider>>;

pub struct Tunnels {
    providers: Mutex<Providers>,
    open: Mutex<HashMap<String, Open>>,
    updates: Arc<EventBus>,
}

impl Tunnels {
    pub fn new(providers: Vec<Arc<dyn TunnelProvider>>, updates: Arc<EventBus>) -> Self {
        let named = providers.into_iter();
        Self {
            providers: Mutex::new(named.map(|it| (it.about().id.clone(), it)).collect()),
            open: Mutex::default(),
            updates,
        }
    }

    fn known(&self) -> MutexGuard<'_, Providers> {
        self.providers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in the providers of a plugin that starts: all of them, or none.
    pub fn register(&self, new: Vec<Arc<dyn TunnelProvider>>) -> Result<(), TunnelError> {
        let mut known = self.known();
        let mut all = known.clone();
        for provider in new {
            let id = provider.about().id.trim().to_owned();
            if id.is_empty() {
                return Err(TunnelError::NoProviderName);
            }
            if all.contains_key(&id) {
                return Err(TunnelError::Taken(id));
            }
            all.insert(id, provider);
        }
        *known = all;
        Ok(())
    }

    /// The plugin has these providers from now on. The result closes the tunnels of those that it had before.
    pub fn replace_of(
        self: &Arc<Self>,
        plugin: &str,
        new: Vec<Arc<dyn TunnelProvider>>,
    ) -> impl Future<Output = ()> + Send + use<> {
        let mut known = self.known();
        let mut gone = take_of(plugin, &mut known);
        for provider in new {
            let id = provider.about().id.clone();
            gone.retain(|old| *old != id);
            if let Some(other) = known.get(&id) {
                let owner = &other.about().plugin;
                tracing::warn!(
                    pluginId = plugin,
                    providerId = id,
                    ownerPluginId = owner,
                    "Ignoring duplicate tunnel provider ID from another plugin"
                );
                continue;
            }
            known.insert(id, provider);
        }
        drop(known);
        let open = self.lock();
        let of_gone = open
            .values()
            .filter(|open| gone.contains(&open.shown.provider_id));
        let ids: Vec<_> = of_gone.map(|open| open.shown.id.clone()).collect();
        drop(open);
        let own = Arc::clone(self);
        async move {
            join_all(ids.iter().map(|id| own.close(id))).await;
        }
    }

    /// For a plugin whose process is gone: its tunnels end by themselves, and say why.
    pub fn forget_of(&self, plugin: &str) {
        take_of(plugin, &mut self.known());
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Open>> {
        // Every change leaves the tunnels whole.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn providers(&self) -> Vec<TunnelProviderInfo> {
        let known: Vec<_> = self.known().values().cloned().collect();
        let looks = known.iter().map(async |provider| {
            let status = provider.status().await;
            let about = provider.about().clone();
            TunnelProviderInfo {
                id: about.id,
                plugin_id: about.plugin,
                label: about.label,
                description: about.description,
                docs_url: about.docs,
                availability: status
                    .unwrap_or_else(|Broken(reason)| programs::unavailable(reason, None, None)),
            }
        });
        join_all(looks).await
    }

    /// The open tunnels, oldest first.
    pub fn list(&self) -> Vec<TunnelExposure> {
        let open = self.lock();
        let mut all: Vec<_> = open.values().map(|open| open.shown.clone()).collect();
        all.sort_by(|one, other| (&one.created_at, &one.id).cmp(&(&other.created_at, &other.id)));
        all
    }

    pub fn get(&self, id: &str) -> Option<TunnelExposure> {
        self.lock().get(id).map(|open| open.shown.clone())
    }

    /// Opens a tunnel and waits until it is ready. It closes again if `leaves` comes first, which is when whoever
    /// wanted it is gone.
    pub async fn open(
        self: &Arc<Self>,
        wish: Wish,
        leaves: impl Future<Output = ()>,
    ) -> Result<TunnelExposure, TunnelError> {
        let name = wish.provider.trim();
        let provider = self.known().get(name).cloned();
        let provider = provider.ok_or_else(|| TunnelError::NoProvider(name.into()))?;
        let host = Host::read(wish.host.trim()).ok_or(TunnelError::Host(wish.host))?;
        let port = u16::try_from(wish.port).ok().and_then(NonZeroU16::new);
        let port = port.ok_or(TunnelError::Port(wish.port))?;
        let id = match &wish.id {
            Some(id) => id.trim().to_owned(),
            None => format!("tun_{}", Uuid::new_v4()),
        };
        if id.is_empty() {
            return Err(TunnelError::NoName);
        }
        let (label, slug) = (wish.label.clone(), wish.slug.clone());
        let now = now();
        let shown = TunnelExposure {
            id: id.clone(),
            provider_id: name.into(),
            target: TunnelExposureTarget {
                host: host.to_string(),
                port: wish.port,
                label: wish.label,
                slug: wish.slug,
            },
            state: State::Connecting,
            url: None,
            stability: None,
            detail: None,
            error: None,
            created_at: now.clone(),
            updated_at: now,
        };
        let key = Uuid::new_v4();
        let which = Which { id, key };
        let (hold, stop) = Stop::new();
        let (ready, is_ready) = oneshot::channel();
        {
            let mut open = self.lock();
            if open.contains_key(&which.id) {
                return Err(TunnelError::Duplicate(which.id));
            }
            self.updates.publish(Event::Tunnel(Box::new(shown.clone())));
            let new = Open {
                key,
                shown,
                hold: Some(hold),
                gone: watch::Sender::new(()),
                ready: Some(ready),
            };
            open.insert(which.id.clone(), new);
        }
        let target = Target {
            id: which.id.clone(),
            host,
            port,
            label,
            slug,
        };
        let running = Arc::clone(self).run(which.clone(), provider, target, stop);
        tokio::spawn(running);
        let why = tokio::select! {
            biased;
            // A tunnel always says how it began before it is forgotten.
            ready = is_ready => return ready.unwrap_or(Err(TunnelError::Aborted)),
            () = tokio::time::sleep(PATIENCE) => TunnelError::TooSlow(name.into()),
            () = leaves => TunnelError::Aborted,
        };
        let tunnels = Arc::clone(self);
        tokio::spawn(async move { tunnels.close(&which.id).await });
        Err(why)
    }

    async fn run(
        self: Arc<Self>,
        which: Which,
        provider: Arc<dyn TunnelProvider>,
        target: Target,
        stop: Stop,
    ) {
        let report = {
            let (tunnels, which) = (Arc::clone(&self), which.clone());
            Report::new(move |news| tunnels.hear(&which, news))
        };
        let ended = provider.open(&target, &report, stop.clone()).await;
        // How a tunnel ends that we closed does not matter.
        let error = ended.err().filter(|_| !stop.is_asked());
        self.end(&which, None, error.map(|Broken(why)| why));
    }

    /// Takes news about a tunnel, unless it is gone already.
    fn hear(&self, which: &Which, news: News) {
        let mut all = self.lock();
        let Some(open) = all.get_mut(&which.id).filter(|open| open.key == which.key) else {
            return;
        };
        let shown = &mut open.shown;
        // What whoever waits for the tunnel learns from it.
        let mut settled = None;
        match news {
            News::Connecting { detail } => {
                if shown.state == State::Connecting && shown.detail == detail {
                    return;
                }
                shown.state = State::Connecting;
                shown.detail = detail;
            }
            News::Ready {
                url,
                stability,
                detail,
            } => {
                if !is_web(&url) {
                    let provider = &shown.provider_id;
                    let why = format!("Tunnel provider \"{provider}\" reported invalid URL: {url}");
                    drop(all);
                    // It is asked to close when it is forgotten.
                    return self.end(which, None, Some(why));
                }
                shown.state = State::Ready;
                shown.url = Some(url);
                shown.stability = stability;
                shown.detail = detail;
                shown.error = None;
                settled = Some(Ok(()));
            }
            News::Reconnecting { reason } => {
                shown.state = State::Reconnecting;
                shown.detail = reason;
            }
            News::Failed {
                message,
                recoverable,
            } => {
                shown.state = State::Error;
                shown.error = Some(message.clone());
                settled = (!recoverable).then_some(Err(TunnelError::Failed(message)));
            }
            News::Closed { reason } => {
                drop(all);
                return self.end(which, reason, None);
            }
        }
        shown.updated_at = now();
        let shown = shown.clone();
        self.updates.publish(Event::Tunnel(Box::new(shown.clone())));
        if let Some(result) = settled
            && let Some(ready) = open.ready.take()
        {
            // Whoever wanted it may be gone.
            let _ = ready.send(result.map(|()| shown));
        }
    }

    /// Forgets a tunnel. Only an end that we asked for is a good one: otherwise the tunnel is gone that somebody
    /// wanted.
    fn end(&self, which: &Which, reason: Option<String>, error: Option<String>) {
        const UNASKED: &str = "The tunnel provider closed the tunnel";
        let mut all = self.lock();
        if all.get(&which.id).is_none_or(|open| open.key != which.key) {
            return;
        }
        let Some(open) = all.remove(&which.id) else {
            return;
        };
        let has_failed = open.hold.is_some();
        let mut shown = open.shown;
        let error = error.or(shown.error);
        let error = error.or_else(|| has_failed.then(|| UNASKED.into()));
        if has_failed {
            tracing::warn!(
                module = "tunnels",
                exposureId = shown.id,
                providerId = shown.provider_id,
                error,
                "Tunnel failed"
            );
        }
        shown.state = match has_failed {
            true => State::Error,
            false => State::Closed,
        };
        shown.detail = reason.or(shown.detail);
        shown.error = error.clone();
        shown.updated_at = now();
        self.updates.publish(Event::Tunnel(Box::new(shown)));
        if let Some(ready) = open.ready {
            let why = error.unwrap_or_else(|| "Tunnel closed before becoming ready".into());
            let _ = ready.send(Err(TunnelError::Failed(why)));
        }
    }

    /// Closes a tunnel and returns when it is gone. `false` if there is none with this id.
    pub async fn close(&self, id: &str) -> bool {
        let (which, mut gone) = {
            let mut all = self.lock();
            let Some(open) = all.get_mut(id) else {
                return false;
            };
            open.hold = None;
            let id = id.to_owned();
            (Which { id, key: open.key }, open.gone.subscribe())
        };
        // Nothing is ever sent, so this returns when the tunnel is forgotten.
        if tokio::time::timeout(GRACE, gone.changed()).await.is_err() {
            self.end(&which, None, None);
        }
        true
    }

    pub async fn close_all(&self) {
        let all: Vec<_> = self.lock().keys().cloned().collect();
        join_all(all.iter().map(|id| self.close(id))).await;
    }
}

/// Takes the providers of a plugin away, and gives their names.
fn take_of(plugin: &str, known: &mut Providers) -> Vec<String> {
    let (gone, stay): (Providers, Providers) = std::mem::take(known)
        .into_iter()
        .partition(|(_, it)| it.about().plugin == plugin);
    *known = stay;
    gone.into_keys().collect()
}

fn is_web(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| ["http", "https"].contains(&url.scheme()))
}

#[cfg(test)]
mod tests {
    use corso_protocol::{TunnelProviderAvailability, TunnelStability};
    use futures_util::future::BoxFuture;
    use tokio::sync::mpsc;

    use super::*;
    use crate::port::About;
    use crate::programs::{available, unavailable};

    /// What a stand-in does with a tunnel.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Way {
        /// Is ready, and closes when it has to.
        Usual,
        /// Does not close.
        Stubborn,
        /// Never gets ready.
        Slow,
        Fails,
        /// Tells an address that is none.
        Wrong,
        /// Ends soon after it was ready.
        Leaves,
        /// Loses the connection for a while.
        Flaky,
    }

    struct StandIn {
        about: About,
        way: Way,
    }

    fn stand_in(id: &str, way: Way) -> Arc<dyn TunnelProvider> {
        of_plugin(&format!("plugin-{id}"), id, way)
    }

    fn of_plugin(plugin: &str, id: &str, way: Way) -> Arc<dyn TunnelProvider> {
        let about = About {
            id: id.into(),
            plugin: plugin.into(),
            label: id.to_uppercase(),
            description: None,
            docs: None,
        };
        Arc::new(StandIn { about, way })
    }

    impl TunnelProvider for StandIn {
        fn about(&self) -> &About {
            &self.about
        }

        fn status(&self) -> BoxFuture<'_, Result<TunnelProviderAvailability, Broken>> {
            Box::pin(async {
                match self.way {
                    Way::Fails => Err(Broken("it crashed".into())),
                    _ => Ok(available("v1".into())),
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
                report.tell(News::Connecting { detail: None });
                let url = match self.way {
                    Way::Fails => return Err(Broken("no free port".into())),
                    Way::Wrong => "ftp://a.test".into(),
                    _ => format!("https://{}.test", target.port),
                };
                if self.way != Way::Slow {
                    let stability = Some(TunnelStability::Ephemeral);
                    report.tell(News::Ready {
                        url,
                        stability,
                        detail: None,
                    });
                }
                match self.way {
                    Way::Leaves => return Ok(()),
                    Way::Flaky => report.tell(News::Failed {
                        message: "lost it".into(),
                        recoverable: true,
                    }),
                    Way::Stubborn => std::future::pending().await,
                    _ => {}
                }
                stop.asked().await;
                let reason = Some("requested".into());
                report.tell(News::Closed { reason });
                Err(Broken("this does not matter".into()))
            })
        }
    }

    struct Setting {
        tunnels: Arc<Tunnels>,
        told: mpsc::UnboundedReceiver<TunnelExposure>,
    }

    impl Setting {
        fn new(way: Way) -> Self {
            let updates = Arc::new(EventBus::default());
            let (tell, told) = mpsc::unbounded_channel();
            updates.listen(move |update| match &**update {
                Event::Tunnel(tunnel) => tell.send((**tunnel).clone()).is_ok(),
                other => panic!("{other:?}"),
            });
            let tunnels = Tunnels::new(vec![stand_in("a", way)], updates);
            Self {
                tunnels: Arc::new(tunnels),
                told,
            }
        }

        async fn open(&self, id: &str) -> Result<TunnelExposure, TunnelError> {
            self.tunnels.open(wish(id), std::future::pending()).await
        }

        async fn told(&mut self) -> (State, Option<String>, Option<String>) {
            let told = self.told.recv().await.unwrap();
            (told.state, told.detail, told.error)
        }
    }

    fn wish(id: &str) -> Wish {
        Wish {
            id: Some(id.into()),
            provider: " a ".into(),
            host: " 127.0.0.1 ".into(),
            port: 80,
            label: Some("Web".into()),
            slug: None,
        }
    }

    #[tokio::test]
    async fn providers_tell_what_they_are() {
        let providers = vec![stand_in("b", Way::Fails), stand_in("a", Way::Usual)];
        let tunnels = Tunnels::new(providers, Arc::default());
        let found = tunnels.providers().await;
        let found = found
            .into_iter()
            .map(|it| (it.id, it.plugin_id, it.label, it.availability));
        let expected = [
            (
                "a".into(),
                "plugin-a".into(),
                "A".into(),
                available("v1".into()),
            ),
            (
                "b".into(),
                "plugin-b".into(),
                "B".into(),
                unavailable("it crashed".into(), None, None),
            ),
        ];
        assert_eq!(found.collect::<Vec<_>>(), expected);
    }

    #[tokio::test]
    async fn a_tunnel_opens_and_closes() {
        let mut setting = Setting::new(Way::Usual);
        let opened = setting.open(" one ").await.unwrap();
        assert_eq!((&*opened.id, opened.state), ("one", State::Ready));
        assert_eq!(
            (&*opened.provider_id, &*opened.target.host),
            ("a", "127.0.0.1")
        );
        assert_eq!(opened.url.as_deref(), Some("https://80.test"));
        assert_eq!(opened.stability, Some(TunnelStability::Ephemeral));
        assert_eq!(setting.tunnels.list(), std::slice::from_ref(&opened));
        assert_eq!(setting.tunnels.get("one"), Some(opened));
        let again = setting.open("one").await.unwrap_err();
        assert_eq!(again.code(), "exposure_duplicate");

        let tunnels = &setting.tunnels;
        assert_eq!(
            tokio::join!(tunnels.close("one"), tunnels.close("one")),
            (true, true)
        );
        assert!(!tunnels.close("one").await);
        assert_eq!(tunnels.list(), []);
        assert_eq!(setting.told().await, (State::Connecting, None, None));
        assert_eq!(setting.told().await, (State::Ready, None, None));
        let reason = Some("requested".into());
        assert_eq!(setting.told().await, (State::Closed, reason, None));
        assert!(setting.told.try_recv().is_err());
    }

    #[tokio::test]
    async fn plugins_bring_providers_and_take_them_away() {
        let mut setting = Setting::new(Way::Usual);
        let tunnels = Arc::clone(&setting.tunnels);
        let own = |ids: &[&str]| {
            let own = ids.iter().map(|id| of_plugin("mine", id, Way::Usual));
            own.collect::<Vec<_>>()
        };
        let names = || tunnels.known().keys().cloned().collect::<Vec<_>>();
        for (ids, code, text) in [
            (
                ["b", "a"],
                "provider_duplicate",
                "Tunnel provider \"a\" is already registered",
            ),
            (
                ["b", " "],
                "invalid_target",
                "Tunnel provider ID is required",
            ),
        ] {
            let refused = tunnels.register(own(&ids)).unwrap_err();
            assert_eq!((refused.code(), &*refused.to_string()), (code, text));
        }
        // It is all of them or none.
        assert_eq!(names(), ["a"]);
        tunnels.register(own(&["b", "c"])).unwrap();
        for provider in ["a", "b", "c"] {
            let wish = Wish {
                provider: provider.into(),
                ..wish(provider)
            };
            tunnels.open(wish, std::future::pending()).await.unwrap();
            setting.told().await;
            setting.told().await;
        }

        // The one of somebody else stays as it is.
        let closing = tunnels.replace_of("mine", own(&["a", "c", "d"]));
        assert_eq!(names(), ["a", "c", "d"]);
        assert_eq!(tunnels.known()["a"].about().plugin, "plugin-a");
        closing.await;
        let open = || tunnels.list().into_iter().map(|it| it.id);
        assert_eq!(open().collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(setting.told().await.0, State::Closed);

        tunnels.forget_of("mine");
        assert_eq!(names(), ["a"]);
        assert_eq!(open().count(), 2);
    }

    #[tokio::test]
    async fn all_tunnels_close_at_the_end() {
        let setting = Setting::new(Way::Usual);
        for id in ["one", "two"] {
            setting.open(id).await.unwrap();
        }
        let ids = setting.tunnels.list().into_iter().map(|it| it.id);
        assert_eq!(ids.collect::<Vec<_>>(), ["one", "two"]);
        setting.tunnels.close_all().await;
        assert_eq!(setting.tunnels.list(), []);
    }

    #[tokio::test]
    async fn a_tunnel_that_does_not_open_says_why() {
        for (way, why) in [
            (Way::Fails, "no free port"),
            (
                Way::Wrong,
                "Tunnel provider \"a\" reported invalid URL: ftp://a.test",
            ),
        ] {
            let mut setting = Setting::new(way);
            let failed = setting.open("one").await.unwrap_err();
            assert_eq!((failed.code(), &*failed.to_string()), ("open_failed", why));
            assert_eq!(setting.tunnels.get("one"), None);
            setting.told().await;
            assert_eq!(setting.told().await, (State::Error, None, Some(why.into())));
        }
    }

    #[tokio::test]
    async fn a_tunnel_that_ends_by_itself_has_failed() {
        let mut setting = Setting::new(Way::Leaves);
        setting.open("one").await.unwrap();
        setting.told().await;
        setting.told().await;
        let why = Some("The tunnel provider closed the tunnel".into());
        assert_eq!(setting.told().await, (State::Error, None, why));
    }

    #[tokio::test]
    async fn one_that_we_close_has_not_failed_even_after_an_error() {
        let mut setting = Setting::new(Way::Flaky);
        setting.open("one").await.unwrap();
        setting.told().await;
        setting.told().await;
        let error = Some("lost it".to_owned());
        assert_eq!(setting.told().await, (State::Error, None, error.clone()));
        setting.tunnels.close("one").await;
        let reason = Some("requested".into());
        assert_eq!(setting.told().await, (State::Closed, reason, error));
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_waits_forever() {
        let setting = Setting::new(Way::Slow);
        let started = tokio::time::Instant::now();
        let slow = setting.open("one").await.unwrap_err();
        assert_eq!((slow.code(), started.elapsed()), ("open_timeout", PATIENCE));
        let left = setting.tunnels.open(wish("two"), std::future::ready(()));
        assert_eq!(left.await, Err(TunnelError::Aborted));
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(setting.tunnels.list(), []);

        let setting = Setting::new(Way::Stubborn);
        setting.open("one").await.unwrap();
        let started = tokio::time::Instant::now();
        assert!(setting.tunnels.close("one").await);
        assert_eq!((started.elapsed(), setting.tunnels.list()), (GRACE, vec![]));
        // The first one is still there, and what it says is not about this one.
        setting.open("one").await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_tunnel_that_is_closed_too_early_was_never_there() {
        let setting = Setting::new(Way::Slow);
        let close = async {
            tokio::task::yield_now().await;
            setting.tunnels.close("one").await
        };
        let (opened, closed) = tokio::join!(setting.open("one"), close);
        let why = "Tunnel closed before becoming ready".into();
        assert_eq!((opened, closed), (Err(TunnelError::Failed(why)), true));
    }

    #[tokio::test]
    async fn a_wish_has_to_make_sense() {
        let setting = Setting::new(Way::Usual);
        for (change, code, text) in [
            (
                Wish {
                    provider: " b ".into(),
                    host: String::new(),
                    ..wish("one")
                },
                "provider_not_found",
                "Unknown tunnel provider: b",
            ),
            (
                Wish {
                    host: " a:1 ".into(),
                    port: 0,
                    ..wish("one")
                },
                "invalid_target",
                "Tunnel target host must be a valid hostname or IP address (got \" a:1 \")",
            ),
            (
                Wish {
                    port: 65536,
                    ..wish(" ")
                },
                "invalid_target",
                "Tunnel target port must be an integer between 1 and 65535 (got 65536)",
            ),
            (
                wish(" "),
                "invalid_target",
                "Tunnel exposure ID must not be empty",
            ),
        ] {
            let refused = setting.tunnels.open(change, std::future::pending()).await;
            let refused = refused.unwrap_err();
            assert_eq!((refused.code(), &*refused.to_string()), (code, text));
        }
        let unnamed = Wish {
            id: None,
            ..wish("")
        };
        let opened = setting.tunnels.open(unnamed, std::future::pending()).await;
        assert!(opened.unwrap().id.starts_with("tun_"));
    }
}
