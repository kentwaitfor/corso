//! Makes profiles of the favorite models that an older Paseo kept on this device. As in Paseo, that
//! happens once for each daemon, so a profile that the user deletes does not come back.

use std::collections::HashSet;
use std::fmt::Write;

use corso_protocol::{
    AgentProfile, MutableDaemonConfig, MutableDaemonConfigPatch, ProviderSnapshotEntry,
    ProviderSnapshotEntryStatus,
};

use super::patch;
use crate::last_used::{Favorite, LastUsed};

/// The favorite models of this device, each one once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Favorites(Vec<Favorite>);

impl Favorites {
    /// Where to keep that a daemon has them, as [`Self::DONE`].
    pub fn marker(server: &str) -> String {
        format!("@paseo:legacy-favorites-to-agent-profiles:v1:{server}")
    }

    pub const DONE: &str = "1";

    /// `None` if there are none.
    pub fn of(last: &LastUsed) -> Option<Self> {
        let mut seen = HashSet::new();
        let all = last.favorites().iter();
        let all: Vec<_> = all.filter(|own| seen.insert(*own)).cloned().collect();
        (!all.is_empty()).then_some(Self(all))
    }

    /// Whether the names of their models may still come.
    pub fn wait_for(&self, providers: &[ProviderSnapshotEntry]) -> bool {
        providers.iter().any(|entry| {
            entry.status == ProviderSnapshotEntryStatus::Loading
                && self.0.iter().any(|own| own.provider == entry.provider)
        })
    }

    /// Adds a profile for each one that has none yet. `None` if all have one.
    pub fn add_to(
        &self,
        config: &MutableDaemonConfig,
        providers: &[ProviderSnapshotEntry],
    ) -> Option<MutableDaemonConfigPatch> {
        let mut all = config.agent_profiles.clone().unwrap_or_default();
        let kept = all.len();
        let mut names: HashSet<_> = all.iter().map(|profile| profile.name.clone()).collect();
        for own in &self.0 {
            let id = id(own);
            let has_one = all[..kept].iter().any(|profile| {
                let model = profile.model.as_deref().map_or("", str::trim);
                profile.id == id || (&profile.provider, model) == (&own.provider, &own.model_id)
            });
            if has_one {
                continue;
            }
            let name = name(own, providers, &names);
            names.insert(name.clone());
            all.push(AgentProfile {
                id,
                name,
                icon: None,
                color: None,
                provider: own.provider.clone(),
                model: Some(own.model_id.clone()),
                mode_id: None,
                thinking_option_id: None,
                feature_values: None,
                options: None,
                system_prompt: None,
                notes: None,
                extra: Default::default(),
            });
        }
        (all.len() > kept).then(|| patch(all))
    }
}

fn id(own: &Favorite) -> String {
    let (provider, model) = (escaped(&own.provider), escaped(&own.model_id));
    format!("legacy_favorite:{provider}:{model}")
}

/// As JavaScript's `encodeURIComponent` does it.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            escaped.push(byte.into());
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    escaped
}

/// The shortest one that is not in `taken`.
fn name(own: &Favorite, providers: &[ProviderSnapshotEntry], taken: &HashSet<String>) -> String {
    let entry = providers
        .iter()
        .find(|entry| entry.provider == own.provider);
    let models = entry.and_then(|entry| entry.models.as_deref());
    let model = models.and_then(|all| all.iter().find(|model| model.id == own.model_id));
    let or = |label: Option<&str>, id: &str| {
        let label = label.map(str::trim).filter(|label| !label.is_empty());
        label.unwrap_or(id).to_owned()
    };
    let model = or(model.map(|model| &*model.label), &own.model_id);
    let provider = or(
        entry.and_then(|entry| entry.label.as_deref()),
        &own.provider,
    );
    let both = format!("{provider} · {model}");
    let long = format!("{both} ({})", own.model_id);
    let numbered = (2_u32..).map(|number| format!("{long} {number}"));
    let mut all = [model, both, long.clone()].into_iter().chain(numbered);
    all.find(|name| !taken.contains(name))
        .expect("there is always another number")
}

/// Paseo's own cases, as far as they are about the profiles, and some more.
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn favorites(all: &[(&str, &str)]) -> Favorites {
        let all = all.iter();
        let all = all.map(|(provider, model)| json!({ "provider": provider, "modelId": model }));
        let kept = json!({ "favoriteModels": all.collect::<Vec<_>>() }).to_string();
        Favorites::of(&LastUsed::read(Some(&kept))).expect("favorites")
    }

    fn config(profiles: &Value) -> MutableDaemonConfig {
        let config = json!({ "mcp": { "injectIntoAgents": false }, "agentProfiles": profiles });
        serde_json::from_value(config).unwrap()
    }

    fn claude(status: &str) -> Vec<ProviderSnapshotEntry> {
        let model =
            |id: &str, label: &str| json!({ "provider": "claude", "id": id, "label": label });
        let entry = json!([{
            "provider": "claude",
            "status": status,
            "enabled": true,
            "label": "Claude Code",
            "models": [model("opus", "Opus"), model("sonnet", " Sonnet ")],
        }]);
        serde_json::from_value(entry).unwrap()
    }

    fn added(own: &Favorites, profiles: &Value) -> Option<Value> {
        let patch = own.add_to(&config(profiles), &claude("ready"))?;
        Some(serde_json::to_value(patch.agent_profiles).unwrap())
    }

    #[test]
    fn profiles_with_a_provider_and_a_model_come_after_the_others() {
        let own = favorites(&[("claude", "opus"), ("claude", "sonnet"), ("claude", "opus")]);
        let kept = json!({
            "id": "hand-written", "name": "My Opus", "provider": "claude", "model": "opus",
            "modeId": "plan",
        });
        let sonnet = json!({
            "id": "legacy_favorite:claude:sonnet", "name": "Sonnet", "provider": "claude",
            "model": "sonnet",
        });
        assert_eq!(added(&own, &json!([kept])), Some(json!([kept, sonnet])));
        assert_eq!(added(&own, &json!([kept, sonnet])), None);
    }

    #[test]
    fn a_name_that_is_taken_gets_longer() {
        let own = favorites(&[("claude", "opus"), ("other", "a/b c")]);
        let taken = |names: &[&str]| {
            let profile = |name: &&str| json!({ "id": name, "name": name, "provider": "codex" });
            let kept = names.iter().map(profile).collect::<Vec<_>>();
            let all = added(&own, &kept.into()).unwrap();
            let new = &all.as_array().unwrap()[names.len()..];
            assert_eq!(new[1]["id"], "legacy_favorite:other:a%2Fb%20c");
            // Nobody knows another name.
            assert_eq!(new[1]["name"], "a/b c");
            new[0]["name"].as_str().unwrap().to_owned()
        };
        let (short, both, long) = ("Opus", "Claude Code · Opus", "Claude Code · Opus (opus)");
        assert_eq!(taken(&[]), short);
        assert_eq!(taken(&[short]), both);
        assert_eq!(taken(&[short, both]), long);
        assert_eq!(taken(&[short, both, long]), format!("{long} 2"));
    }

    #[test]
    fn only_providers_of_favorites_are_waited_for() {
        assert!(favorites(&[("claude", "opus")]).wait_for(&claude("loading")));
        assert!(!favorites(&[("claude", "opus")]).wait_for(&claude("ready")));
        assert!(!favorites(&[("codex", "opus")]).wait_for(&claude("loading")));
        assert_eq!(Favorites::of(&LastUsed::default()), None);
    }
}
