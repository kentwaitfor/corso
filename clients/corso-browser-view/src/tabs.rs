//! All browser tabs of the app, whether they are on the screen or not.

use std::collections::BTreeMap;
use std::io;

use async_channel::{Receiver, Sender, bounded};
use corso_browser::Viewport;
use corso_browser::{
    Address, Browser, BrowserId, Browsers, Drawing, Engine, Heard, Icons, Pages, ProfileColor,
    ProfileProblem, ProfileSlug, Profiles, Route, Routing, Running, Selection, Told, Trouble, Wish,
};
use corso_browser_link::{Ask, CallId, CaptureId, Copied, PageAsk, Place, ScriptId, View};
use corso_ui::storage::storage;
use gpui::{App, Context, EntityId, EventEmitter, Task, WeakEntity, Window};
use serde_json::Value;
use uuid::Uuid;

use crate::agents::Agents;
use crate::agents::using::logged;
use crate::clearing::Clearings;
use crate::clipboard;
use crate::dragging::Carried;
use crate::hosts::{Gates, Known};
use crate::pane::BrowserPane;
use crate::picture::{Shown, Surface};
use crate::supply::Supplies;

/// The program, and what it tells. That ends when the program does.
pub type Started = (Box<dyn Engine>, Receiver<Told>);

/// Starts the program with the pages.
pub type Start = Box<dyn Fn() -> io::Result<Started>>;

pub enum BrowserEvent {
    /// Its address, its title or whether it loads.
    Changed(BrowserId),
    /// Only what the page looks like.
    Drawn(BrowserId),
    /// The program started or stopped, and with it all pages.
    Program,
    /// What is known about a download of the program.
    Supply,
    /// The profiles that there are.
    Profiles,
    /// The profile of these tabs was removed, and they close with it.
    Gone(Vec<BrowserId>),
    /// How it goes with the computers that pages come through.
    Hosts,
    /// The page of `from` asked for a tab beside it.
    WantsTab { from: BrowserId, address: Address },
    /// Only this pane does what the page asks. There can be more of them, in other windows.
    Wants { pane: EntityId, wish: Wish },
    /// This pane opens the window that belongs to its page, or brings it to the front.
    Window {
        pane: EntityId,
        id: BrowserId,
        place: Place,
    },
    /// The window of this page has to be seen.
    ToFront(BrowserId),
}

/// Those who wait for something that a page was asked for. They hear nothing if the page goes before it answers.
pub(crate) struct Waiting<Id, T>(BTreeMap<Id, (BrowserId, Sender<T>)>);

impl<Id: Ord, T> Waiting<Id, T> {
    const fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub(crate) fn wait(&mut self, id: Id, page: &BrowserId) -> Receiver<T> {
        let (sender, receiver) = bounded(1);
        self.0.insert(id, (page.clone(), sender));
        receiver
    }

    fn gets(&mut self, id: &Id, what: T) {
        if let Some((_, waits)) = self.0.remove(id) {
            // Whoever asked may have lost interest.
            let _ = waits.try_send(what);
        }
    }

    fn forget(&mut self, is_there: impl Fn(&BrowserId) -> bool) {
        self.0.retain(|_, (page, _)| is_there(page));
    }
}

pub(crate) type Ran = Result<Value, String>;

pub struct BrowserTabs {
    pub(crate) pages: Pages,
    pub(crate) hosts: Known,
    profiles: Profiles,
    start: Option<Start>,
    surfaces: BTreeMap<BrowserId, Surface>,
    /// Those that show a page. The one that somebody used last is at the end.
    panes: Vec<(BrowserId, WeakEntity<BrowserPane>)>,
    /// What the pages have of the clipboard of the system.
    shared: Option<Copied>,
    /// As it was written last.
    kept: Option<String>,
    kept_icons: Option<String>,
    /// How much was asked of all pages, so that no number comes twice.
    asked: u32,
    scripts: Waiting<ScriptId, Ran>,
    captures: Waiting<CaptureId, Option<String>>,
    pub(crate) calls: Waiting<CallId, Ran>,
    pub(crate) agents: Agents,
    pub(crate) clearings: Clearings,
    pub(crate) supplies: Supplies,
    _hearing: Task<()>,
}

