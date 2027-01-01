//! The daemon that the page for a new workspace is for.

use corso_hosts::{Connection, Route, place};
use corso_ui::icon::Icon;
use corso_workspaces::new_workspace::{
    Candidate, Candidates, HostChoice, Reach as Reached, Standing, Usual, Wish,
};
use corso_workspaces::{Host, HostId, ProjectKey};
use corso_workspaces_view::new_workspace::{Daemon as Machine, Link, Way};

use crate::daemon::Told;
use crate::screens::Screens;
use crate::unreachable::Reach;

/// With what the user comes to the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Start {
    /// `None` leaves it to the page.
    pub(crate) host: Option<HostId>,
    pub(crate) wish: Wish,
}

impl Start {
    pub(crate) fn at(host: HostId) -> Self {
        Self {
            host: Some(host),
            wish: Wish::default(),
        }
    }

    pub(crate) fn in_project(host: HostId, project: Option<Candidate>) -> Self {
        Self {
            host: Some(host),
            wish: Wish {
                project,
                no_project: false,
            },
        }
    }

    pub(crate) fn without_project(host: HostId) -> Self {
        Self {
            host: Some(host),
            wish: Wish {
                project: None,
                no_project: true,
            },
        }
    }
}

/// The daemon and its machine, for the lists of them.
pub(crate) fn machine_of(host: &HostId, told: &Told) -> Machine {
    let machine = &told.machine;
    let label = Some(&machine.label).filter(|label| !label.is_empty());
    Machine {
        id: host.0.clone(),
        label: label.unwrap_or(&host.0).clone().into(),
        icon: machine.icon.unwrap_or(Icon::Server),
        link: link_of(told),
        way: machine
            .connection
            .as_ref()
            .map(|connection| way(connection, machine.is_near)),
        note: match (&told.reach, link_of(told)) {
            (_, Link::Online) => machine.latency.clone().map(Into::into),
            (Reach::Refused(refusal), _) => Some(refusal.in_short.into()),
            _ => None,
        },
    }
}

/// Plain "Local" says it all.
fn way(connection: &Connection, is_near: bool) -> Way {
    let route = Route::of(connection, is_near);
    let icon = match route {
        Route::Loopback | Route::Socket => Icon::Monitor,
        // Paseo has Tailscale's own sign here.
        Route::Direct | Route::Tailscale => Icon::Network,
        Route::Relay => Icon::Globe,
        Route::Ssh => Icon::Terminal,
    };
    let is_local = matches!(route, Route::Loopback | Route::Socket);
    Way {
        icon,
        label: if is_local { "Local" } else { route.title() }.into(),
        address: (!is_local).then(|| place(connection).into()),
    }
}

pub(crate) fn link_of(told: &Told) -> Link {
    match &told.reach {
        _ if told.is_connected => Link::Online,
        // It is about to say who it is.
        Reach::Connecting | Reach::Online => Link::Connecting,
        Reach::Offline | Reach::Failed(_) | Reach::Refused(_) => Link::Offline,
    }
}

