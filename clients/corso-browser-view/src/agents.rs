//! What agents do with the pages of their tabs. Whose tab it is, others have checked before.

use std::cell::RefCell;
use std::io::Cursor;
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime};

use async_channel::{Receiver, Sender, bounded};
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use corso_browser::{
    AgentAddress, BrowserId, Dialog, Dialogs, Failure, GateState, HostName, Routing, SeenTab,
    Viewport, Way,
};
use corso_browser_link::{CallId, PageAsk, Skipped, View};
use gpui::{AsyncApp, BackgroundExecutor, Context, FutureExt as _, Task, WeakEntity};
use image::{GenericImage as _, ImageFormat, RgbaImage};
use serde_json::{Value, json};

use crate::tabs::BrowserTabs;

/// How long an agent waits for a page to be there, to have its new size, or to be drawn.
const PATIENCE: Duration = Duration::from_secs(5);
/// Between two looks at something that may have changed.
const SOON: Duration = Duration::from_millis(16);
const NEXT_PICTURE: Duration = Duration::from_millis(200);

/// Resolves once the page was drawn after this was asked. The first call comes before that.
const DRAWN: &str =
    "new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))";

/// The size of a page that nobody has seen yet.
const UNSEEN: (u32, u32) = (1280, 800);

/// What came of a command, and what the page wanted to show meanwhile.
pub struct Done<T> {
    pub result: Result<T, Failure>,
    pub dialogs: Vec<Dialog>,
}

impl<T> From<Result<T, Failure>> for Done<T> {
    fn from(result: Result<T, Failure>) -> Self {
        Self {
            result,
            dialogs: Vec::new(),
        }
    }
}

/// A picture of a page, as a PNG in base64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shot {
    pub png: String,
    pub width: u32,
    pub height: u32,
}

/// The way through the history of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Back,
    Forward,
    Reload,
}

/// Who is busy with which page for an agent.
pub(crate) struct Agents {
    watched: Vec<(BrowserId, Weak<RefCell<Dialogs>>)>,
    /// Whoever has it takes pictures. The others wait.
    camera: (Sender<()>, Receiver<()>),
}

impl Default for Agents {
    fn default() -> Self {
        let camera = bounded(1);
        // There is room for one.
        let _ = camera.0.try_send(());
        Self {
            watched: Vec::new(),
            camera,
        }
    }
}

/// Gives the camera back.
struct Camera(Sender<()>);

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0))
}

/// Whether pages have to come through the host first, or why they can't.
fn way_there(way: Way) -> Result<bool, Failure> {
    let refused = match way {
        Way::Near => return Ok(false),
        Way::Open => return Ok(true),
        Way::NeedsUpdate => "Update this host daemon to browse through the host proxy.",
        Way::Connecting => "Host is still connecting.",
        Way::Away => "Host is offline.",
    };
    Err(Failure::unsupported(refused))
}

impl Agents {
    fn watch(&mut self, id: &BrowserId) -> Rc<RefCell<Dialogs>> {
        let dialogs = Rc::default();
        self.watched.push((id.clone(), Rc::downgrade(&dialogs)));
        dialogs
    }

    /// Gives whether an agent is busy with the page, so that nobody else has to be told.
    fn note(&mut self, id: &BrowserId, dialog: &Dialog) -> bool {
        self.watched
            .retain(|(_, dialogs)| dialogs.strong_count() > 0);
        let own = self.watched.iter().filter(|(page, _)| page == id);
        let own: Vec<_> = own.filter_map(|(_, dialogs)| dialogs.upgrade()).collect();
        for dialogs in &own {
            dialogs.borrow_mut().add(dialog.clone());
        }
        !own.is_empty()
    }
}

impl BrowserTabs {
    /// Whether the tab has a page that somebody can use.
    pub fn is_there(&self, id: &BrowserId) -> bool {
        self.pages.is_there(id)
    }

    /// A tab for the list of an agent, if it has a page.
    pub fn seen(&self, id: &BrowserId) -> Option<SeenTab> {
        let browser = self.get(id).filter(|_| self.is_there(id))?;
        Some(browser.into())
    }