impl EventEmitter<BrowserEvent> for BrowserTabs {}

impl BrowserTabs {
    /// With the tabs from the last time. The program starts with the first page that is shown.
    pub fn new(start: Option<Start>, cx: &mut Context<Self>) -> Self {
        let kept = storage(cx).read(Browsers::NAME);
        let icons = storage(cx).read(Icons::NAME);
        Self {
            pages: Pages::new(
                Browsers::read(kept.as_deref()),
                Icons::read(icons.as_deref()),
            ),
            hosts: Known::default(),
            profiles: Profiles::read(storage(cx).read(Profiles::NAME).as_deref()),
            start,
            surfaces: BTreeMap::new(),
            panes: Vec::new(),
            shared: None,
            kept,
            kept_icons: icons,
            asked: 0,
            scripts: Waiting::new(),
            captures: Waiting::new(),
            calls: Waiting::new(),
            agents: Agents::default(),
            clearings: Clearings::default(),
            supplies: Supplies::default(),
            _hearing: Task::ready(()),
        }
    }

    /// Whether this app can show web pages at all.
    pub fn is_possible(&self) -> bool {
        self.start.is_some()
    }

    pub fn get(&self, id: &BrowserId) -> Option<&Browser> {
        self.pages.get(id)
    }

    /// Whether it is a window that a page opened, and not a tab.
    pub(crate) fn is_window(&self, id: &BrowserId) -> bool {
        self.pages.is_window(id)
    }

    /// Whether it is a page with a document, and not a tab.
    pub(crate) fn is_document(&self, id: &BrowserId) -> bool {
        self.pages.is_document(id)
    }

    /// Makes room for a page with a document. [`Self::close`] takes it away again.
    pub(crate) fn add_document(&mut self) -> BrowserId {
        self.pages.add_document()
    }

    pub(crate) fn show_document(
        &mut self,
        id: &BrowserId,
        address: String,
        cx: &mut Context<Self>,
    ) {
        self.pages.show_document(id, address);
        self.changed(id.clone(), cx);
    }

    /// Starts the program if nobody did yet. Gives why there are no pages.
    pub(crate) fn starts(&mut self, cx: &mut Context<Self>) -> Option<Trouble> {
        if self.pages.has_to_start() {
            self.start(cx);
        }
        self.trouble()
    }

    /// The picture of its page, as a PNG in base64.
    pub fn icon(&self, id: &BrowserId) -> Option<&str> {
        self.pages.icon(id)
    }

    pub(crate) fn trouble(&self) -> Option<Trouble> {
        self.pages.trouble()
    }

    /// `at` is in milliseconds since 1970. The page is opened when somebody sees it.
    pub fn open(&mut self, id: BrowserId, address: Option<&str>, at: i64, cx: &mut Context<Self>) {
        self.add(Browser::new(id, address, at), cx);
    }

    /// As [`Self::open`], for one that a page asked for. It has the cookies and data of that page, and comes the same
    /// way.
    pub fn open_from(
        &mut self,
        from: &BrowserId,
        id: BrowserId,
        address: Option<&str>,
        at: i64,
        cx: &mut Context<Self>,
    ) {
        let mut browser = Browser::new(id, address, at);
        if let Some(from) = self.get(from) {
            browser = browser
                .with_profile(from.profile().clone())
                .with_routing(from.routing_mode);
        }
        self.add(browser, cx);
    }

    /// As [`Self::open`], for one that an agent asked for. `routing` is how its pages come.
    pub fn open_for_agent(
        &mut self,
        id: BrowserId,
        address: Option<&str>,
        routing: Option<Routing>,
        at: i64,
        cx: &mut Context<Self>,
    ) {
        self.add(Browser::new(id, address, at).with_routing(routing), cx);
    }

    fn add(&mut self, browser: Browser, cx: &mut Context<Self>) {
        let id = browser.id().clone();
        self.pages.add(browser);
        self.changed(id, cx);
    }

