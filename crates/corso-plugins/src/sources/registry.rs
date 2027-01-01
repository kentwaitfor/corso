//! Lists of reviewed plugins, such as Paseo's own. A list says which commit or package a plugin is, and the plugin
//! itself comes from there.

use std::time::Duration;

use corso_protocol::{
    DaemonFrame, PluginListing, PluginListingDetail, PluginListingIndex, SessionOutboundMessage,
};
use corso_system::http::{Api, Failure};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use super::npm::Artifact;
use super::{Target, Wanted};
use crate::service::{NotDone, not_done};

const PASEOS: &str = "https://plugins.paseo.sh";
const LIMIT: Duration = Duration::from_secs(30);

/// The lists that this daemon can use.
#[derive(Debug, Clone, Default)]
pub struct Registries {
    /// The one for plugins without the name of a list. Paseo's if there is none.
    pub usual: Option<String>,
    /// What lets us in, by the host and its port.
    pub sign_ins: IndexMap<String, String>,
}

impl Registries {
    /// `saved` is `pluginRegistries` of the settings file.
    pub fn new(usual: Option<String>, saved: &Value) -> Self {
        let saved = saved.as_object().into_iter().flatten();
        let sign_ins = saved.filter_map(|(host, own)| {
            let sign_in = own["authorization"].as_str()?;
            Some((host.clone(), sign_in.to_owned()))
        });
        Self {
            usual,
            sign_ins: sign_ins.collect(),
        }
    }

    fn usual(&self) -> &str {
        let usual = self.usual.as_deref().unwrap_or(PASEOS);
        usual.trim_end_matches('/')
    }

    /// The server of a list, and the headers for it.
    fn api(&self, address: &str) -> Result<(Url, Api), NotDone> {
        let url = Url::parse(address).map_err(|_| NotDone("Invalid URL".into()))?;
        let is_web = matches!(url.scheme(), "http" | "https");
        if !is_web || !url.username().is_empty() || url.password().is_some_and(|it| !it.is_empty())
        {
            let why = "Registry base must be an HTTP(S) URL without credentials";
            return Err(NotDone(why.into()));
        }
        let mut api = Api::at(&url).map_err(not_done)?;
        if let Some(sign_in) = self.sign_ins.get(&host(&url)) {
            let is_near = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if url.scheme() != "https" && !is_near {
                return Err(NotDone("Registry credentials require HTTPS".into()));
            }
            api.add_header("authorization", sign_in).map_err(not_done)?;
        }
        Ok((url, api))
    }

    /// A page of the usual list, which only says what there is.
    async fn show(&self, path: &str) -> Result<Value, NotDone> {
        let base = self.usual();
        let (_, api) = self.api(base)?;
        ask(&api, path).await.map_err(|trouble| match trouble {
            Trouble::NoAnswer => NotDone(format!(
                "Could not reach plugin registry {base}/{path}. Retry later."
            )),
            Trouble::Refused(status) => {
                NotDone(format!("Plugin registry returned {status} for {path}"))
            }
            Trouble::Unreadable(why) => NotDone(why),
        })
    }

    /// All plugins of the usual list, without those that this version cannot read.
    pub async fn list(&self) -> Result<PluginListingIndex, NotDone> {
        let mut index = self.show("index.json").await?;
        let Some(Value::Array(plugins)) = index.get_mut("plugins").map(Value::take) else {
            return Err(NotDone(
                "The plugin registry sent no list of plugins".into(),
            ));
        };
        index["plugins"] = json!([]);
        let mut index = read_index(index).map_err(NotDone)?;
        let known = plugins.into_iter().filter_map(|plugin| {
            serde_json::from_value::<Found>(plugin["artifact"].clone()).ok()?;
            let plugin: Vec<PluginListing> = read_index(json!({
                "schemaVersion": 1, "registry": { "name": "", "url": PASEOS }, "categories": [],
                "plugins": [plugin], "featured": [], "generatedAt": "",
            }))
            .ok()?
            .plugins;
            plugin.into_iter().next()
        });
        index.plugins = known.collect();
        Ok(index)
    }

