//! Asks a daemon about the programs of its providers, and lets it update them.

use corso_network::{Client, Event};
use corso_protocol::{
    ProviderInstallationCheckUpdatesRequestMessage, ProviderInstallationInspectRequestMessage,
    ProviderInstallationInspection as Inspection, ProviderInstallationUpdate as WireUpdate,
    ProviderInstallationUpdateCheck as Check, ProviderInstallationUpdateOperation as Operation,
    ProviderInstallationUpdateOutput as Output, ProviderInstallationUpdateRequestMessage,
    ProviderInstallationUpdateSubscribeRequestMessage, SessionOutboundMessage,
};
use corso_settings::installation::{Found, Installation, Newer, News, Stage, Update};
use corso_settings_view::Hear;
use gpui::{App, Task};

use crate::daemon::why;

/// An answer can have both, and the error counts.
fn or_error<T>(told: Option<T>, error: Option<String>) -> Result<Option<T>, String> {
    match error.filter(|error| !error.is_empty()) {
        Some(error) => Err(error),
        None => Ok(told),
    }
}

pub(crate) fn installation(
    client: Client,
    provider: &str,
    again: bool,
    cx: &App,
) -> Task<Result<Option<Installation>, String>> {
    let asked = ProviderInstallationInspectRequestMessage {
        r#type: Default::default(),
        provider: provider.to_owned(),
        refresh: Some(again),
        request_id: String::new(),
    };
    cx.spawn(async move |_| {
        let told = client.ask(asked).await.map_err(why)?.payload.clone();
        let told = or_error(told.installation, told.error)?;
        Ok(told.map(|told| Installation {
            found: told.inspection.map(|found| match found {
                Inspection::Installed(found) => Found::Installed(found.version),
                Inspection::NotInstalled(_) => Found::NotInstalled,
                Inspection::Error(failed) => Found::Failed(failed.message),
            }),
            install_page: told.install_url,
            update_page: told.update_url,
            can_update: told.can_update == Some(true),
        }))
    })
}

pub(crate) fn newer(
    client: Client,
    provider: &str,
    again: bool,
    cx: &App,
) -> Task<Result<Option<Newer>, String>> {
    let asked = ProviderInstallationCheckUpdatesRequestMessage {
        r#type: Default::default(),
        provider: provider.to_owned(),
        refresh: Some(again),
        request_id: String::new(),
    };
    cx.spawn(async move |_| {
        let told = client.ask(asked).await.map_err(why)?.payload.clone();
        let told = or_error(told.update_check, told.error)?;
        Ok(told.map(|told| match told {
            Check::Current(_) => Newer::No,
            Check::Available(told) => Newer::yes(told.versions.unwrap_or_default(), told.message),
            Check::Unknown(told) => Newer::Unknown(told.message),
            Check::Error(told) => Newer::Unknown(Some(told.message)),
        }))
    })
}

pub(crate) fn start_update(
    client: Client,
    provider: &str,
    cx: &App,
) -> Task<Result<Option<Update>, String>> {
    let asked = ProviderInstallationUpdateRequestMessage {
        r#type: Default::default(),
        provider: provider.to_owned(),
        request_id: String::new(),
    };
    cx.spawn(async move |_| {
        let told = client.ask(asked).await.map_err(why)?.payload.clone();
        Ok(or_error(told.update, told.error)?.map(|told| update(&told)))
    })
}

/// Tells of the updates of a provider, over all connections to come.
pub(crate) fn follow(client: &Client, provider: &str, hear: Hear, cx: &App) -> Task<()> {
    let mut told = client.subscribe(ProviderInstallationUpdateSubscribeRequestMessage {
        r#type: Default::default(),
        provider: provider.to_owned(),
        request_id: String::new(),
    });
    let provider = provider.to_owned();
    cx.spawn(async move |cx| {
        while let Some(event) = told.next().await {
            let news = match event {
                Ok(Event::Snapshot(now)) => {
                    Some(News::Now(now.payload.update.as_ref().map(update)))
                }
                Ok(Event::Update(message)) => news(&message, &provider),
                Ok(Event::Bytes(_)) => None,
                Err(failure) => {
                    crate::say(&format!(
                        "The updates of a provider are not to see: {}",
                        why(failure)
                    ));
                    return;
                }
            };
            if let Some(news) = news {
                cx.update(|cx| hear(news, cx));
            }
        }
    })
}

fn news(message: &SessionOutboundMessage, provider: &str) -> Option<News> {
    match message {
        SessionOutboundMessage::ProviderInstallationUpdateProgress(more) => {
            let more = &more.payload;
            let news = || News::More(of(&more.operation, &more.output, false));
            (more.provider == provider).then(news)
        }
        SessionOutboundMessage::ProviderInstallationUpdateCleared(gone) => {
            let gone = &gone.payload;
            (gone.provider == provider).then(|| News::Gone(gone.operation_id.clone()))
        }
        _ => None,
    }
}

fn update(told: &WireUpdate) -> Update {
    of(&told.operation, &told.output, told.truncated == Some(true))
}

fn of(operation: &Operation, output: &[Output], is_cut: bool) -> Update {
    let (id, stage) = match operation {
        Operation::Running(own) => (&own.id, Stage::Running),
        Operation::Succeeded(own) => (&own.id, Stage::Done(own.message.clone())),
        Operation::Failed(own) => (&own.id, Stage::Failed(own.message.clone())),
    };
    let output = output.iter().map(|piece| piece.text.clone());
    Update::new(id.clone(), stage, output.collect(), is_cut)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn message(told: Value) -> SessionOutboundMessage {
        serde_json::from_value(told).expect("a message")
    }

    #[test]
    fn progress_and_an_end_are_news_of_one_provider() {
        let more = message(json!({
            "type": "provider.installation.update.progress",
            "payload": {
                "provider": "one",
                "operation": { "status": "running", "id": "u", "startedAt": "2026-01-01T00:00:00Z" },
                "output": [{ "type": "stdout", "text": "a" }, { "type": "stderr", "text": "b" }]
            }
        }));
        let output = vec!["a".into(), "b".into()];
        let update = Update::new("u".into(), Stage::Running, output, false);
        assert_eq!(news(&more, "one"), Some(News::More(update)));
        assert_eq!(news(&more, "two"), None);
        let gone = message(json!({
            "type": "provider.installation.update.cleared",
            "payload": { "provider": "one", "operationId": "u" }
        }));
        assert_eq!(news(&gone, "one"), Some(News::Gone("u".into())));
        assert_eq!(news(&gone, "two"), None);
    }

    #[test]
    fn an_error_counts_more_than_an_answer() {
        assert_eq!(or_error(Some(1), Some("No".into())), Err("No".into()));
        assert_eq!(or_error(Some(1), Some(String::new())), Ok(Some(1)));
        assert_eq!(or_error::<u8>(None, None), Ok(None));
    }
}