    pub fn close(&mut self, id: &BrowserId, cx: &mut Context<Self>) {
        self.pages.remove(id);
        self.changed(id.clone(), cx);
    }

    pub fn go(&mut self, id: &BrowserId, typed: &str, cx: &mut Context<Self>) {
        self.pages.go(id, typed);
        self.changed(id.clone(), cx);
    }

    pub fn refresh(&mut self, id: &BrowserId, cx: &mut Context<Self>) {
        self.pages.refresh(id);
        self.changed(id.clone(), cx);
    }

    pub fn reload_all(&mut self, id: &BrowserId, cx: &mut Context<Self>) {
        self.pages.reload_all(id);
        self.changed(id.clone(), cx);
    }

    pub fn resize(&mut self, id: &BrowserId, viewport: Viewport, cx: &mut Context<Self>) {
        self.pages.resize(id, viewport);
        self.changed(id.clone(), cx);
    }

    pub(crate) fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// Another window of the app, or a person, may have changed them.
    pub(crate) fn read_profiles(&mut self, cx: &mut Context<Self>) {
        let kept = storage(cx).read(Profiles::NAME);
        self.show_profiles(Profiles::read(kept.as_deref()), cx);
    }

    pub(crate) fn show_profiles(&mut self, profiles: Profiles, cx: &mut Context<Self>) {
        if self.profiles != profiles {
            self.profiles = profiles;
            cx.emit(BrowserEvent::Profiles);
            cx.notify();
        }
    }

    pub(crate) fn create_profile(
        &mut self,
        name: &str,
        color: ProfileColor,
        cx: &mut Context<Self>,
    ) -> Result<ProfileSlug, ProfileProblem> {
        let random = &Uuid::new_v4().simple().to_string()[..8];
        self.change_profiles(
            |profiles, retired| profiles.create(name, color, random, retired),
            cx,
        )
    }

    pub(crate) fn choose_profile(
        &mut self,
        id: &BrowserId,
        profile: ProfileSlug,
        cx: &mut Context<Self>,
    ) {
        self.pages.choose_profile(id, profile);
        self.open_gate(id, cx);
        self.changed(id.clone(), cx);
    }

    pub(crate) fn route(&self, id: &BrowserId) -> Route {
        self.pages.route(id)
    }

    pub(crate) fn choose_routing(
        &mut self,
        id: &BrowserId,
        routing: Routing,
        cx: &mut Context<Self>,
    ) {
        self.pages.choose_routing(id, routing);
        self.open_gate(id, cx);
        self.changed(id.clone(), cx);
    }

    /// Lets pages come through the computers of their workspaces.
    pub fn set_gates(&mut self, gates: Box<dyn Gates>) {
        self.hosts.gates = Some(gates);
    }

    /// Starts the program once more after it was missing or has stopped. The tabs on the screen open their pages again.
    pub(crate) fn start_again(&mut self, cx: &mut Context<Self>) {
        self.pages.runs(Running::NotYet);
        cx.emit(BrowserEvent::Program);
        cx.notify();
    }

    pub(crate) fn ask(&mut self, id: &BrowserId, ask: PageAsk) {
        self.pages.ask(id, ask);
    }

    pub(crate) fn next_number(&mut self) -> u32 {
        self.asked += 1;
        self.asked
    }

    /// Runs a script in the page. Its answer comes, or the end.
    pub(crate) fn run(&mut self, id: &BrowserId, script: String) -> Receiver<Ran> {
        let asked = ScriptId(self.next_number());
        let answer = self.scripts.wait(asked, id);
        self.ask(id, PageAsk::Run { id: asked, script });
        self.forget_answers();
        answer
    }

    /// A picture of the element, as a PNG in base64.
    pub(crate) fn capture(&mut self, id: &BrowserId, of: &Selection) -> Receiver<Option<String>> {
        let asked = CaptureId(self.next_number());
        let picture = self.captures.wait(asked, id);
        if !self.pages.capture(id, asked, of) {
            self.captures.gets(&asked, None);
        }
        picture
    }