    /// One plugin of the usual list, with all that is said about it.
    pub async fn get(&self, id: &str) -> Result<PluginListingDetail, NotDone> {
        if !is_id(id) {
            return Err(NotDone(format!("Invalid registry plugin ID: {id}")));
        }
        let plugin = self.show(&format!("plugins/{id}.json")).await?;
        serde_json::from_value::<Found>(plugin["artifact"].clone()).map_err(not_done)?;
        let answer = read("plugin.registry.get.response", "plugin", plugin).map_err(NotDone)?;
        let SessionOutboundMessage::PluginRegistryGetResponse(answer) = answer else {
            return Err(NotDone("The plugin registry sent something else".into()));
        };
        match answer.payload.plugin.id == id {
            true => Ok(answer.payload.plugin),
            false => Err(another_plugin()),
        }
    }

    /// What a list has for a plugin now. The list counts how often it is asked for `install`.
    pub async fn resolve(&self, listed: &Listed, installs: bool) -> Result<Found, NotDone> {
        #[derive(Deserialize)]
        struct Page {
            id: String,
            artifact: Found,
        }
        let id = &listed.id;
        let (url, mut api) = self.api(&listed.url)?;
        let host = host(&url);
        if installs {
            api.add_header("x-paseo-install", "1").map_err(not_done)?;
        }
        let path = format!("plugins/{id}.json");
        let page = ask(&api, &path).await.map_err(|trouble| match trouble {
            Trouble::NoAnswer => {
                let advice = match installs {
                    true => format!(
                        "Plugin {id} was not installed. Retry or use an explicit npm: or github: source."
                    ),
                    false => format!("Could not check updates for {id}. Retry later."),
                };
                let base = listed.url.trim_end_matches('/');
                NotDone(format!("Could not reach plugin registry {base}/{path}. {advice}"))
            }
            Trouble::Refused(404) => {
                let advice = match installs {
                    true => format!(
                        "If you intended a local directory, use ./{id}. If you intended a GitHub source, use git:{id}, or a full Git URL for another Git host."
                    ),
                    false => "Check that the installed plugin is still published in this registry before updating.".into(),
                };
                NotDone(format!("Plugin {id} was not found in registry {host}. {advice}"))
            }
            Trouble::Refused(status) => {
                NotDone(format!("Registry {host} returned {status} for {id}"))
            }
            Trouble::Unreadable(why) => NotDone(why),
        })?;
        let page: Page = serde_json::from_value(page).map_err(not_done)?;
        match page.id == *id {
            true => Ok(page.artifact),
            false => Err(another_plugin()),
        }
    }
}

fn another_plugin() -> NotDone {
    NotDone("Registry returned a different plugin ID".into())
}

/// The host, with its port if that is not the usual one.
fn host(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.into(),
    }
}

enum Trouble {
    NoAnswer,
    Refused(u16),
    Unreadable(String),
}

async fn ask(api: &Api, path: &str) -> Result<Value, Trouble> {
    let path = format!("/{path}");
    let answer = tokio::time::timeout(LIMIT, api.get(&path, &[])).await;
    answer
        .map_err(|_| Trouble::NoAnswer)?
        .map_err(|failure| match failure {
            // Paseo does not follow a list to another address.
            Failure::Refused {
                status: 301 | 302 | 303 | 307 | 308,
                ..
            }
            | Failure::Page {
                status: 301 | 302 | 303 | 307 | 308,
                ..
            } => Trouble::NoAnswer,
            Failure::Page {
                status: 200..=299, ..
            } => Trouble::Unreadable("The plugin registry sent a page instead of a list".into()),
            Failure::Refused { status, .. } | Failure::Page { status, .. } => {
                Trouble::Refused(status)
            }
            Failure::Broken { .. } => Trouble::NoAnswer,
        })
}

