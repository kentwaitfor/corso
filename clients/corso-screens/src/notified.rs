//! What notices need of the screens: what the person has before them, and a way to what a clicked one
//! is about.

use corso_workspaces::{AgentKey, HostId, Subject, WorkspaceKey};
use gpui::{Context, Window};

use crate::screens::Screens;

impl Screens {
    /// The agent whose chat is in front.
    pub fn agent_in_front(&self) -> Option<AgentKey> {
        self.in_front()?.agent()
    }

    /// Goes to an agent, wherever it works. If the list does not have it, its daemon is asked.
    pub fn open_notified_agent(
        &mut self,
        agent: AgentKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_agent(agent, window, cx);
    }

    /// Goes to a workspace, and to one of its terminals if there is one to go to.
    pub fn open_notified_workspace(
        &mut self,
        workspace: WorkspaceKey,
        terminal: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hosts.at(&workspace.host).is_none() {
            return self.go_to_first_host(window, cx);
        }
        self.visit(workspace, window, cx);
        if let Some(id) = terminal
            && let Some(tabs) = self.open_tabs()
        {
            tabs.go_to(Subject::Terminal(id.into()));
        }
        self.show(window, cx);
    }

    /// Goes to what was open last on a host.
    pub fn open_notified_host(
        &mut self,
        host: &HostId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hosts.at(host).is_some() {
            self.go_to_last(Some(host), window, cx);
        } else {
            self.go_to_first_host(window, cx);
        }
    }
}
