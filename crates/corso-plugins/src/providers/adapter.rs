//! A provider of a plugin as the daemon sees every provider.

use std::path::PathBuf;
use std::sync::Arc;

use corso_core::agents::{About, Catalog, Earlier, Model, Session, Thinking, ToolPolicy, ToolRef};
use corso_core::program_updates::{self, Check};
use corso_providers::installed::Report;
use corso_providers::{
    Checker, Installation, Opened, Opening, Pages, Provider, ProviderError, Report as Tell, Search,
    Stop, Updater, program,
};
use corso_system::launch::Launch;
use futures_util::future::BoxFuture;
use serde_json::Value;
use tokio::sync::mpsc;

use super::talk::{Open, Talk};
use super::wire::{
    AskingInstalled, Can, Checked, Choices, History, Input, Inspected, Installing, Level, OneModel,
    Preapproved, Said, Scope, Setup, ToProvider, Token, Updated,
};
use super::{NotAvailable, Runtime};
use crate::running::Calls;

/// As many events can wait until the daemon looks at them.
const WAITING: usize = 64;

pub(crate) struct OfPlugin {
    runtime: Arc<Runtime>,
    icon: Option<String>,
    /// The user's for every agent.
    instructions: String,
}

impl OfPlugin {
    pub fn new(runtime: Arc<Runtime>, icon: Option<String>, instructions: &str) -> Self {
        Self {
            runtime,
            icon,
            instructions: instructions.into(),
        }
    }

    async fn ask_catalog(&self, cwd: Option<&str>) -> Result<Option<Catalog>, ProviderError> {
        match self.runtime.status().await {
            Ok(_) => {}
            Err(NotAvailable::Missing(_)) => return Ok(None),
            Err(NotAvailable::Says(why) | NotAvailable::Broken(why)) => {
                let mut lines = why.lines().map(str::trim);
                let line = lines.find(|line| !line.is_empty()).map(str::to_owned);
                return Err(ProviderError(line.unwrap_or(why)));
            }
        }
        let connection = self.runtime.connection().await.map_err(ProviderError)?;
        let ask = |request_id| Input::Catalog {
            request_id,
            cwd: cwd.map(Into::into),
        };
        match connection.ask(ask).await.map_err(ProviderError)? {
            Said::Catalog { catalog, .. } => Ok(Some(offered(catalog))),
            _ => Err(ProviderError(
                "Provider returned an invalid catalog response".into(),
            )),
        }
    }

    async fn start(&self, opening: Opening) -> Result<Opened, String> {
        let runtime = &self.runtime;
        let token = opening.resume.as_ref();
        let token = token.map(|session| Token::of(&runtime.id, &session.id, &session.metadata));
        let persistence = token.transpose()?;
        let connection = runtime.connection().await?;
        if opening.wrap.is_some() && !connection.does(Can::Wrap) {
            let id = &runtime.id;
            return Err(format!(
                "Provider '{id}' declares launch wrap support, but its connection does not offer session.launch_wrap"
            ));
        }
        let (talk, mut events) = Talk::new(&runtime.id, &connection);
        let setup = self.setup(&opening, connection.does(Can::ToolPolicy));
        let history = match persistence {
            Some(_) => History::Replay,
            None => History::Skip,
        };
        let input = |request_id| Input::Open {
            request_id,
            session_id: talk.id.clone(),
            config: Box::new(setup),
            persistence,
            history,
        };
        connection.open_talk(&talk, input).await?;
        let session = talk.session(&opening.config);
        let (out, waiting) = mpsc::channel(WAITING);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if out.send(event).await.is_err() {
                    return;
                }
            }
        });
        Ok(Opened {
            session,
            events: waiting,
            handle: Arc::new(Open {
                talk,
                runtime: Arc::clone(runtime),
            }),
        })
    }

    fn setup(&self, opening: &Opening, takes_policy: bool) -> Setup {
        let config = &opening.config;
        // Only what is special to this agent. The program of the provider runs already.
        let own = program::for_agent(&Launch::default(), opening);
        let options = config.provider_options.clone();
        let instructions = opening.instructions(&self.instructions).join("\n\n");
        let policy = config.tool_policy.as_ref().filter(|_| takes_policy);
        Setup {
            cwd: opening.cwd.clone(),
            env: own.environment,
            system_prompt: Some(instructions).filter(|all| !all.is_empty()),
            mcp_servers: config.tool_servers.clone().unwrap_or_default(),
            tool_policy: policy.and_then(preapproved),
            model: config.model.clone(),
            mode: config.mode.clone(),
            thinking_option: config.thinking.clone(),
            settings: options.clone().unwrap_or_default(),
            provider_options: options,
            title: opening.title.clone(),
            persist: !opening.passing,
            wrap: opening.wrap.clone(),
        }
    }

    fn installing(&self) -> Option<&Installing> {
        self.runtime.offer.installation.as_ref()
    }

    /// Asks something about the provider's program.
    async fn ask_installed(
        &self,
        what: &str,
        installed_version: Option<String>,
        ask: impl FnOnce(String, String, AskingInstalled) -> ToProvider,
    ) -> Result<Value, ProviderError> {
        let request = AskingInstalled {
            launch: self.runtime.start.as_ref().map(|start| start.program()),
            installed_version,
        };
        let provider = self.runtime.id.clone();
        let ask = |id| ask(id, provider, request);
        self.runtime.way.ask(what, ask).await.map_err(ProviderError)
    }
}

