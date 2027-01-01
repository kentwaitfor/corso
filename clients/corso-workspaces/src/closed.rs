//! The tabs that the user closed, so that they can come back.
//!
//! Some can't. A terminal has ended, what was in a draft is gone, a web page would load anew, and a new
//! tab holds nothing.

use std::collections::BTreeMap;
use std::sync::Arc;

use corso_client::directory::Agent;

use crate::key::WorkspaceKey;
use crate::paned_tabs::TabPlace;
use crate::side_pane::Wish;
use crate::tabs::Subject;

/// A tab as it was when it closed.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTab {
    pub subject: Subject,
    /// It is of an agent that was archived with it.
    pub is_archived: bool,
    /// The agent before that, if it was known.
    pub was: Option<Arc<Agent>>,
    /// `None` if it had no tab.
    pub(crate) place: Option<TabPlace>,
    /// Where the user went in it last.
    pub(crate) spot: Option<Wish>,
}

impl ClosedTab {
    pub fn agent(&self) -> Option<&str> {
        match &self.subject {
            Subject::Agent(id) => Some(id),
            _ => None,
        }
    }
}

impl Subject {
    /// Whether they show the same. All tabs with all changes do.
    pub(crate) fn is_alike(&self, other: &Self) -> bool {
        self == other || matches!((self, other), (Self::Changes(_), Self::Changes(_)))
    }

    /// Whether its tab shows the same again after it was closed.
    pub(crate) const fn can_come_back(&self) -> bool {
        match self {
            Self::Terminal(_) | Self::Draft(_) | Self::New(_) | Self::Browser(_) => false,
            Self::Agent(_)
            | Self::Subagent(_)
            | Self::File(_)
            | Self::Changes(_)
            | Self::Commit(_)
            | Self::Setup(_)
            | Self::View(_) => true,
        }
    }
}

/// Of each workspace the last ones. The newest comes last.
#[derive(Debug, Default)]
pub struct ClosedTabs(BTreeMap<WorkspaceKey, Vec<ClosedTab>>);

impl ClosedTabs {
    const MOST: usize = 10;

    /// Adds tabs that closed together, from left to right.
    pub fn push(&mut self, workspace: &WorkspaceKey, tabs: impl IntoIterator<Item = ClosedTab>) {
        for tab in tabs {
            self.forget(workspace, &tab.subject);
            let own = self.0.entry(workspace.clone()).or_default();
            own.push(tab);
            if own.len() > Self::MOST {
                own.remove(0);
            }
        }
    }

    /// Takes the one that closed last.
    pub fn pop(&mut self, workspace: &WorkspaceKey) -> Option<ClosedTab> {
        self.0.get_mut(workspace)?.pop()
    }

    pub fn forget(&mut self, workspace: &WorkspaceKey, subject: &Subject) {
        if let Some(own) = self.0.get_mut(workspace) {
            own.retain(|tab| !tab.subject.is_alike(subject));
        }
    }

    pub fn has_any(&self, workspace: &WorkspaceKey) -> bool {
        self.0.get(workspace).is_some_and(|own| !own.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::HostId;

    fn tab(agent: &str) -> ClosedTab {
        ClosedTab {
            subject: Subject::Agent(agent.into()),
            is_archived: true,
            was: None,
            place: None,
            spot: None,
        }
    }

    #[test]
    fn the_last_ones_come_back_one_by_one() {
        let key = |id: &str| WorkspaceKey {
            host: HostId("host".into()),
            id: id.into(),
        };
        let (here, there) = (key("here"), key("there"));
        let mut closed = ClosedTabs::default();
        let all: Vec<_> = (0..12).map(|at| at.to_string()).collect();
        closed.push(&here, all.iter().map(|id| tab(id)));
        closed.push(&here, [tab("5")]);
        closed.forget(&here, &Subject::Agent("11".into()));
        assert!(closed.has_any(&here) && !closed.has_any(&there));
        assert_eq!(closed.pop(&there), None);
        let mut back = String::new();
        while let Some(tab) = closed.pop(&here) {
            back += &format!("{} ", tab.agent().unwrap());
        }
        assert_eq!(back, "5 10 9 8 7 6 4 3 2 ");
        assert!(!closed.has_any(&here));
    }
}