    /// The page says this in a window over it. Gives the answer for it if an agent is busy with the page. Then no
    /// person has to be asked.
    pub(crate) fn answers_for_agent(
        &mut self,
        id: &BrowserId,
        message: &corso_browser_link::Message,
    ) -> Option<bool> {
        let dialog = Dialog::said(message, now());
        let is_accepted = dialog.kind.is_accepted();
        self.agents.note(id, &dialog).then_some(is_accepted)
    }

    pub(crate) fn note_skipped(&mut self, id: &BrowserId, skipped: &Skipped) {
        self.agents.note(id, &Dialog::skipped(skipped, now()));
    }

    /// Calls a method of Chromium. The answer comes, or the end if the page goes.
    fn call(&mut self, id: &BrowserId, method: &str, params: Value) -> Receiver<super::tabs::Ran> {
        let asked = CallId(self.next_number());
        let answer = self.calls.wait(asked, id);
        let method = method.to_owned();
        let ask = PageAsk::Call {
            id: asked,
            method,
            params,
        };
        self.ask(id, ask);
        self.forget_answers();
        answer
    }

    /// Lets pages come through a host before there is one. Gives why they can't.
    pub fn prepare_host(
        &mut self,
        host: &HostName,
        cx: &mut Context<Self>,
    ) -> Task<Result<Option<Routing>, Failure>> {
        match way_there(self.way(host)) {
            Ok(true) => {}
            Ok(false) => return Task::ready(Ok(None)),
            Err(failure) => return Task::ready(Err(failure)),
        }
        self.ask_gate(host, cx);
        let host = host.clone();
        cx.spawn(async move |tabs, cx| {
            // The gate says when it has failed, and the host when it is gone, so this comes to an end.
            loop {
                let state = tabs.read_with(cx, |tabs, _| {
                    let gate = tabs.pages.gate(&host);
                    let state = gate.map(|gate| gate.state.clone());
                    way_there(tabs.way(&host)).map(|_| state)
                });
                match state.map_err(|_| Failure::other(""))?? {
                    Some(GateState::Up) => return Ok(Some(Routing::Host)),
                    Some(GateState::Failed(why)) if why.is_empty() => {
                        return Err(Failure::unsupported("Unable to connect browser proxy."));
                    }
                    Some(GateState::Failed(why)) => return Err(Failure::unsupported(why)),
                    Some(GateState::Connecting | GateState::Lost) | None => {
                        cx.background_executor().timer(SOON).await;
                    }
                }
            }
        })
    }

    /// Opens the page of a tab that nobody sees. Gives whether it is there in time.
    pub fn open_unseen(
        &mut self,
        id: &BrowserId,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let (width, height) = UNSEEN;
        let view = View {
            width,
            height,
            scale,
        };
        self.show(id, view, cx);
        let id = id.clone();
        cx.spawn(async move |tabs, cx| {
            let executor = cx.background_executor().clone();
            let comes = async {
                loop {
                    match tabs.read_with(cx, |tabs, _| tabs.is_there(&id)) {
                        Ok(false) => executor.timer(SOON).await,
                        Ok(true) => return true,
                        Err(_) => return false,
                    }
                }
            };
            matches!(comes.with_timeout(PATIENCE, &executor).await, Ok(true))
        })
    }

    /// Gives the page of a tab this size, and waits until it has it.
    pub fn resize_for_agent(
        &mut self,
        id: &BrowserId,
        (width, height): (u32, u32),
        cx: &mut Context<Self>,
    ) -> Task<Result<(), Failure>> {
        self.resize(id, Viewport::Fixed { width, height }, cx);
        if !self.pages.stretch(id, width, height) {
            return Task::ready(Ok(()));
        }
        let id = id.clone();
        cx.spawn(async move |tabs, cx| {
            let page = Page { tabs, id };
            let executor = cx.background_executor().clone();
            let has_it = page.gets_size(width, height, cx);
            let has_it = has_it.with_timeout(PATIENCE, &executor).await;
            let late = "The browser page did not reach the requested viewport size.";
            has_it.unwrap_or_else(|_| Err(Failure::too_late(late)))
        })
    }

    /// Goes there, and waits until the page has loaded.
    pub fn navigate(
        &mut self,
        id: &BrowserId,
        url: &str,
        cx: &mut Context<Self>,
    ) -> Task<Done<()>> {
        let address = match AgentAddress::new(url) {
            Ok(address) => address,
            Err(failure) => return Task::ready(Err(failure).into()),
        };
        self.for_agent(id, cx, async move |page, cx| page.go(&address, cx).await)
    }