fn read<T: serde::de::DeserializeOwned>(answer: Value) -> Result<T, ProviderError> {
    serde_json::from_value(answer).map_err(|error| ProviderError(error.to_string()))
}

/// The tools that the user allowed, as far as a plugin can hear of them.
fn preapproved(policy: &ToolPolicy) -> Option<Preapproved> {
    let all = policy.preapproved.iter();
    let tools = all.filter(|tool| matches!(tool, ToolRef::Mcp { .. }));
    let preapproved: Vec<_> = tools.cloned().collect();
    (!preapproved.is_empty()).then_some(Preapproved { preapproved })
}

fn offered(choices: Choices) -> Catalog {
    let Choices {
        models,
        modes,
        thinking_options,
        default_model,
        default_mode,
        default_thinking_option,
    } = choices;
    let levels = |levels: Vec<Level>| {
        let levels = levels.into_iter().map(|level| Thinking {
            id: level.id,
            label: level.label,
            description: level.description,
            default: level.is_default,
            metadata: level.metadata,
        });
        levels.collect::<Vec<_>>()
    };
    let model = |model: OneModel| {
        // What is usual belongs to the levels that it was chosen from.
        let (thinking, usual) = match model.thinking_options {
            Some(own) => (Some(own), None),
            None => (thinking_options.clone(), default_thinking_option.clone()),
        };
        Model {
            default: model
                .is_default
                .or(Some(default_model.as_ref() == Some(&model.id))),
            id: model.id,
            aliases: model.aliases,
            label: model.label,
            description: model.description,
            retired: model.is_selectable == Some(false),
            older: false,
            context_window: model.context_window_max_tokens,
            has_no_thinking: thinking.as_ref().is_some_and(Vec::is_empty),
            thinking: thinking.map(levels).unwrap_or_default(),
            default_thinking: model.default_thinking_option_id.or(usual),
            metadata: model.metadata,
        }
    };
    Catalog {
        models: models.into_iter().map(model).collect(),
        modes: modes.into_iter().map(Into::into).collect(),
        default_mode,
    }
}

impl Provider for OfPlugin {
    fn about(&self) -> About {
        let offer = &self.runtime.offer;
        let usual = || format!("Plugin provider {}", offer.label);
        About {
            label: offer.label.clone(),
            description: offer.description.clone().unwrap_or_else(usual),
            docs: offer.docs_url.clone(),
            icon: self.icon.clone(),
            ..About::default()
        }
    }

