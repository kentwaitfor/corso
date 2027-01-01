//! The folders that somebody works in, for an app.

use std::collections::BTreeMap;
use std::sync::Arc;

use corso_changes::File;
use corso_client::checkouts::branches::{self, BranchDetail, NotSwitched, Stash};
use corso_client::checkouts::checks::{self, About};
use corso_client::checkouts::commit_files;
use corso_client::checkouts::{
    self, Action, ActionKind, Activity, CheckoutStatus, Checkouts, Commits, Fetched, Part,
    Progress, PullRequestStatus, ShownCheckout,
};
use corso_client::time::Moment;
use corso_client::{Ask, Connection, Failure};
use corso_protocol::{CheckoutCheckDetails, CheckoutWorktree};
use tokio::sync::mpsc::WeakUnboundedSender;
use tokio::sync::{oneshot, watch};

use crate::client::{Client, Order, Reply};

/// A folder that somebody works in. This alone asks the daemon for nothing.
#[derive(Clone)]
pub struct Checkout {
    folder: Arc<str>,
    shown: watch::Receiver<checkouts::Shown>,
    orders: WeakUnboundedSender<Order>,
}

impl Client {
    pub fn checkout(&self, folder: &str) -> Checkout {
        Checkout {
            folder: folder.into(),
            shown: self.checkouts.clone(),
            orders: self.orders.downgrade(),
        }
    }
}

impl Checkout {
    /// How it is checked out.
    pub fn status(&self) -> Watched<CheckoutStatus> {
        self.watch(Part::Status, |shown| &shown.status)
    }

    /// The pull request of its branch.
    pub fn pull_request(&self) -> Watched<PullRequestStatus> {
        self.watch(Part::PullRequest, |shown| &shown.pull_request)
    }

    /// The newest commits. Nothing comes from a daemon for which
    /// [`lists_commits`](checkouts::lists_commits) does not hold.
    pub fn commits(&self) -> Watched<Commits> {
        self.watch(Part::Commits, |shown| &shown.commits)
    }

    /// What people wrote about the pull request. This also keeps [`Checkout::pull_request`] up to
    /// date. [`Watched::to_show`] is what to draw.
    pub fn activity(&self) -> Watched<Activity> {
        self.watch(Part::Activity, |shown| &shown.activity)
    }

    /// How far its actions are, whoever started them.
    pub fn progress(&self) -> Progresses {
        Progresses {
            checkout: self.clone(),
            seen: BTreeMap::new(),
        }
    }

    /// Asks again for all that somebody watches here, after something else than an action changed it.
    pub fn renew(&self) {
        let folder = Arc::clone(&self.folder);
        self.order(move |checkouts, connection, now| {
            checkouts.renew(now, connection, &folder, || {});
        });
    }

    /// The branches that it can switch to.
    pub async fn branches(&self) -> Result<Vec<String>, Failure> {
        branches::listed(&self.ask(branches::list(&self.folder)).await?.payload)
    }

    /// The branches that a new worktree can start from, and that fit a text.
    pub async fn branch_details(&self, text: &str) -> Result<Vec<BranchDetail>, Failure> {
        let question = branches::list_details(&self.folder, text);
        Ok(branches::details(&self.ask(question).await?.payload))
    }

    /// All worktrees of its repository, whoever made them. Only for a daemon for which
    /// [`lists_worktrees`](branches::lists_worktrees) holds.
    pub async fn worktrees(&self) -> Result<Vec<CheckoutWorktree>, Failure> {
        let answer = self.ask(branches::list_worktrees(&self.folder)).await?;
        branches::listed_worktrees(&answer.payload)
    }

    /// Switches to a branch. See [`Checkout::put_aside`] and [`Checkout::stash_of`] for what is
    /// not committed.
    pub async fn switch(&self, branch: &str) -> Result<(), NotSwitched> {
        let answer = self.ask(branches::switch(&self.folder, branch)).await?;
        branches::switched(&answer.payload)?;
        self.renewed().await;
        Ok(())
    }

