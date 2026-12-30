//! The providers of all plugins that run.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use corso_providers::Provider;

use super::adapter::OfPlugin;
use super::launch::Start;
use super::wire::ProviderOffer;
use super::{Runtime, Way, icon, lock};
use crate::sessions::PluginId;

/// Shared by the plugins, which put their providers here, and the daemon, which takes them from here.
#[derive(Default)]
pub struct PluginProviders {
    /// The daemon's own ones.
    taken: Vec<String>,
    all: Mutex<Vec<Registered>>,
}

/// A provider with the user's settings.
pub struct Made {
    pub provider: Box<dyn Provider>,
    /// Differs for each time that the plugin was started.
    pub start: u64,
}

struct Registered {
    offer: ProviderOffer,
    icon: Option<String>,
    way: Way,
    start: u64,
    /// The last one that was made. Another change of the settings must not end its connection.
    made: Option<(Chosen, Arc<Runtime>)>,
}

/// What the user chose for the provider's program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    pub command: Option<Vec<String>>,
    pub environment: BTreeMap<String, String>,
}

impl PluginProviders {
    /// No plugin can use the names of the daemon's own providers.
    pub fn new(taken: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            taken: taken.into_iter().map(Into::into).collect(),
            all: Mutex::default(),
        }
    }

    /// Their names, in the order in which they came. The second part says whether it is of no use without settings.
    pub fn ids(&self) -> Vec<(String, bool)> {
        let all = lock(&self.all);
        let ids = all.iter().map(|one| &one.offer);
        ids.map(|offer| (offer.id.clone(), offer.requires_configuration))
            .collect()
    }

    /// `instructions` are the user's for every agent.
    pub fn make(&self, id: &str, chosen: Chosen, instructions: &str) -> Option<Made> {
        let mut all = lock(&self.all);
        let one = all.iter_mut().find(|one| one.offer.id == id)?;
        let runtime = match &one.made {
            Some((known, runtime)) if *known == chosen => Arc::clone(runtime),
            _ => {
                let usual = one.offer.command.as_deref();
                let Chosen {
                    command,
                    environment,
                } = chosen.clone();
                let start = Start::new(usual, command, environment);
                let runtime = Runtime::new(one.offer.clone(), one.way.clone(), start);
                let runtime = Arc::new(runtime);
                one.made = Some((chosen, Arc::clone(&runtime)));
                runtime
            }
        };
        Some(Made {
            provider: Box::new(OfPlugin::new(runtime, one.icon.clone(), instructions)),
            start: one.start,
        })
    }

    /// Takes all providers of a plugin, or none. `folder` is the plugin's.
    pub(crate) fn add(
        &self,
        folder: &Path,
        way: &Way,
        start: u64,
        offers: &[ProviderOffer],
    ) -> Result<(), String> {
        let plugin = &way.plugin;
        let mut new = vec![];
        for offer in offers {
            let icon = offer.icon_path.as_deref();
            new.push(Registered {
                offer: offer.clone(),
                icon: icon.map(|icon| icon::read(folder, icon)).transpose()?,
                way: way.clone(),
                start,
                made: None,
            });
        }
        let mut all = lock(&self.all);
        for offer in offers {
            let id = &offer.id;
            if self.taken.contains(id) {
                return Err(format!(
                    "Plugin {plugin} cannot register builtin provider ID \"{id}\""
                ));
            }
            if all.iter().any(|one| one.offer.id == *id) {
                return Err(format!(
                    "Plugin {plugin} cannot register provider ID \"{id}\" twice"
                ));
            }
        }
        all.extend(new);
        Ok(())
    }

    pub(crate) fn has_of(&self, plugin: &PluginId) -> bool {
        lock(&self.all).iter().any(|one| one.way.plugin == *plugin)
    }

    /// Whether there was any.
    pub(crate) fn remove(&self, plugin: &PluginId) -> bool {
        let gone: Vec<_> = {
            let mut all = lock(&self.all);
            let (gone, stay) = std::mem::take(&mut *all)
                .into_iter()
                .partition(|one| one.way.plugin == *plugin);
            *all = stay;
            gone
        };
        !gone.is_empty()
    }
}