    fn catalog<'a>(
        &'a self,
        cwd: &'a str,
    ) -> BoxFuture<'a, Result<Option<Catalog>, ProviderError>> {
        Box::pin(self.ask_catalog(Some(cwd)))
    }

    fn general_catalog<'a>(
        &'a self,
        _home: &'a str,
    ) -> BoxFuture<'a, Result<Option<Catalog>, ProviderError>> {
        Box::pin(self.ask_catalog(None))
    }

    fn catalog_key<'a>(
        &'a self,
        cwd: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, ProviderError>> {
        Box::pin(async move {
            if !self.runtime.offer.has_catalog_cache_key {
                return Ok(None);
            }
            let launch = self.runtime.start.as_ref().map(|start| start.program());
            if let Some(missing) = launch.as_ref().filter(|launch| !launch.resolved) {
                let key = serde_json::json!(["unresolved", missing.program.command]);
                return Ok(Some(key.to_string()));
            }
            let ask = |request_id| ToProvider::CatalogKey {
                request_id,
                provider_id: self.runtime.id.clone(),
                options: Scope::Workspace {
                    cwd: cwd.into(),
                    launch: launch.map(|launch| launch.program),
                },
            };
            let key = self.runtime.way.ask("provider.catalog_key", ask).await;
            read(key.map_err(ProviderError)?).map(Some)
        })
    }

    fn is_slow_to_ask(&self) -> bool {
        self.runtime.offer.catalog_refresh.as_deref() == Some("on_demand")
    }

    fn program(&self) -> Option<PathBuf> {
        self.runtime.start.as_ref()?.find()
    }

    fn is_there(&self) -> BoxFuture<'_, Result<bool, ProviderError>> {
        Box::pin(async { Ok(self.runtime.status().await.is_ok()) })
    }

    fn open(&self, opening: Opening) -> BoxFuture<'_, Result<Opened, ProviderError>> {
        Box::pin(async { self.start(opening).await.map_err(ProviderError) })
    }

    fn takes_tool_servers(&self) -> bool {
        true
    }

    fn takes_wrap(&self) -> bool {
        self.runtime.offer.launch_wrap
    }

    fn takes_instructions(&self) -> bool {
        true
    }

    fn earlier(
        &self,
        search: Search,
    ) -> BoxFuture<'_, Result<Option<Vec<Earlier>>, ProviderError>> {
        Box::pin(async move {
            let runtime = &self.runtime;
            if runtime.connected().is_none() {
                match runtime.status().await {
                    Ok(_) => {}
                    Err(NotAvailable::Broken(why)) => {
                        return Err(ProviderError(why));
                    }
                    Err(_) => return Ok(Some(vec![])),
                }
            }
            let connection = runtime.connection().await.map_err(ProviderError)?;
            if !connection.does(Can::List) {
                return Ok(Some(vec![]));
            }
            let ask = |request_id| Input::Sessions {
                request_id,
                cwd: search.cwd,
                limit: search.limit,
            };
            let Said::Sessions { sessions, .. } =
                connection.ask(ask).await.map_err(ProviderError)?
            else {
                let error = "Provider returned an invalid sessions response";
                return Err(ProviderError(error.into()));
            };
            let sessions = sessions.into_iter().map(|session| Earlier {
                id: session.persistence.id(),
                cwd: session.cwd,
                title: session.title,
                first_prompt: None,
                last_prompt: session.description,
                changed_at: date(session.updated_at.as_deref()),
            });
            Ok(Some(sessions.collect()))
        })
    }

    fn tells_past_when_open(&self) -> bool {
        true
    }

    fn pages(&self) -> Option<Pages> {
        let installing = self.installing()?;
        Some(Pages {
            install: installing.install_url.clone(),
            update: installing.update_url.clone(),
        })
    }

    fn inspect(&self) -> BoxFuture<'_, Result<Installation, ProviderError>> {
        Box::pin(async {
            let has_inspect = self.installing().is_some_and(|it| it.has_inspect);
            if !has_inspect {
                let error = "Provider does not report its installation";
                return Err(ProviderError(error.into()));
            }
            let ask = |request_id, provider_id, request| ToProvider::Inspect {
                request_id,
                provider_id,
                request,
            };
            let answer = self.ask_installed("provider.installation.inspect", None, ask);
            Ok(match read(answer.await?)? {
                Inspected::Installed { version } => Installation::Present { version },
                Inspected::NotInstalled => Installation::Missing,
            })
        })
    }

    fn checker(&self) -> Option<&dyn Checker> {
        let can = self.installing()?.has_check_for_updates;
        can.then_some(self as _)
    }

    fn updater(&self) -> Option<&dyn Updater> {
        self.installing()?.has_update.then_some(self as _)
    }

    fn report(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async {
            let (rows, status) = tokio::join!(self.report_program(), self.runtime.status());
            let mut report = rows;
            match status {
                Ok(None) => {}
                Ok(Some(said)) => {
                    for line in said.lines().map(str::trim).filter(|line| !line.is_empty()) {
                        report.line(line);
                    }
                }
                Err(why) => report.line(&format!("Error: {}", why.text())),
            }
            Some(report.text())
        })
    }

    fn put_away<'a>(
        &'a self,
        session: &'a Session,
        away: bool,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move {
            let done = async {
                let id = &self.runtime.id;
                let persistence = Token::of(id, &session.id, &session.metadata)?;
                let connection = self.runtime.connection().await?;
                if !connection.does(if away { Can::Archive } else { Can::Unarchive }) {
                    return Ok(());
                }
                let ask = |request_id| match away {
                    true => Input::Archive {
                        request_id,
                        persistence,
                    },
                    false => Input::Unarchive {
                        request_id,
                        persistence,
                    },
                };
                connection.ask(ask).await.map(|_| ())
            };
            done.await.map_err(ProviderError)
        })
    }
}

