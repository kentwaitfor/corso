//! What the page for a new workspace gets from the daemon.

use corso_client::Failure;
use corso_client::checkouts::Git;
use corso_client::checkouts::branches::BranchDetail;
use corso_client::creation::NewWorkspace;
use corso_client::references::{Found, readable};
use corso_hosts::{Connection, Host, place};
use corso_network::Client;
use corso_protocol::{CheckoutWorktree, CreationSnapshotWorkspace};
use corso_screens::{Answer, Hear, Machine, Workspaces};
use corso_settings_view::icon_of;
use gpui::{App, Task};

use crate::daemon::{Shared, machine};

impl Workspaces for Shared {
    fn make_workspace(
        &self,
        mut new: NewWorkspace,
        mut ready: Hear<CreationSnapshotWorkspace>,
        cx: &mut App,
    ) -> Task<Result<Option<String>, Failure>> {
        let client = self.client.clone();
        if let Some(agent) = &mut new.agent {
            let server = client.status().server;
            let attachments = std::mem::take(&mut agent.prompt.attachments).into_iter();
            let attachments = attachments.map(|one| readable(one, server.as_deref()));
            agent.prompt.attachments = attachments.collect();
        }
        cx.spawn(async move |cx| {
            let ready = |workspace: &CreationSnapshotWorkspace| {
                cx.update(|cx| ready(workspace.clone(), cx));
            };
            let made = client.create_workspace(new, ready).await?;
            Ok(made.agent.map(|agent| agent.id))
        })
    }

    fn follow_git(&self, folder: &str, mut hear: Hear<Option<Git>>, cx: &mut App) -> Task<()> {
        let mut status = self.client.checkout(folder).status();
        cx.spawn(async move |cx| {
            let mut next = Some(status.shown());
            while let Some(shown) = next {
                if let Some(status) = shown.value {
                    cx.update(|cx| hear(status.git.clone(), cx));
                }
                next = status.changed().await;
            }
        })
    }

    fn list_branches(&self, folder: &str, text: &str) -> Answer<Vec<BranchDetail>> {
        let (checkout, text) = (self.client.checkout(folder), text.to_owned());
        Box::pin(async move { checkout.branch_details(&text).await })
    }

    fn search_changes(&self, folder: &str, text: &str) -> Answer<Vec<Found>> {
        let client = self.client.clone();
        let (folder, text) = (folder.to_owned(), text.to_owned());
        Box::pin(async move { client.search_changes(&folder, &text).await })
    }

    fn list_worktrees(&self, folder: &str) -> Answer<Vec<CheckoutWorktree>> {
        let checkout = self.client.checkout(folder);
        Box::pin(async move { checkout.worktrees().await })
    }
}

/// How the user tells this daemon from others. `host` is what the app keeps of it.
pub(crate) fn describe(client: &Client, host: Option<&Host>, connection: &Connection) -> Machine {
    let status = client.status();
    let hostname = status
        .server
        .as_deref()
        .and_then(|server| server.hostname.as_deref());
    let look = host.map(Host::appearance).cloned().unwrap_or_default();
    Machine {
        label: host
            .map(Host::label)
            .or(hostname)
            .unwrap_or_default()
            .to_owned(),
        icon: Some(icon_of(look.machine_or(machine(&status)))),
        address: Some(place(connection)),
    }
}
