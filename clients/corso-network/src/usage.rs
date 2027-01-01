//! What a daemon tells of the usage of accounts.

use corso_client::Failure;
use corso_client::hello::ServerInfo;
use corso_protocol::{
    ProviderUsageListRequestMessage, SessionEventSubscription, SessionEventsSetSubscriptionRequest,
    SessionOutboundMessage, UsageListReportsRequestMessage,
};
use corso_usage::list::{Wanted, Which};
use corso_usage::{Report, ReportId};

use crate::client::{Client, Event, News, Subscription, new_id};
use crate::prompts::refused;

/// Whether a daemon can tell of usage.
pub fn tells_of_usage(server: &ServerInfo) -> bool {
    server.can("usageSources") || server.can("providerUsageList")
}

/// The reports that a daemon tells by itself.
pub struct UsageNews(Subscription<SessionEventsSetSubscriptionRequest>);

impl UsageNews {
    /// Waits for the next one. `None` if the client is closed or the daemon doesn't tell.
    pub async fn next(&mut self) -> Option<Report> {
        loop {
            if let Event::Update(message) = self.0.next().await?.ok()?
                && let SessionOutboundMessage::Status(status) = &*message
                && let Some(report) = Report::changed(&status.payload)
            {
                return Some(report);
            }
        }
    }
}

impl Client {
    /// Asks for reports. `told` hears each of them as soon as it is there, because some sources take
    /// longer than others.
    pub async fn list_usage(
        &self,
        wanted: Wanted,
        mut told: impl FnMut(Report),
    ) -> Result<Vec<Report>, Failure> {
        let server = self.status().server;
        let server = server.filter(|server| tells_of_usage(server));
        let Some(server) = server else {
            return Err(Failure::NotAsked("Update the host to see usage.".into()));
        };
        if !server.can("usageSources") {
            return match wanted.which {
                Which::All => self.usage_of_providers(None).await,
                Which::One(id) => self.usage_of_providers(Some(id)).await,
                // It does not know that.
                Which::OfAgent(_) => Ok(vec![]),
            };
        }
        let (agent_id, report_ids) = match wanted.which {
            Which::All => (None, None),
            Which::One(id) => (None, Some(vec![id.0])),
            Which::OfAgent(agent) => (Some(agent), None),
        };
        let asked = UsageListReportsRequestMessage {
            r#type: Default::default(),
            agent_id,
            request_id: new_id(),
            report_ids,
            force_refresh: Some(wanted.is_forced),
        };
        let id = asked.request_id.clone();
        let mut reports = vec![];
        let mut take = |news: News| {
            if let News::Message(message) = news
                && let SessionOutboundMessage::UsageListReportsUpdate(update) = &*message
                && update.payload.request_id == id
            {
                let report = Report::from(update.payload.report.clone());
                reports.push(report.clone());
                told(report);
            }
        };
        let mut news = self.follow();
        let mut answer = Box::pin(self.ask(asked));
        let answer = loop {
            tokio::select! {
                biased;
                Some(news) = news.recv() => take(news),
                answer = &mut answer => break answer?,
            }
        };
        // Those that came just before the answer.
        while let Ok(news) = news.try_recv() {
            take(news);
        }
        match answer.payload.error.clone() {
            Some(error) => Err(refused::<UsageListReportsRequestMessage>(error)),
            None => Ok(reports),
        }
    }

    /// From a daemon before 0.11, which can't look again before its time.
    async fn usage_of_providers(&self, only: Option<ReportId>) -> Result<Vec<Report>, Failure> {
        let asked = ProviderUsageListRequestMessage {
            r#type: Default::default(),
            request_id: String::new(),
        };
        let answer = self.ask(asked).await?;
        let said = answer.payload.clone();
        let is_wanted = |id: &String| only.as_ref().is_none_or(|only| only.0 == *id);
        let providers = said.providers.into_iter();
        Ok(providers
            .filter(|own| is_wanted(&own.provider_id))
            .map(|own| Report::of_provider(own, &said.fetched_at))
            .collect())
    }

    /// The reports that the daemon tells by itself, over all connections to come. An older daemon
    /// refuses that, so ask only one that can `usageReportUpdates`.
    pub fn usage_news(&self) -> UsageNews {
        UsageNews(self.subscribe(SessionEventsSetSubscriptionRequest {
            r#type: Default::default(),
            request_id: String::new(),
            events: vec![SessionEventSubscription::StatusUsageReportChanged],
            notifications: None,
        }))
    }
}