    /// Pages that are gone do not answer any more.
    pub(crate) fn forget_answers(&mut self) {
        let is_there = |id: &BrowserId| self.pages.is_shown(id);
        self.scripts.forget(is_there);
        self.captures.forget(is_there);
        // One that failed to load can still go somewhere else.
        self.calls.forget(|id| self.pages.is_there(id));
    }

    /// Somebody uses this pane now, so what its page asks is for it.
    pub(crate) fn uses(&mut self, id: &BrowserId, pane: WeakEntity<BrowserPane>) {
        self.panes
            .retain(|(_, other)| *other != pane && other.upgrade().is_some());
        self.panes.push((id.clone(), pane));
    }

    fn pane(&self, id: &BrowserId) -> Option<EntityId> {
        let mut panes = self.panes.iter().rev();
        let own = |(of, pane): &(BrowserId, WeakEntity<BrowserPane>)| {
            let pane = pane.upgrade().filter(|_| of == id);
            pane.map(|pane| pane.entity_id())
        };
        panes.find_map(own)
    }

    /// Call this before a page pastes.
    pub(crate) fn share_clipboard(&mut self, cx: &App) {
        if cfg!(target_os = "macos") {
            return;
        }
        let Some(copied) = clipboard::read(cx) else {
            return;
        };
        if self.shared.as_ref() != Some(&copied) {
            let copied = self.shared.insert(copied).clone();
            self.pages.ask_program(&Ask::Clipboard { copied });
        }
    }

    pub(crate) fn is_shown(&self, id: &BrowserId) -> bool {
        self.pages.is_shown(id)
    }