    /// Does not wait for the page.
    pub fn turn(&mut self, id: &BrowserId, turn: Turn, cx: &mut Context<Self>) -> Task<Done<()>> {
        self.for_agent(id, cx, async move |page, cx| {
            page.update(cx, |tabs, id| {
                let browser = tabs.get(id).ok_or_else(|| Failure::no_tab(id))?;
                let ask = match turn {
                    Turn::Back if !browser.can_go_back => {
                        return Err(Failure::denied("There is nothing to go back to."));
                    }
                    Turn::Forward if !browser.can_go_forward => {
                        return Err(Failure::denied("There is nothing to go forward to."));
                    }
                    Turn::Back => PageAsk::Back,
                    Turn::Forward => PageAsk::Forward,
                    Turn::Reload => PageAsk::Reload { anew: false },
                };
                tabs.ask(id, ask);
                Ok(())
            })?
        })
    }

    /// A picture of what is in view, or of all of the page.
    pub fn shoot(
        &mut self,
        id: &BrowserId,
        is_full: bool,
        cx: &mut Context<Self>,
    ) -> Task<Done<Shot>> {
        self.for_agent(id, cx, async move |page, cx| {
            let camera = page.update(cx, |tabs, _| tabs.agents.camera.clone())?;
            let _ = camera.1.recv().await;
            let _camera = Camera(camera.0);
            let executor = cx.background_executor().clone();
            let shot = page.shot(is_full, cx).with_timeout(PATIENCE, &executor);
            shot.await.unwrap_or_else(|_| Err(Failure::nothing_drawn()))
        })
    }

    /// Runs this for an agent. Until it is done, nobody is asked what the page wants to know.
    fn for_agent<T: 'static>(
        &mut self,
        id: &BrowserId,
        cx: &mut Context<Self>,
        does: impl AsyncFnOnce(&Page, &mut AsyncApp) -> Result<T, Failure> + 'static,
    ) -> Task<Done<T>> {
        let dialogs = self.agents.watch(id);
        let id = id.clone();
        cx.spawn(async move |tabs, cx| {
            let result = does(&Page { tabs, id }, cx).await;
            Done {
                result,
                dialogs: dialogs.take().into_all(),
            }
        })
    }
}

/// The page that an agent is busy with.
struct Page {
    tabs: WeakEntity<BrowserTabs>,
    id: BrowserId,
}

