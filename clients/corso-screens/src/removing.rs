//! Removing a project, after the user agreed to what goes with it.

use std::collections::BTreeMap;

use corso_client::Failure;
use corso_client::workspaces::Removed;
use corso_protocol::WorkspaceArchiveWarning as Loss;
use corso_ui::question::{self, Question};
use corso_ui::toast::{self, Toast};
use corso_workspaces::{
    Impact, ProjectHome, REMOVE_TITLE, WorkspaceLoss, active_workspaces, question_before_removing,
};
use gpui::{App, AsyncWindowContext, Context, Task, WeakEntity, Window};

use crate::daemon::Answer;
use crate::screens::Screens;

const DISCONNECTED: &str = "Host is not connected";
const FAILED: &str = "Failed to remove some workspaces";

/// What a daemon does to remove projects.
pub trait RemovesProjects {
    /// Archives its workspaces and forgets it. Without `force` the daemon does nothing if something
    /// would be lost.
    fn remove_project(&self, project: &str, force: bool) -> Answer<Removed>;
}

/// What came of [`Screens::remove_project`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// The project is gone.
    Removed,
    /// The user does not want it.
    Canceled,
    /// The user has read why.
    Failed,
    /// It is being removed already, or the user is just asked about it.
    Busy,
}

/// The projects that are being removed. True while the daemon works on it, false while the user is
/// asked.
pub(crate) type Removals = BTreeMap<ProjectHome, bool>;

/// Why it ends early.
enum Stop {
    /// Also if the window is gone.
    Canceled,
    Failed(String),
}

impl From<Failure> for Stop {
    fn from(why: Failure) -> Self {
        let text = why.to_string();
        Self::Failed(match text.trim().is_empty() {
            true => FAILED.into(),
            false => text,
        })
    }
}

/// By the workspaces.
type Blocked = Vec<(String, Vec<Loss>)>;

/// The project at one of its daemons, and whether its work that is not saved may be lost. An older
/// daemon isn't told.
type Target = (ProjectHome, bool);

