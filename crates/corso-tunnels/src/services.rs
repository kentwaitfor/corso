//! Tunnels to the services of workspaces. The daemon chooses their ids, so that it finds a tunnel again when its
//! service ends.

use std::fmt;
use std::sync::Arc;

use corso_protocol::TunnelExposure;
use futures_util::future::join_all;
use icu_normalizer::DecomposingNormalizerBorrowed;

use crate::tunnels::{TunnelError, Tunnels, Wish};

const PREFIX: &str = "service:";
/// How long a part of a name on the internet can be.
const LONGEST: usize = 63;

/// A service that a tunnel can lead to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub workspace: String,
    pub name: String,
}

/// The id of its tunnel.
impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PREFIX}{}:{}", self.workspace, self.name)
    }
}

impl Service {
    pub fn new(workspace: &str, name: &str) -> Self {
        Self {
            workspace: workspace.to_owned(),
            name: name.to_owned(),
        }
    }

    /// `None` if this is the id of another tunnel.
    pub fn of(id: &str) -> Option<Self> {
        let (workspace, name) = id.strip_prefix(PREFIX)?.split_once(':')?;
        (!workspace.is_empty() && !name.is_empty()).then(|| Self::new(workspace, name))
    }
}

/// Where a service listens, and what its tunnel is named after.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub host: &'a str,
    pub port: i64,
    pub branch: Option<&'a str>,
    pub project: &'a str,
}

impl Tunnels {
    /// Opens a tunnel to a service and waits until it is ready.
    pub async fn open_service(
        self: &Arc<Self>,
        service: &Service,
        provider: String,
        place: Place<'_>,
    ) -> Result<TunnelExposure, TunnelError> {
        let wish = Wish {
            id: Some(service.to_string()),
            provider,
            host: place.host.into(),
            port: place.port,
            label: Some(service.name.clone()),
            slug: Some(slug(&service.name, place.branch, place.project)),
        };
        // As in Paseo, it also opens if whoever wanted it is gone.
        self.open(wish, std::future::pending()).await
    }

    pub fn of_service(&self, service: &Service) -> Option<TunnelExposure> {
        self.get(&service.to_string())
    }

    pub async fn close_service(&self, service: &Service) -> bool {
        self.close(&service.to_string()).await
    }

    /// Closes the tunnels to all services that are not to be kept.
    pub async fn keep_services(&self, is_kept: impl Fn(&Service) -> bool) {
        let all = self.list().into_iter();
        let all = all.filter_map(|tunnel| Service::of(&tunnel.id));
        let ended: Vec<_> = all.filter(|service| !is_kept(service)).collect();
        join_all(ended.iter().map(|service| self.close_service(service))).await;
    }
}

/// A name for the tunnel that could stand in an address.
fn slug(service: &str, branch: Option<&str>, project: &str) -> String {
    let branch = branch.map(str::trim);
    let branch = branch.filter(|branch| !["", "main", "master"].contains(branch));
    let parts = [Some(service), branch, Some(project)];
    let parts: Vec<_> = parts.into_iter().flatten().map(plain).collect();
    let whole = parts.join("--");
    if whole.len() <= LONGEST {
        return whole;
    }
    let mark = format!("--{:08x}", fnv1a(&whole));
    let start = whole[..LONGEST - mark.len()].trim_end_matches('-');
    format!("{start}{mark}")
}

/// Only small letters and digits, with a line in place of all others. Letters lose their accents.
fn plain(text: &str) -> String {
    let split = DecomposingNormalizerBorrowed::new_nfkd();
    let text = split.normalize(&text.to_lowercase()).into_owned();
    let text = text.replace(|letter| ('\u{300}'..='\u{36f}').contains(&letter), "");
    let is_other = |letter: char| !letter.is_ascii_lowercase() && !letter.is_ascii_digit();
    let parts = text.split(is_other).filter(|part| !part.is_empty());
    let name = parts.collect::<Vec<_>>().join("-");
    match name.is_empty() {
        true => "untitled".into(),
        false => name,
    }
}

fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_says_which_service_it_is() {
        let service = Service::new("wks_abc", "dev:web");
        assert_eq!(service.to_string(), "service:wks_abc:dev:web");
        assert_eq!(Service::of("service:wks_abc:dev:web"), Some(service));
        let others = [
            "tun_123",
            "service:missing-script",
            "service::web",
            "service:wks_1:",
        ];
        assert!(others.iter().all(|id| Service::of(id).is_none()));
    }

    #[test]
    fn a_name_says_service_branch_and_project() {
        let login = slug("dev", Some("feat/login"), "My App");
        assert_eq!(login, "dev--feat-login--my-app");
        for branch in [None, Some(" "), Some("main"), Some(" master ")] {
            assert_eq!(slug("dev", branch, "paseo"), "dev--paseo");
        }
        assert_eq!(slug("Café №1", None, "日本"), "cafe-o1--untitled");
    }

    /// The expected texts come from Paseo.
    #[test]
    fn a_long_name_ends_in_a_mark() {
        let service = "very-long-service-name";
        let branch = Some("feature/really-really-long-branch-name-for-testing");
        let long = slug(service, branch, "organization-monorepo-application");
        assert_eq!(
            long,
            "very-long-service-name--feature-really-really-long-br--307e1121"
        );
        let cut = slug(&"a".repeat(51), None, &"b".repeat(20));
        assert_eq!(
            cut,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa--364227f8"
        );
    }
}