impl Page {
    fn closed(&self) -> Failure {
        Failure::tab_closed(&self.id)
    }

    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        does: impl FnOnce(&mut BrowserTabs, &BrowserId) -> T,
    ) -> Result<T, Failure> {
        let tabs = self.tabs.update(cx, |tabs, _| {
            let is_there = tabs.is_there(&self.id);
            is_there.then(|| does(tabs, &self.id))
        });
        tabs.ok().flatten().ok_or_else(|| self.closed())
    }

    async fn call(&self, method: &str, params: Value, cx: &mut AsyncApp) -> Result<Value, Failure> {
        let answer = self.update(cx, |tabs, id| tabs.call(id, method, params))?;
        let answer = answer.recv().await.map_err(|_| self.closed())?;
        answer.map_err(Failure::other)
    }

    /// What a script gives. It waits for a promise.
    async fn script(&self, script: &str, cx: &mut AsyncApp) -> Result<Value, Failure> {
        let params = json!({
            "expression": script, "awaitPromise": true, "returnByValue": true, "userGesture": true,
        });
        let mut answer = self.call("Runtime.evaluate", params, cx).await?;
        if let Some(thrown) = answer.get("exceptionDetails") {
            let says = thrown.pointer("/exception/description");
            let says = says.or_else(|| thrown.get("text"));
            let says = says.and_then(Value::as_str).unwrap_or_default();
            return Err(Failure::other(says));
        }
        let value = answer.pointer_mut("/result/value");
        Ok(value.map(Value::take).unwrap_or_default())
    }

    async fn gets_size(&self, width: u32, height: u32, cx: &mut AsyncApp) -> Result<(), Failure> {
        let size = json!([width, height]);
        while self.script("[innerWidth, innerHeight]", cx).await? != size {
            cx.background_executor().timer(SOON).await;
        }
        Ok(())
    }

    async fn go(&self, address: &AgentAddress, cx: &mut AsyncApp) -> Result<(), Failure> {
        let url = address.as_str();
        let went = self
            .call("Page.navigate", json!({ "url": url }), cx)
            .await?;
        let refused = went.get("errorText").and_then(Value::as_str);
        let refused = refused.filter(|refused| !refused.is_empty());
        if refused.is_none() && went.get("loaderId").is_none() {
            // It was only another place in the same page.
            return Ok(());
        }
        // The number of the failure comes with the end of loading.
        while self.update(cx, |tabs, id| {
            tabs.get(id).is_some_and(|browser| browser.is_loading)
        })? {
            cx.background_executor().timer(SOON).await;
        }
        let failure = self.update(cx, |tabs, id| {
            let failure = tabs.pages.failure(id);
            failure.map(|(reason, number)| Failure::not_loaded(reason, number, url))
        })?;
        match (failure, refused) {
            (Some(failure), _) => Err(failure),
            // Something else took its place, such as a file to save.
            (None, Some(refused)) if refused == "net::ERR_ABORTED" => {
                Err(Failure::not_loaded(refused, -3, url))
            }
            (None, Some(refused)) => Err(Failure::not_loaded(refused, -2, url)),
            (None, None) => Ok(()),
        }
    }

    async fn shot(&self, is_full: bool, cx: &mut AsyncApp) -> Result<Shot, Failure> {
        self.script(DRAWN, cx).await?;
        loop {
            let shot = match is_full {
                true => self.shot_of_all(cx).await?,
                false => self.shot_of_view(cx).await?,
            };
            if let Some(shot) = shot {
                return Ok(shot);
            }
            cx.background_executor().timer(NEXT_PICTURE).await;
        }
    }

    /// `None` if there is nothing on it yet.
    async fn shot_of_view(&self, cx: &mut AsyncApp) -> Result<Option<Shot>, Failure> {
        let png = self.capture(json!({ "format": "png" }), cx).await?;
        let executor = cx.background_executor().clone();
        executor.spawn(async move { shot_of(png) }).await
    }

    async fn shot_of_all(&self, cx: &mut AsyncApp) -> Result<Option<Shot>, Failure> {
        let metrics = self.call("Page.getLayoutMetrics", json!({}), cx).await?;
        let side = |of: &str, side: &str| {
            let side = metrics[of][side].as_f64().unwrap_or(0.);
            side.ceil().max(0.) as u32
        };
        let all = (
            side("cssContentSize", "width"),
            side("cssContentSize", "height"),
        );
        let view = self.update(cx, |tabs, id| tabs.pages.view(id))?;
        let view = view.ok_or_else(|| self.closed())?;
        let mut parts = Vec::new();
        for part in parts_of(all, view) {
            let clip = json!({
                "x": part.x, "y": part.y, "width": part.width, "height": part.height, "scale": 1,
            });
            let params = json!({ "format": "png", "captureBeyondViewport": true, "clip": clip });
            parts.push((part, self.capture(params, cx).await?));
        }
        let executor: BackgroundExecutor = cx.background_executor().clone();
        let scale = view.scale;
        executor
            .spawn(async move { put_together(all, scale, &parts) })
            .await
    }

    async fn capture(&self, params: Value, cx: &mut AsyncApp) -> Result<String, Failure> {
        let mut answer = self.call("Page.captureScreenshot", params, cx).await?;
        match answer["data"].take() {
            Value::String(png) => Ok(png),
            _ => Err(Failure::unsupported("browser_screenshot returned no data")),
        }
    }
}

/// A part of a page, in its own units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Chromium draws no more of a page at a time than fits in the view.
fn parts_of((width, height): (u32, u32), view: View) -> Vec<Part> {
    // With a scale such as 1.25, only every fourth unit is a whole pixel.
    let step = |side: u32| (side - side % 4).max(1);
    let (across, down) = (step(view.width), step(view.height));
    let rows = (0..height).step_by(down as usize);
    rows.flat_map(|y| {
        let columns = (0..width).step_by(across as usize);
        columns.map(move |x| Part {
            x,
            y,
            width: across.min(width - x),
            height: down.min(height - y),
        })
    })
    .collect()
}

fn unreadable(error: impl std::fmt::Display) -> Failure {
    Failure::other(format!("The picture is broken: {error}"))
}

