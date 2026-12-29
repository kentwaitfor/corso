//! Plugins that take care of worktrees.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use corso_core::git::managers::{ManagerId, ToMake, ToRemove, ToRestore};
use corso_git::Managing;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use crate::messages::Content;
use crate::running::{NoAnswer, Plugin};
use crate::service::Plugins;
use crate::sessions::PluginId;

/// All that plugins do for one worktree has to be done after this.
const LIMIT: Duration = Duration::from_secs(120);

/// What a plugin can do beside making worktrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagerOffer {
    #[serde(rename = "hasRemove")]
    pub removes: bool,
    #[serde(rename = "hasRestore")]
    pub restores: bool,
}

/// What a plugin is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Create,
    Remove,
    Restore,
}

impl Task {
    /// The name of the message, which is also for people.
    pub fn name(self) -> &'static str {
        match self {
            Self::Create => "worktree.create",
            Self::Remove => "worktree.remove",
            Self::Restore => "worktree.restore",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Done {
    Created { path: String },
    Removed,
    Restored { path: String },
}

type Running = (PluginId, Arc<Plugin>, ManagerOffer);

impl Plugins {
    /// Those that take care of worktrees, in the order of their ids.
    fn managers(&self) -> Vec<Running> {
        let running = self.processes().into_iter();
        let managers = running.filter_map(|(id, plugin)| {
            let offer = *plugin
                .manager
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            offer.map(|offer| (id, plugin, offer))
        });
        managers.collect()
    }

    fn manager(&self, id: &ManagerId) -> Option<Running> {
        let id = PluginId::new(id.as_str());
        self.managers().into_iter().find(|(own, ..)| *own == id)
    }
}

/// `None` if the plugin does not want to.
async fn ask(
    (id, plugin, _): &Running,
    task: Task,
    request: &impl Serialize,
    limit: Duration,
) -> Result<Option<Done>, String> {
    let failed = |why: String| format!("Plugin {id} {} failed: {why}", task.name());
    let request = serde_json::to_value(request).map_err(|error| failed(error.to_string()))?;
    let answer = plugin.manage(task, request, limit).await;
    let answer = match answer.map_err(|error: NoAnswer| failed(error.to_string()))? {
        Content::Json(answer) => answer.unwrap_or_default(),
        Content::Bytes(_) => return Err(failed("The plugin answered with bytes".into())),
    };
    if answer == Value::Null {
        return Ok(None);
    }
    let done = serde_json::from_value(answer).map_err(|error| failed(error.to_string()))?;
    match (task, &done) {
        (Task::Create, Done::Created { path }) | (Task::Restore, Done::Restored { path })
            if !path.is_empty() =>
        {
            Ok(Some(done))
        }
        (Task::Remove, Done::Removed) => Ok(Some(done)),
        _ => Err(failed("The plugin returned an invalid result".into())),
    }
}

impl Managing for Plugins {
    fn makes(&self) -> bool {
        !self.managers().is_empty()
    }

    fn restores(&self, manager: &ManagerId) -> bool {
        self.manager(manager)
            .is_some_and(|(_, _, offer)| offer.restores)
    }

    fn make(&self, wanted: ToMake) -> BoxFuture<'_, Result<Option<(ManagerId, String)>, String>> {
        Box::pin(async move {
            let end = Instant::now() + LIMIT;
            for manager in self.managers() {
                let rest = end.saturating_duration_since(Instant::now());
                if rest.is_zero() {
                    return Err("Worktree creation manager budget expired".into());
                }
                if let Some(Done::Created { path }) =
                    ask(&manager, Task::Create, &wanted, rest).await?
                {
                    let id = ManagerId::new(&manager.0.to_string());
                    return Ok(id.map(|id| (id, path)));
                }
            }
            Ok(None)
        })
    }

    fn restore<'a>(
        &'a self,
        manager: &'a ManagerId,
        gone: ToRestore,
    ) -> BoxFuture<'a, Result<Option<String>, String>> {
        Box::pin(async move {
            let manager = self.manager(manager).filter(|(_, _, offer)| offer.restores);
            let Some(manager) = manager else {
                return Ok(None);
            };
            let done = ask(&manager, Task::Restore, &gone, LIMIT).await?;
            Ok(done.and_then(|done| match done {
                Done::Restored { path } => Some(path),
                _ => None,
            }))
        })
    }

    fn remove<'a>(
        &'a self,
        manager: &'a ManagerId,
        leaving: ToRemove,
    ) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let manager = self.manager(manager).filter(|(_, _, offer)| offer.removes);
            let Some(manager) = manager else {
                return Ok(false);
            };
            let done = ask(&manager, Task::Remove, &leaving, LIMIT).await?;
            Ok(done.is_some())
        })
    }
}