/// Reads what a list sent with the rules for the message that it becomes a part of.
fn read(kind: &str, name: &str, content: Value) -> Result<SessionOutboundMessage, String> {
    let message = json!({ "type": kind, "payload": { "requestId": "", name: content } });
    let frame = json!({ "type": "session", "message": message }).to_string();
    let frame = corso_protocol::decode::<DaemonFrame>(&frame).map_err(|error| error.to_string())?;
    match frame.message {
        DaemonFrame::Session(session) => Ok(session.message),
        _ => Err("The plugin registry sent something else".into()),
    }
}

fn read_index(index: Value) -> Result<PluginListingIndex, String> {
    match read("plugin.registry.list.response", "index", index)? {
        SessionOutboundMessage::PluginRegistryListResponse(answer) => Ok(answer.payload.index),
        _ => Err("The plugin registry sent something else".into()),
    }
}

/// A plugin in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// The address of the list.
    pub url: String,
    /// Two words, such as `owner/plugin`.
    pub id: String,
}

impl Listed {
    /// `None` if the text means something else. `usual` is the list for plugins that are named without one.
    pub fn read(text: &str, usual: Option<&Registries>) -> Option<Self> {
        if is_id(text) {
            let url = usual.map_or(PASEOS, Registries::usual).into();
            return Some(Self {
                url,
                id: text.into(),
            });
        }
        let (host, id) = text.split_once('/')?;
        let is_host = host.contains(['.', ':']) && !host.contains(['@', '?', '#', '\\']);
        if !is_host || !is_id(id) {
            return None;
        }
        let url = Url::parse(&format!("https://{host}")).ok()?;
        Some(Self {
            url: url.origin().ascii_serialization(),
            id: id.into(),
        })
    }
}

/// Two words of small letters and digits, with a `/` between them and maybe some `-` in them.
fn is_id(text: &str) -> bool {
    let is_part = |part: &str| {
        let is_small = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        !part.is_empty() && part.bytes().all(is_small)
    };
    let is_word = |word: &str| word.split('-').all(is_part);
    text.split_once('/')
        .is_some_and(|(owner, name)| is_word(owner) && is_word(name))
}