impl OfPlugin {
    async fn report_program(&self) -> Report {
        let mut report = Report::new(&self.runtime.offer.label);
        let Some(start) = &self.runtime.start else {
            return report;
        };
        let launch = start.launch();
        report.search(launch, Some(start.name())).await;
        let found = start.find().map(|path| path.display().to_string());
        report.row("Resolved path", found.as_deref().unwrap_or("not found"));
        if found.is_some() {
            let has_inspect = self.installing().is_some_and(|it| it.has_inspect);
            let version = match has_inspect {
                false => return report,
                true => match self.inspect().await {
                    Ok(Installation::Present { version }) => {
                        version.unwrap_or_else(|| "unknown".into())
                    }
                    Ok(Installation::Missing) => "not installed".into(),
                    Err(error) => format!("error: {error}"),
                },
            };
            report.row("Version", &version);
        }
        report
    }
}

/// When it was, or the beginning of time if nobody can tell.
fn date(text: Option<&str>) -> String {
    let at = text.and_then(|text| text.parse::<jiff::Timestamp>().ok());
    format!("{:.3}", at.unwrap_or(jiff::Timestamp::UNIX_EPOCH))
}

impl Checker for OfPlugin {
    fn check(&self, installed: Option<String>) -> BoxFuture<'_, Result<Check, ProviderError>> {
        Box::pin(async move {
            let ask = |request_id, provider_id, request| ToProvider::CheckUpdates {
                request_id,
                provider_id,
                request,
            };
            let what = "provider.installation.check_updates";
            let answer = self.ask_installed(what, installed, ask).await?;
            Ok(match read(answer)? {
                Checked::Current => Check::Current,
                Checked::Available { versions, message } => Check::Available { versions, message },
                Checked::Unknown { message } => Check::Unknown(message),
            })
        })
    }
}

impl Updater for OfPlugin {
    fn update<'a>(
        &'a self,
        report: Tell<'a>,
        stop: Stop,
    ) -> BoxFuture<'a, Result<program_updates::Outcome, ProviderError>> {
        Box::pin(async move {
            let runtime = &self.runtime;
            let launch = runtime.start.as_ref().map(|start| start.program());
            let ask = |request_id| ToProvider::Update {
                request_id,
                provider_id: runtime.id.clone(),
                request: AskingInstalled {
                    launch,
                    installed_version: None,
                },
            };
            let answer = Calls::update(&runtime.way, ask, report);
            let answer = tokio::select! {
                answer = answer => answer.map_err(ProviderError)?,
                () = stop => return Err(ProviderError("Daemon is shutting down".into())),
            };
            Ok(match read(answer)? {
                Updated::Succeeded { message } => {
                    program_updates::Outcome::Succeeded(message.unwrap_or_default())
                }
                Updated::Failed { message } => program_updates::Outcome::Failed(message),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_model_without_levels_of_its_own_gets_the_general_ones() {
        let choices = json!({
            "models": [
                { "id": "shared", "label": "Shared" },
                { "id": "own", "label": "Own", "thinkingOptions": [{ "id": "light", "label": "Light" }] },
                { "id": "none", "label": "None", "thinkingOptions": [] },
            ],
            "modes": [],
            "thinkingOptions": [{ "id": "deep", "label": "Deep" }],
            "defaultModel": "shared",
            "defaultThinkingOption": "deep",
        });
        let models = offered(serde_json::from_value(choices).unwrap()).models;
        let models = models.iter().map(|model| {
            let levels: Vec<_> = model.thinking.iter().map(|level| &*level.id).collect();
            let default = model.default_thinking.as_deref();
            (levels, default, model.has_no_thinking, model.is_default())
        });
        let expected = [
            (vec!["deep"], Some("deep"), false, true),
            (vec!["light"], None, false, false),
            (vec![], None, true, false),
        ];
        assert_eq!(models.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_conversation_without_a_date_is_the_oldest() {
        assert_eq!(date(None), "1970-01-01T00:00:00.000Z");
        assert_eq!(date(Some("soon")), "1970-01-01T00:00:00.000Z");
        let date = date(Some("2026-04-01T02:00:00+02:00"));
        assert_eq!(date, "2026-04-01T00:00:00.000Z");
    }
}