fn read(png: &str) -> Result<RgbaImage, Failure> {
    let bytes = BASE64_STANDARD.decode(png).map_err(unreadable)?;
    let picture = image::load_from_memory_with_format(&bytes, ImageFormat::Png);
    Ok(picture.map_err(unreadable)?.into_rgba8())
}

/// A page has a clear ground, so there is something on it as soon as one pixel is not.
fn is_drawn(picture: &RgbaImage) -> bool {
    picture.pixels().any(|pixel| pixel.0[3] != 0)
}

fn shot_of(png: String) -> Result<Option<Shot>, Failure> {
    let picture = read(&png)?;
    let (width, height) = picture.dimensions();
    Ok(is_drawn(&picture).then_some(Shot { png, width, height }))
}

fn put_together(
    (width, height): (u32, u32),
    scale: f32,
    parts: &[(Part, String)],
) -> Result<Option<Shot>, Failure> {
    let png = if let [(_, png)] = parts {
        if !is_drawn(&read(png)?) {
            return Ok(None);
        }
        png.clone()
    } else {
        let pixels = |units: u32| (units as f32 * scale).round() as u32;
        let mut whole = RgbaImage::new(pixels(width), pixels(height));
        for (part, png) in parts {
            let picture = read(png)?;
            let (x, y) = (pixels(part.x), pixels(part.y));
            // The last ones may be a pixel larger than what is left.
            let (across, down) = picture.dimensions();
            let left = (
                across.min(whole.width().saturating_sub(x)),
                down.min(whole.height().saturating_sub(y)),
            );
            let picture = image::imageops::crop_imm(&picture, 0, 0, left.0, left.1).to_image();
            whole.copy_from(&picture, x, y).map_err(unreadable)?;
        }
        if !is_drawn(&whole) {
            return Ok(None);
        }
        let mut png = Cursor::new(Vec::new());
        whole
            .write_to(&mut png, ImageFormat::Png)
            .map_err(unreadable)?;
        BASE64_STANDARD.encode(png.into_inner())
    };
    Ok(Some(Shot { png, width, height }))
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    const VIEW: View = View {
        width: 402,
        height: 300,
        scale: 1.5,
    };

    #[test]
    fn a_long_page_is_taken_in_parts() {
        let part = |x, y, width, height| Part {
            x,
            y,
            width,
            height,
        };
        let parts = parts_of((402, 650), VIEW);
        let left = [
            part(0, 0, 400, 300),
            part(400, 0, 2, 300),
            part(0, 300, 400, 300),
        ];
        assert_eq!(parts[..3], left);
        assert_eq!(parts[5], part(400, 600, 2, 50));
        assert_eq!(parts_of((400, 300), VIEW).len(), 1);
    }

    fn png(width: u32, height: u32, color: [u8; 4]) -> String {
        let picture = RgbaImage::from_pixel(width, height, Rgba(color));
        let mut png = Cursor::new(Vec::new());
        picture.write_to(&mut png, ImageFormat::Png).unwrap();
        BASE64_STANDARD.encode(png.into_inner())
    }

    #[test]
    fn the_parts_become_one_picture() {
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let parts = parts_of((400, 600), VIEW);
        let parts: Vec<_> = parts
            .into_iter()
            .zip([png(600, 450, red), png(600, 450, blue)])
            .collect();
        let shot = put_together((400, 600), 1.5, &parts).unwrap().unwrap();
        // Paseo tells the size in units of the page, and not in pixels.
        assert_eq!((shot.width, shot.height), (400, 600));
        let whole = read(&shot.png).unwrap();
        assert_eq!(whole.dimensions(), (600, 900));
        assert_eq!(whole.get_pixel(0, 449).0, red);
        assert_eq!(whole.get_pixel(599, 450).0, blue);
    }

    #[test]
    fn a_clear_picture_is_none() {
        assert_eq!(shot_of(png(4, 4, [0; 4])).unwrap(), None);
        let parts = [(parts_of((4, 4), VIEW)[0], png(4, 4, [0; 4]))];
        assert_eq!(put_together((4, 4), 1., &parts).unwrap(), None);
        let shot = shot_of(png(4, 2, [0, 0, 0, 1])).unwrap().unwrap();
        assert_eq!((shot.width, shot.height), (4, 2));
    }
}