/// What a list says that a plugin is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Raw")]
pub enum Found {
    Npm {
        package: String,
        artifact: Artifact,
    },
    Git {
        remote: String,
        commit: String,
        inside: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Raw {
    Npm {
        package: String,
        #[serde(flatten)]
        artifact: Artifact,
    },
    #[serde(rename_all = "camelCase")]
    Git {
        remote: String,
        commit: String,
        plugin_path: Option<String>,
    },
}

impl TryFrom<Raw> for Found {
    type Error = &'static str;

    fn try_from(raw: Raw) -> Result<Self, Self::Error> {
        match raw {
            Raw::Npm { package, artifact } => {
                let hash = artifact
                    .integrity
                    .strip_prefix("sha512-")
                    .unwrap_or_default();
                let hash = hash.trim_end_matches('=');
                let is_letter = |byte: u8| byte.is_ascii_alphanumeric() || b"+/".contains(&byte);
                let is_exact = super::versions::Version::read(&artifact.version).is_ok()
                    && artifact
                        .version
                        .starts_with(|first: char| first.is_ascii_digit());
                let is_part = |part: &str| {
                    let is_small = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
                    let is_fine = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
                    part.as_bytes().first().is_some_and(is_small) && part.bytes().all(is_fine)
                };
                let scoped = package
                    .strip_prefix('@')
                    .map(|package| package.split_once('/'));
                let is_package = match scoped {
                    Some(parts) => parts.is_some_and(|(scope, own)| is_part(scope) && is_part(own)),
                    None => is_part(&package),
                };
                let is_fine = is_package
                    && is_exact
                    && Url::parse(&artifact.resolved).is_ok()
                    && !hash.is_empty()
                    && hash.bytes().all(is_letter);
                match is_fine {
                    true => Ok(Self::Npm { package, artifact }),
                    false => Err("The plugin registry has an invalid npm artifact"),
                }
            }
            Raw::Git {
                remote,
                commit,
                plugin_path,
            } => {
                let is_path = |path: &String| !path.is_empty() && !path.contains(['\\', ':']);
                let is_fine = !remote.is_empty()
                    && corso_git::sources::is_commit(&commit)
                    && plugin_path.as_ref().is_none_or(is_path);
                match is_fine {
                    true => Ok(Self::Git {
                        remote,
                        commit,
                        inside: plugin_path,
                    }),
                    false => Err("The plugin registry has an invalid Git artifact"),
                }
            }
        }
    }
}

impl Found {
    pub fn target(&self) -> Target {
        match self {
            Self::Npm { artifact, .. } => Target::Npm(artifact.clone()),
            Self::Git { commit, .. } => Target::Git {
                commit: commit.clone(),
            },
        }
    }

    /// How to install exactly this.
    pub fn wanted(self) -> Wanted {
        match self {
            Self::Npm { package, artifact } => Wanted {
                place: format!("npm:{package}@{}", artifact.version),
                revision: None,
                inside: None,
            },
            Self::Git {
                remote,
                commit,
                inside,
            } => Wanted {
                place: format!("git:{remote}"),
                revision: Some(commit),
                inside,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_of_a_list_are_told_from_other_places() {
        let own = Registries {
            usual: Some("https://list.example/own/".into()),
            ..Registries::default()
        };
        let read = |text| Listed::read(text, Some(&own)).map(|it| (it.url, it.id));
        let found = |url: &str, id: &str| Some((url.to_owned(), id.to_owned()));
        assert_eq!(read("me/a-b"), found("https://list.example/own", "me/a-b"));
        assert_eq!(
            read("git.example:8443/me/a"),
            found("https://git.example:8443", "me/a")
        );
        assert_eq!(Listed::read("me/a", None).unwrap().url, PASEOS);
        for text in [
            "me/A",
            "me/a-",
            "a",
            "a/b/c",
            "github:me/a",
            "npm:@me/a",
            "me@a.b/c/d",
            "a.b/c",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[tokio::test]
    async fn a_password_is_only_sent_where_nobody_can_read_it() {
        let sign_ins = json!({ "list.example": { "authorization": "Bearer a" } });
        let usual = |usual: &str| Registries::new(Some(usual.into()), &sign_ins);
        let error = usual("http://list.example").list().await.unwrap_err();
        assert_eq!(error.0, "Registry credentials require HTTPS");
        let error = usual("https://me:a@list.example").list().await.unwrap_err();
        assert!(error.0.contains("without credentials"));
        assert!(
            usual("https://list.example")
                .api("https://list.example")
                .is_ok()
        );
    }

    #[test]
    fn a_list_cannot_name_something_that_is_not_exact() {
        let hash = format!("sha512-{}==", "a".repeat(86));
        let npm = |package: &str, version: &str| {
            let found = json!({ "kind": "npm", "package": package, "version": version,
                "resolved": "https://npm.example/a.tgz", "integrity": hash });
            serde_json::from_value::<Found>(found)
        };
        let git = |commit: &str, path: &str| {
            let found =
                json!({ "kind": "git", "remote": "a", "commit": commit, "pluginPath": path });
            serde_json::from_value::<Found>(found)
        };
        assert!(npm("@me/a", "1.0.0-b").is_ok() && git(&"a".repeat(40), "b/c").is_ok());
        assert!(npm("a", "latest").is_err() && npm("a@1", "1.0.0").is_err());
        assert!(git("main", "b").is_err() && git(&"a".repeat(40), "b:c").is_err());
        assert!(serde_json::from_value::<Found>(json!({ "kind": "oci" })).is_err());
    }
}
