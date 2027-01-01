//! What a person does with the profiles and with what their pages have kept.

use std::collections::{BTreeMap, BTreeSet};

use async_channel::{Receiver, Sender, bounded};
use corso_browser::{BrowserId, ProfileColor, ProfileProblem, ProfileSlug, Profiles};
use corso_browser_link::{Ask, ClearId};
use corso_ui::storage::storage;
use gpui::Context;

use crate::tabs::{BrowserEvent, BrowserTabs};

/// What the program was asked to throw away, and those that were removed.
#[derive(Default)]
pub(crate) struct Clearings {
    waiting: BTreeMap<ClearId, Sender<bool>>,
    /// Chromium still has something of them until it ends, so no other profile gets their places before.
    pub(crate) retired: BTreeSet<ProfileSlug>,
}

impl Clearings {
    pub(crate) fn hear(&mut self, id: ClearId, is_done: bool) {
        if let Some(waits) = self.waiting.remove(&id) {
            // Whoever asked may have lost interest.
            let _ = waits.try_send(is_done);
        }
    }

    /// The program is gone, so nobody hears anything any more.
    pub(crate) fn end(&mut self) {
        self.waiting.clear();
    }
}

impl BrowserTabs {
    /// How many tabs have the cookies and data of this profile.
    pub(crate) fn count_with(&self, profile: &ProfileSlug) -> usize {
        self.pages.browsers().with_profile(profile).count()
    }

    pub(crate) fn rename_profile(
        &mut self,
        slug: &ProfileSlug,
        name: &str,
        color: ProfileColor,
        cx: &mut Context<Self>,
    ) -> Result<(), ProfileProblem> {
        self.change_profiles(|profiles, _| profiles.rename(slug, name, color), cx)
    }

    /// Changes what was kept last, which another window of the app or a person may have done, too.
    pub(crate) fn change_profiles<T>(
        &mut self,
        change: impl FnOnce(&mut Profiles, &BTreeSet<ProfileSlug>) -> Result<T, ProfileProblem>,
        cx: &mut Context<Self>,
    ) -> Result<T, ProfileProblem> {
        self.read_profiles(cx);
        let mut profiles = self.profiles().clone();
        let changed = change(&mut profiles, &self.clearings.retired)?;
        if let Some(text) = profiles.text() {
            storage(cx).write(Profiles::NAME, &text);
        }
        self.show_profiles(profiles, cx);
        Ok(changed)
    }

    /// Throws away what the pages of this profile have kept, and loads them again. Gives whether that worked, or the end
    /// if there is nobody to do it.
    pub(crate) fn clear_profile(
        &mut self,
        slug: &ProfileSlug,
        cx: &mut Context<Self>,
    ) -> Receiver<bool> {
        let profile = slug.of_program();
        self.ask_to_clear(|id| Ask::Clear { id, profile }, cx)
    }

    /// As in Paseo, its tabs close first, in all workspaces. The answer comes once what they have kept is gone. Something
    /// may be left, but not after the next start of the app.
    pub(crate) fn remove_profile(
        &mut self,
        slug: &ProfileSlug,
        cx: &mut Context<Self>,
    ) -> Result<Receiver<bool>, ProfileProblem> {
        let tabs = self.pages.browsers().with_profile(slug).cloned();
        let tabs: Vec<BrowserId> = tabs.collect();
        if !tabs.is_empty() {
            cx.emit(BrowserEvent::Gone(tabs.clone()));
        }
        for id in &tabs {
            self.close(id, cx);
        }
        self.change_profiles(|profiles, _| profiles.remove(slug), cx)?;
        self.clearings.retired.insert(slug.clone());
        let profile = slug.to_string();
        Ok(self.ask_to_clear(|id| Ask::Remove { id, profile }, cx))
    }

    fn ask_to_clear(
        &mut self,
        ask: impl FnOnce(ClearId) -> Ask,
        cx: &mut Context<Self>,
    ) -> Receiver<bool> {
        let (sender, receiver) = bounded(1);
        if self.starts(cx).is_none() {
            let id = ClearId(self.next_number());
            self.clearings.waiting.insert(id, sender);
            self.pages.ask_program(&ask(id));
        }
        receiver
    }
}