impl Screens {
    /// Removes a project from all these daemons: looks for work that is not saved, asks the user, and
    /// asks again if a daemon finds more. The user reads what goes wrong. `name` is for the question.
    /// `then` hears how it ended, unless the window is gone.
    pub fn remove_project(
        &mut self,
        homes: &[ProjectHome],
        name: &str,
        then: impl FnOnce(Removal, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remove_project_in_steps(homes, name, |_, _| {}, then, window, cx);
    }

    /// `tell` hears true when the daemons begin to work, and false when they wait for the user.
    pub fn remove_project_in_steps(
        &mut self,
        homes: &[ProjectHome],
        name: &str,
        tell: impl Fn(bool, &mut App) + 'static,
        then: impl FnOnce(Removal, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if homes.iter().any(|home| self.removals.contains_key(home)) {
            window.defer(cx, move |window, cx| then(Removal::Busy, window, cx));
            return;
        }
        for home in homes {
            self.removals.insert(home.clone(), false);
        }
        let (homes, name) = (homes.to_vec(), name.to_owned());
        cx.spawn_in(window, async move |screens, cx| {
            let flow = Flow {
                screens,
                homes,
                name,
                tell: Box::new(tell),
            };
            let done = flow.run(cx).await;
            let _ = flow.screens.update_in(cx, |screens, window, cx| {
                for home in &flow.homes {
                    screens.removals.remove(home);
                }
                screens.show(window, cx);
            });
            let removal = match done {
                Ok(()) => Removal::Removed,
                Err(Stop::Canceled) => Removal::Canceled,
                Err(Stop::Failed(why)) => {
                    cx.update(|_, cx| toast::show(Toast::error(why), cx)).ok();
                    Removal::Failed
                }
            };
            let _ = cx.update(|window, cx| then(removal, window, cx));
        })
        .detach();
    }

    fn ask_to_remove<'a>(
        &self,
        homes: impl Iterator<Item = &'a ProjectHome>,
        name: &str,
        losses: Option<&[WorkspaceLoss]>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<bool> {
        let impacts = homes.map(|home| {
            let directory = &self.hosts.told(&home.host).directory;
            Impact::of(&home.id, &directory.workspaces, directory.agents.iter())
        });
        let text = question_before_removing(name, impacts.sum(), losses);
        question::ask(Question::new(REMOVE_TITLE, text, "Remove"), window, cx)
    }

    /// What to ask a daemon about what would be lost. `None` if there is nothing to ask.
    fn inspect_before_removing(&self, home: &ProjectHome) -> Result<Option<Inspection>, Stop> {
        let told = self.hosts.told(&home.host);
        let own = active_workspaces(&home.id, &told.directory.workspaces);
        let own = own.map(|(id, name)| (id.to_owned(), name.to_owned()));
        let own: Vec<_> = own.collect();
        if !told.workspaces.tells_losses || own.is_empty() {
            return Ok(None);
        }
        let daemon = self.hosts.daemon(&home.host);
        let daemon = daemon.filter(|_| told.is_connected);
        let daemon = daemon.ok_or_else(|| Stop::Failed(DISCONNECTED.into()))?;
        let answer = daemon.inspect_archive(own.iter().map(|(id, _)| id.clone()).collect());
        Ok(Some((own, answer)))
    }

    /// Nothing is removed anywhere if one of the daemons can't do it.
    fn start_to_remove(&self, targets: &[Target]) -> Result<Vec<Answer<Removed>>, Stop> {
        let all = targets.iter();
        let mut told = all.clone().map(|(home, _)| self.hosts.told(&home.host));
        // As in Paseo, the user hears this only now.
        if told.any(|told| !told.workspaces.removes_projects) {
            let why = "Update the host to remove projects.";
            return Err(Stop::Failed(why.into()));
        }
        let daemons = all.map(|(home, force)| {
            let is_connected = self.hosts.told(&home.host).is_connected;
            let daemon = self.hosts.daemon(&home.host).filter(|_| is_connected)?;
            Some((daemon, &*home.id, *force))
        });
        let daemons: Option<Vec<_>> = daemons.collect();
        let daemons = daemons.ok_or_else(|| Stop::Failed(DISCONNECTED.into()))?;
        let daemons = daemons.into_iter();
        let answers = daemons.map(|(daemon, id, force)| daemon.remove_project(id, force));
        Ok(answers.collect())
    }
}

/// The ids and names of workspaces, and what a daemon says about them.
type Inspection = (Vec<(String, String)>, Answer<BTreeMap<String, Vec<Loss>>>);

/// Hears whether the daemons work on it.
type Tell = Box<dyn Fn(bool, &mut App)>;

struct Flow {
    screens: WeakEntity<Screens>,
    homes: Vec<ProjectHome>,
    name: String,
    tell: Tell,
}

impl Flow {
    async fn run(&self, cx: &mut AsyncWindowContext) -> Result<(), Stop> {
        let (targets, losses) = self.find_losses(cx).await?;
        self.ask(&targets, losses.as_deref(), cx).await?;
        let blocked = self.remove(&targets, cx).await?;
        if blocked.is_empty() {
            return Ok(());
        }
        // Something changed since the daemons looked.
        let losses = self.with(cx, |screens, _, _| {
            let losses = blocked.iter().flat_map(|(home, blocked)| {
                let all = &screens.hosts.told(&home.host).directory.workspaces;
                blocked.iter().filter_map(|(id, warnings)| {
                    let name = all.get(id).map_or(&**id, |own| &*own.name);
                    WorkspaceLoss::new(name, warnings)
                })
            });
            losses.collect::<Vec<_>>()
        })?;
        let targets: Vec<_> = blocked.into_iter().map(|(home, _)| (home, true)).collect();
        self.ask(&targets, Some(&losses), cx).await?;
        match self.remove(&targets, cx).await?.is_empty() {
            true => Ok(()),
            false => Err(Stop::Failed(FAILED.into())),
        }
    }

    fn with<T>(
        &self,
        cx: &mut AsyncWindowContext,
        act: impl FnOnce(&mut Screens, &mut Window, &mut Context<Screens>) -> T,
    ) -> Result<T, Stop> {
        let done = self.screens.update_in(cx, act);
        done.map_err(|_| Stop::Canceled)
    }

    fn work(&self, is_working: bool, cx: &mut AsyncWindowContext) -> Result<(), Stop> {
        self.with(cx, |screens, window, cx| {
            for home in &self.homes {
                screens.removals.insert(home.clone(), is_working);
            }
            screens.show(window, cx);
            (self.tell)(is_working, cx);
        })
    }

    /// No losses if all daemons are too old to look for them.
    async fn find_losses(
        &self,
        cx: &mut AsyncWindowContext,
    ) -> Result<(Vec<Target>, Option<Vec<WorkspaceLoss>>), Stop> {
        let (tells, inspections) = self.with(cx, |screens, _, _| {
            let mut homes = self.homes.iter();
            let tells = |home: &ProjectHome| screens.hosts.told(&home.host).workspaces.tells_losses;
            let inspections = homes
                .clone()
                .map(|home| screens.inspect_before_removing(home));
            let inspections: Result<Vec<_>, _> = inspections.collect();
            (homes.any(tells), inspections)
        })?;
        let inspections = inspections?;
        if inspections.iter().any(Option::is_some) {
            self.work(true, cx)?;
        }
        let inspections = inspections.into_iter().map(|own| {
            own.map(|(workspaces, answer)| (workspaces, cx.spawn(async move |_| answer.await)))
        });
        let inspections: Vec<_> = inspections.collect();
        let (mut targets, mut losses) = (vec![], vec![]);
        for (home, inspection) in self.homes.iter().zip(inspections) {
            let before = losses.len();
            if let Some((workspaces, found)) = inspection {
                let found = found.await?;
                losses.extend(
                    (workspaces.iter())
                        .filter_map(|(id, name)| WorkspaceLoss::new(name, found.get(id)?)),
                );
            }
            targets.push((home.clone(), losses.len() > before));
        }
        Ok((targets, tells.then_some(losses)))
    }

    async fn ask(
        &self,
        targets: &[Target],
        losses: Option<&[WorkspaceLoss]>,
        cx: &mut AsyncWindowContext,
    ) -> Result<(), Stop> {
        self.work(false, cx)?;
        let agreed = self.with(cx, |screens, window, cx| {
            let homes = targets.iter().map(|(home, _)| home);
            screens.ask_to_remove(homes, &self.name, losses, window, cx)
        })?;
        match agreed.await {
            true => Ok(()),
            false => Err(Stop::Canceled),
        }
    }

    /// Returns what the daemons did not remove, because something would be lost.
    async fn remove(
        &self,
        targets: &[Target],
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<(ProjectHome, Blocked)>, Stop> {
        let answers = self.with(cx, |screens, _, _| screens.start_to_remove(targets))??;
        self.work(true, cx)?;
        let answers = answers.into_iter();
        let answers = answers.map(|answer| cx.spawn(async move |_| answer.await));
        let answers: Vec<_> = answers.collect();
        let (mut blocked, mut failed) = (vec![], None);
        for ((home, _), answer) in targets.iter().zip(answers) {
            match answer.await {
                Ok(Removed::Done) => {}
                Ok(Removed::Blocked(own)) => blocked.push((home.clone(), own)),
                Err(why) => failed = failed.or(Some(why)),
            }
        }
        failed.map_or(Ok(blocked), |why| Err(why.into()))
    }
}