impl Screens {
    /// All daemons, as the lists and the page for a new workspace need them.
    fn with_hosts<T>(&self, look: impl FnOnce(&[Host<'_>]) -> T) -> T {
        let going = self.all_going();
        look(&self.told_hosts(&going))
    }

    /// The projects of a daemon, with the names that all daemons agree on.
    pub(crate) fn candidates_of(&self, host: &HostId) -> Candidates {
        self.with_hosts(|hosts| Candidates::among(hosts, host))
    }

    pub(crate) fn candidate(&self, host: &HostId, id: &str) -> Option<Candidate> {
        let Candidates { all, others } = self.candidates_of(host);
        let mut own = all.into_iter().chain(others);
        own.find(|project| project.id == id)
    }

    /// The project of the workspace that was open last.
    fn last_project(&self) -> Option<Candidate> {
        let last = self.last.as_ref()?;
        let id = self.hosts.workspace(last)?.project_id.as_deref()?;
        self.candidate(&last.host, id)
    }

    /// The daemon that the page is for can become another one, until the user picks one.
    pub(crate) fn follow_page_host(&mut self) {
        let last = self.last.as_ref();
        let last = last.and_then(|last| Some((&last.host, self.hosts.workspace(last)?)));
        let mut own = std::mem::take(&mut self.page_host);
        self.with_hosts(|hosts| {
            let all = hosts.iter().map(|host| {
                let reach = match link_of(self.hosts.told(host.id)) {
                    Link::Online => Reached::Online,
                    Link::Connecting => Reached::Unknown,
                    Link::Offline => Reached::Away,
                };
                let last = last.filter(|(id, _)| *id == host.id);
                Standing::of(host, reach, last.map(|(_, said)| said))
            });
            own.follow(&all.collect::<Vec<_>>());
        });
        self.page_host = own;
    }

    /// Which project the workspace usually gets, for `look`.
    pub(crate) fn with_usual<T>(&self, start: &Start, look: impl FnOnce(Usual<'_>) -> T) -> T {
        let wanted = start.host.as_ref().zip(start.wish.project.as_ref());
        let wanted = wanted.and_then(|(host, project)| self.candidate(host, &project.id));
        let last = self.last_project();
        look(Usual {
            wanted: wanted.as_ref(),
            last: last.as_ref(),
        })
    }

    pub(crate) fn begin_page_host(&mut self, start: &Start) {
        self.page_host = HostChoice::new(start.host.clone());
        self.follow_page_host();
    }

    /// Where the app starts if no workspace was open.
    pub(crate) fn first_page(&self) -> Start {
        let online = |host: &&HostId| self.hosts.told(host).is_connected;
        let host = self.hosts.ids().find(online);
        let host = host.or_else(|| self.hosts.ids().next());
        host.cloned().map(Start::at).unwrap_or_default()
    }

    /// For the button of a project in the list. That can be on several daemons: the one of the open
    /// workspace comes first, or else the first that can have one more workspace of it.
    pub(crate) fn start_in_project(&self, project: &ProjectKey) -> Start {
        let able = self.hosts.ids().filter_map(|host| {
            let mut all = self.candidates_of(host).all.into_iter();
            Some((host, all.find(|own| own.key == *project)?))
        });
        let able: Vec<_> = able.collect();
        let open = self.selected.as_ref().map(|key| &key.host);
        let is_open = |host: &HostId| Some(host) == open && self.hosts.told(host).is_connected;
        let own = able.iter().find(|(host, _)| is_open(host));
        let own = own.or(able.first()).cloned();
        own.map_or_else(Start::default, |(host, project)| {
            Start::in_project(host.clone(), Some(project))
        })
    }

    /// For the button of the workspaces without a project. Not every daemon can make one: those that
    /// are there come first, and among them the one of the open workspace, and then those that have
    /// some already.
    pub(crate) fn start_without_project(&self) -> Start {
        let told = |host: &HostId| self.hosts.told(host);
        let is_loose = |host: &&HostId| {
            let mut all = told(host).directory.workspaces.iter();
            all.any(|own| own.project_id.is_none())
        };
        let makes = |host: &&HostId| told(host).adds_loose_workspaces;
        let open = self.selected.as_ref().map(|key| &key.host);
        let with_some = || self.hosts.ids().filter(is_loose);
        let mut all = open.into_iter().chain(with_some()).chain(self.hosts.ids());
        let there = all.find(|host| makes(host) && told(host).is_connected);
        let host = there.or_else(|| with_some().find(makes));
        host.cloned().map_or_else(
            || Start {
                host: None,
                wish: Wish {
                    project: None,
                    no_project: true,
                },
            },
            Start::without_project,
        )
    }

    /// All of them, that of this machine first.
    pub(crate) fn machines(&self) -> Vec<Machine> {
        let all = self.hosts.nearest_first().into_iter();
        all.map(|(host, own)| machine_of(host, &own.told)).collect()
    }
}

#[cfg(test)]
mod tests {
    use corso_hosts::Refusal;

    use super::*;

    fn shown(at: &str, change: impl FnOnce(&mut Told)) -> (String, Option<String>, Option<String>) {
        let mut told = Told {
            is_connected: true,
            ..Told::default()
        };
        told.machine.connection = Connection::from_listen(at);
        told.machine.latency = Some("12ms".into());
        change(&mut told);
        let shown = machine_of(&HostId("one".into()), &told);
        let way = shown.way.expect("it is reached somehow");
        let text = |text: gpui::SharedString| text.to_string();
        (
            way.label.into(),
            way.address.map(text),
            shown.note.map(text),
        )
    }

    #[test]
    fn a_host_says_how_it_is_reached_and_how_fast() {
        let own = |label: &str, address: Option<&str>, note: Option<&str>| {
            (label.into(), address.map(Into::into), note.map(Into::into))
        };
        let near = |told: &mut Told| told.machine.is_near = true;
        let fast = Some("12ms");
        let at = "127.0.0.1:7000";
        assert_eq!(shown(at, near), own("Local", None, fast));
        assert_eq!(
            shown(at, |_| {}),
            own("Direct", Some("localhost:7000"), fast)
        );
        let at = "100.100.1.2:7000";
        assert_eq!(shown(at, |_| {}), own("Tailscale", Some(at), fast));

        let away = |told: &mut Told| {
            told.is_connected = false;
            told.reach = Reach::Offline;
        };
        assert_eq!(shown(at, away).2, None);
        let refusal = Refusal::new("incorrect_password", &[], None, "one");
        let in_short = refusal.in_short;
        let refused = |told: &mut Told| {
            told.is_connected = false;
            told.reach = Reach::Refused(refusal);
        };
        assert_eq!(shown(at, refused).2.as_deref(), Some(in_short));
    }
}