    /// Puts everything aside that is not committed. `branch` is where it belongs.
    pub async fn put_aside(&self, branch: Option<&str>) -> Result<(), Failure> {
        let answer = self.ask(branches::put_aside(&self.folder, branch)).await?;
        branches::was_put_aside(&answer.payload)?;
        self.renewed().await;
        Ok(())
    }

    /// What was put aside on a branch.
    pub async fn stash_of(&self, branch: &str) -> Result<Option<Stash>, Failure> {
        let answer = self.ask(branches::stashes(&self.folder)).await?;
        Ok(branches::stash_of(&answer.payload, branch))
    }

    pub async fn bring_back(&self, stash: Stash) -> Result<(), Failure> {
        let answer = self.ask(branches::bring_back(&self.folder, stash)).await?;
        // Git may have changed files all the same.
        self.renewed().await;
        branches::was_brought_back(&answer.payload)
    }

    /// What a commit changed in a file. `None` if the daemon has no text to show, and
    /// [`file_without_text`](corso_changes::file_without_text) is what to show then. This stays the
    /// same for good, but a failure and `None` may not.
    pub async fn file_in_commit(&self, sha: &str, path: &str) -> Result<Option<File>, Failure> {
        let question = commit_files::file(&self.folder, sha, path);
        let answer = self.ask(question).await?;
        Ok(commit_files::changed(&answer.payload)?.map(corso_changes::file))
    }

    /// More about a check, or about a pipeline and its jobs. `None` if it is gone. Only for a
    /// daemon that can tell it, see [`Telling`](checks::Telling).
    pub async fn tell_check(&self, about: &About) -> Result<Option<CheckoutCheckDetails>, Failure> {
        if about.asks_older {
            let answer = self.ask(about.ask_older(&self.folder)).await?;
            checks::told_by_older(answer.payload.clone())
        } else {
            let answer = self.ask(about.ask(&self.folder)).await?;
            checks::told(answer.payload.clone())
        }
    }

    /// Whole references that fit a text, and can be the base of its workspace. Only for a daemon
    /// for which [`sets_base`](branches::sets_base) holds.
    pub async fn bases(&self, text: &str) -> Result<Vec<String>, Failure> {
        let question = branches::list_bases(&self.folder, text);
        branches::listed(&self.ask(question).await?.payload)
    }

    /// Gives its workspace another base, which is one of [`Checkout::bases`].
    pub async fn set_base(&self, workspace_id: &str, base: &str) -> Result<(), Failure> {
        let answer = self.ask(branches::set_base(workspace_id, base)).await?;
        branches::base_was_set(&answer.payload)?;
        self.renewed().await;
        Ok(())
    }

    /// Waits until it is done and all that somebody watches here is up to date. If the same action
    /// runs already, this waits for that one instead.
    pub async fn run(&self, action: Action) -> Result<(), Failure> {
        let (done, outcome) = oneshot::channel();
        let folder = Arc::clone(&self.folder);
        self.order(move |checkouts, connection, now| {
            checkouts.run(now, connection, &folder, action, move |outcome| {
                let _ = done.send(outcome);
            });
        });
        // It only goes unanswered if nothing runs the client any more.
        outcome.await.unwrap_or(Err(Failure::Closed))
    }

    /// Waits until all that somebody watches here is up to date.
    async fn renewed(&self) {
        let (over, is_over) = oneshot::channel();
        let folder = Arc::clone(&self.folder);
        self.order(move |checkouts, connection, now| {
            checkouts.renew(now, connection, &folder, move || {
                let _ = over.send(());
            });
        });
        // If the client is closed, nothing is left to wait for.
        let _ = is_over.await;
    }

    async fn ask<A: Ask>(&self, asked: A) -> Result<Reply<A>, Failure> {
        let (answered, answer) = oneshot::channel();
        if let Some(orders) = self.orders.upgrade() {
            let _ = orders.send(Order::Ask(asked.into(), answered));
        }
        // It only goes unanswered if nothing runs the client any more.
        let answer = answer.await.unwrap_or(Err(Failure::Closed));
        answer.map(Reply::new)
    }