    /// The tab is on the screen, with this much room for its page.
    pub(crate) fn show(&mut self, id: &BrowserId, view: View, cx: &mut Context<Self>) {
        if self.pages.has_to_start() && self.get(id).is_some() {
            self.start(cx);
        }
        let is_first = !self.pages.has_room(id);
        if self.pages.show(id, view) {
            self.changed(id.clone(), cx);
        }
        if is_first {
            self.open_gate(id, cx);
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(start) = &self.start else { return };
        match start() {
            Ok((engine, told)) => {
                self.shared = None;
                self.pages.runs(Running::Yes(engine));
                self._hearing = cx.spawn(async move |tabs, cx| {
                    while let Ok(told) = told.recv().await {
                        if tabs.update(cx, |tabs, cx| tabs.hear(told, cx)).is_err() {
                            return;
                        }
                    }
                    let ends = |tabs: &mut Self, cx: &mut Context<Self>| {
                        let heard = tabs.pages.ends();
                        tabs.heard(heard, cx);
                        tabs.left(cx);
                    };
                    // The app may be gone.
                    let _ = tabs.update(cx, ends);
                });
                self.started(cx);
            }
            Err(error) => {
                eprintln!("The browser does not start: {error}");
                self.pages.runs(Running::No(Trouble::Missing));
                self.look_for_download(cx);
                cx.emit(BrowserEvent::Program);
                cx.notify();
            }
        }
    }

    fn hear(&mut self, told: Told, cx: &mut Context<Self>) {
        let heard = self.pages.hear(told);
        self.heard(heard, cx);
    }

    fn heard(&mut self, heard: Heard, cx: &mut Context<Self>) {
        match heard {
            Heard::Nothing => {}
            Heard::Tab(id) => self.changed(id, cx),
            Heard::Program => {
                self.clearings.end();
                self.forget_answers();
                self.forget(|_, _| false, cx);
                cx.emit(BrowserEvent::Program);
                cx.notify();
            }
            Heard::Drawing(id, drawing) => {
                let surface = self.surfaces.entry(id.clone()).or_default();
                match drawing {
                    Drawing::Pictures(memory) => surface.gets_memory(memory),
                    Drawing::Picture(buffer) => surface.gets(buffer),
                    Drawing::Cursor(cursor) => surface.cursor = cursor,
                    Drawing::Carried(picture) => {
                        let carried = picture.as_ref().and_then(Carried::of);
                        let before = std::mem::replace(&mut surface.carried, carried);
                        if let Some(before) = before {
                            cx.drop_image(before.picture, None);
                        }
                    }
                    Drawing::Letters(letters) => surface.letters = letters,
                }
                cx.emit(BrowserEvent::Drawn(id));
            }
            Heard::WantsTab { from, address } => cx.emit(BrowserEvent::WantsTab { from, address }),
            Heard::Window { from, id, place } => match self.pane(&from) {
                Some(pane) => cx.emit(BrowserEvent::Window { pane, id, place }),
                None => self.close(&id, cx),
            },
            Heard::ToFront(id) => cx.emit(BrowserEvent::ToFront(id)),
            Heard::Wants(id, Wish::Message { question, message })
                if let Some(yes) = self.answers_for_agent(&id, &message) =>
            {
                self.ask(&id, PageAsk::Answer { question, yes });
            }
            Heard::Wants(id, wish) => match (self.pane(&id), wish) {
                (Some(pane), wish) => cx.emit(BrowserEvent::Wants { pane, wish }),
                // The page waits for these.
                (None, Wish::Message { question, .. }) => {
                    let yes = false;
                    self.ask(&id, PageAsk::Answer { question, yes });
                }
                (None, Wish::Files { question, .. }) => {
                    let files = Vec::new();
                    self.ask(&id, PageAsk::Files { question, files });
                }
                (None, Wish::Menu { .. } | Wish::Fullscreen(_) | Wish::Key(_)) => {}
            },
            Heard::Ran(id, answer) => self.scripts.gets(&id, answer),
            Heard::Captured(id, png) => self.captures.gets(&id, png),
            Heard::Answered(id, answer) => self.calls.gets(&id, answer),
            Heard::Skipped(id, skipped) => self.note_skipped(&id, &skipped),
            Heard::Logged(id, line) => self.pages.log(&id, &logged(line)),
            Heard::Cleared(id, is_done) => self.clearings.hear(id, is_done),
            Heard::Copied(copied) => {
                clipboard::write(&copied, cx);
                self.shared = Some(copied);
            }
        }
    }

    /// Lets go of the pictures of all pages but those that stay.
    fn forget(&mut self, stays: impl Fn(&Pages, &BrowserId) -> bool, cx: &mut Context<Self>) {
        let gone = |id: &BrowserId, _: &mut Surface| !stays(&self.pages, id);
        for (_, surface) in self.surfaces.extract_if(.., gone) {
            let carried = surface.carried.map(|carried| carried.picture);
            let shown = surface.shown.and_then(Shown::image);
            for picture in shown.into_iter().chain(carried) {
                cx.drop_image(picture, None);
            }
        }
    }

    fn changed(&mut self, id: BrowserId, cx: &mut Context<Self>) {
        self.forget_answers();
        self.forget(|pages, id| pages.get(id).is_some(), cx);
        let text = self.pages.browsers().text();
        if self.kept.as_ref() != Some(&text) {
            storage(cx).write(Browsers::NAME, &text);
            self.kept = Some(text);
        }
        let icons = self.pages.icons().text();
        if self.kept_icons.as_ref() != Some(&icons) {
            storage(cx).write(Icons::NAME, &icons);
            self.kept_icons = Some(icons);
        }
        cx.emit(BrowserEvent::Changed(id));
        cx.notify();
    }

    pub(crate) fn surface(&self, id: &BrowserId) -> Option<&Surface> {
        self.surfaces.get(id)
    }

    /// The newest picture of the page. Call this only to draw it.
    pub(crate) fn picture(
        &mut self,
        id: &BrowserId,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Shown> {
        let surface = self.surfaces.get_mut(id)?;
        let (before, free) = surface.read();
        let shown = surface.shown.clone();
        for buffer in free {
            self.pages.ask(id, PageAsk::PictureRead { buffer });
        }
        if let Some(before) = before {
            cx.drop_image(before, Some(window));
        }
        shown.filter(|_| self.is_shown(id))
    }
}