    fn watch<T>(&self, part: Part, of: fn(&ShownCheckout) -> &Fetched<T>) -> Watched<T> {
        let folder = Arc::clone(&self.folder);
        self.order(move |checkouts, connection, now| {
            checkouts.watch(now, connection, &folder, part);
        });
        Watched {
            checkout: self.clone(),
            part,
            of,
            seen: Fetched::default(),
        }
    }

    fn order(&self, act: impl FnOnce(&mut Checkouts, &mut Connection, Moment) + Send + 'static) {
        if let Some(orders) = self.orders.upgrade() {
            let _ = orders.send(Order::WithCheckouts(Box::new(act)));
        }
    }

    /// What there is to see of this part now.
    fn see<V>(&self, of: impl Fn(&ShownCheckout) -> V) -> V {
        let all = self.shown.borrow();
        all.get(&self.folder)
            .map_or_else(|| of(&ShownCheckout::default()), |shown| of(shown))
    }

    /// Waits until this part is another one than what was seen last, which may long be so.
    /// `None` if the client is closed.
    async fn changed<V: Clone + PartialEq>(
        &mut self,
        seen: &mut V,
        of: impl Fn(&ShownCheckout) -> V,
    ) -> Option<V> {
        loop {
            // Before looking, so nothing that comes meanwhile is missed.
            self.shown.mark_unchanged();
            let now = self.see(&of);
            if now != *seen {
                seen.clone_from(&now);
                return Some(now);
            }
            self.shown.changed().await.ok()?;
        }
    }
}

/// A part of what is known of a folder. The client keeps it up to date until this is dropped.
pub struct Watched<T> {
    checkout: Checkout,
    part: Part,
    of: fn(&ShownCheckout) -> &Fetched<T>,
    /// What [`Watched::shown`] or [`Watched::changed`] gave last.
    seen: Fetched<T>,
}

impl<T: Clone + PartialEq> Watched<T> {
    pub fn shown(&mut self) -> Fetched<T> {
        let of = self.of;
        self.seen = self.checkout.see(|shown| of(shown).clone());
        self.seen.clone()
    }

    /// Waits until there is something else to see than last time. `None` if the client is closed.
    pub async fn changed(&mut self) -> Option<Fetched<T>> {
        let of = self.of;
        let of = |shown: &ShownCheckout| of(shown).clone();
        self.checkout.changed(&mut self.seen, of).await
    }
}

impl Watched<Activity> {
    /// See [`ShownCheckout::activity_to_show`].
    pub fn to_show(&self) -> Option<Arc<Activity>> {
        let all = self.checkout.shown.borrow();
        let shown = all.get(&self.checkout.folder)?;
        shown.activity_to_show().cloned()
    }
}

impl<T> Drop for Watched<T> {
    fn drop(&mut self) {
        let (folder, part) = (Arc::clone(&self.checkout.folder), self.part);
        self.checkout
            .order(move |checkouts, _, now| checkouts.unwatch(now, &folder, part));
    }
}

/// How far the actions in a folder are.
pub struct Progresses {
    checkout: Checkout,
    /// What [`Progresses::shown`] gave last.
    seen: BTreeMap<ActionKind, Progress>,
}

impl Progresses {
    pub fn of(&self, action: ActionKind) -> Progress {
        self.checkout.see(|shown| shown.progress(action))
    }

    /// Those that are not idle.
    pub fn shown(&mut self) -> BTreeMap<ActionKind, Progress> {
        self.seen = self.checkout.see(|shown| shown.actions.clone());
        self.seen.clone()
    }

    /// Waits until one of them is further than last time. `None` if the client is closed.
    pub async fn changed(&mut self) -> Option<()> {
        let of = |shown: &ShownCheckout| shown.actions.clone();
        self.checkout.changed(&mut self.seen, of).await?;
        Some(())
    }
}
