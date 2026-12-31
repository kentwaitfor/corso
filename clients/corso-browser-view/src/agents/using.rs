//! What agents do in a page: read it, press and write in it, and run scripts there.

use std::time::Duration;

use corso_browser::logs::NETWORK;
use corso_browser::{
    AgentTab, Click, Evaluated, Failure, Focused, Function, Loaded, Logged, NotEvaluated,
    SeenElement, Snapshot, Spot, Used, input, snapshot,
};
use gpui::{App, AsyncApp, Context, Task};
use serde_json::{Value, json};

use super::{Done, Page, now};
use crate::tabs::BrowserTabs;

/// How long an agent waits for something to be on a page, if it does not say.
const WAITS: Duration = Duration::from_secs(5);
/// Between two looks at the page.
const NEXT_LOOK: Duration = Duration::from_millis(25);

const TEXT: &str = "document.body.innerText || ''";
const CENTER: &str = "({ x: Math.max(0, (window.innerWidth || 1) / 2), y: Math.max(0, (window.innerHeight || 1) / 2) })";

/// What Electron says of any script that fails at once.
const FAILED: &str = "Script failed to execute, this normally means an error was thrown. Check the renderer console for the error.";

/// Tells whether the person is in the middle of writing with an input method. A click could end that.
pub type Writes = Box<dyn Fn(&mut App) -> bool>;

/// What an agent waits for. With both, the first one counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Awaited {
    /// A part of what the page shows.
    pub text: Option<String>,
    /// A part of its address.
    pub url: Option<String>,
    pub patience: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Came {
    Text,
    Url,
}

/// The text of a page, with where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPage {
    pub url: String,
    pub title: String,
    pub snapshot: Snapshot,
}

/// The last lines of its console, and what it has loaded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Logs {
    pub console: Vec<Logged>,
    pub network: Vec<Loaded>,
}

impl BrowserTabs {
    /// Reads the page. From then on, the agent can name the elements that it has read of.
    pub fn read_page(&mut self, at: &AgentTab, cx: &mut Context<Self>) -> Task<Done<ReadPage>> {
        self.for_agent(at, cx, async move |page, cx| {
            let told = page.script(&snapshot(page.at.window), cx).await?;
            page.update(cx, |tabs, id| {
                let (snapshot, seen) = Snapshot::read(&told);
                tabs.pages.remember(&page.at, seen);
                let browser = tabs.get(id);
                ReadPage {
                    url: browser.map_or_else(String::new, |own| own.address.as_str().into()),
                    title: browser.map_or_else(String::new, |own| own.title.clone()),
                    snapshot,
                }
            })
        })
    }

    /// Waits until the page shows this or is there.
    pub fn wait_for(
        &mut self,
        at: &AgentTab,
        awaited: Awaited,
        cx: &mut Context<Self>,
    ) -> Task<Done<Came>> {
        self.for_agent(at, cx, async move |page, cx| page.awaits(awaited, cx).await)
    }

    /// Writes this into an element, or into what has the keyboard on the page. Gives where the element is.
    pub fn write_for_agent(
        &mut self,
        at: &AgentTab,
        element: Option<String>,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Done<Option<Spot>>> {
        self.for_agent(at, cx, async move |page, cx| {
            let mut spot = None;
            if let Some(name) = element {
                let (found, focused) = page.takes_keyboard(&name, true, cx).await?;
                if focused == Focused::No {
                    return Err(Failure::not_focused(&name));
                }
                spot = Some(found);
            }
            page.inputs(input::write(&text), cx).await?;
            Ok(spot)
        })
    }

    /// Presses a key there. An element that does not take the keyboard is no reason not to.
    pub fn press_for_agent(
        &mut self,
        at: &AgentTab,
        element: Option<String>,
        key: String,
        cx: &mut Context<Self>,
    ) -> Task<Done<Option<Spot>>> {
        self.for_agent(at, cx, async move |page, cx| {
            let spot = match element {
                Some(name) => Some(page.takes_keyboard(&name, false, cx).await?.0),
                None => None,
            };
            page.inputs(input::press(&key), cx).await?;
            Ok(spot)
        })
    }

    /// Turns the wheel over an element, or over the middle of what is in view. Gives where.
    pub fn scroll_for_agent(
        &mut self,
        at: &AgentTab,
        element: Option<String>,
        (across, down): (f64, f64),
        cx: &mut Context<Self>,
    ) -> Task<Done<Spot>> {
        self.for_agent(at, cx, async move |page, cx| {
            let spot = match element {
                Some(name) => page.finds(&name, cx).await?,
                None => Spot::read(&page.script(CENTER, cx).await?).unwrap_or_default(),
            };
            page.inputs(input::scroll(spot, across, down), cx).await?;
            Ok(spot)
        })
    }

    /// Runs a function of the agent in the page, with an element if it names one.
    pub fn evaluate(
        &mut self,
        at: &AgentTab,
        function: Function,
        element: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Done<Evaluated>> {
        self.for_agent(at, cx, async move |page, cx| {
            let name = element.unwrap_or_default();
            let element = match name.is_empty() {
                true => None,
                false => Some(page.element(&name, cx)?),
            };
            let (method, params) = function.tries();
            let mistake = Function::mistake(&page.call(method, params, cx).await?);
            let evaluated = match mistake {
                Some(mistake) => Err(mistake),
                None => {
                    let script = function.script(element.as_ref());
                    let told = page.script_or_why(&script, cx).await?;
                    told.map_err(|says| NotEvaluated::threw(&says))
                        .and_then(|told| Evaluated::read(&told))
                }
            };
            evaluated.map_err(|why| match why {
                NotEvaluated::Gone => Failure::stale(&name),
                NotEvaluated::Threw(says) => Failure::threw(says),
            })
        })
    }

    /// No more than `most` of each.
    pub fn logs(&mut self, at: &AgentTab, most: usize, cx: &mut Context<Self>) -> Task<Done<Logs>> {
        self.for_agent(at, cx, async move |page, cx| {
            let console = page.update(cx, |tabs, _| {
                let console = tabs.pages.console(&page.at);
                console
                    .map(|console| console.last(most))
                    .unwrap_or_default()
            })?;
            let told = page.script(NETWORK, cx).await?;
            let network = Loaded::last(&told, most);
            Ok(Logs { console, network })
        })
    }

    pub fn click_for_agent(
        &mut self,
        at: &AgentTab,
        element: String,
        click: Click,
        writes: Writes,
        cx: &mut Context<Self>,
    ) -> Task<Done<Spot>> {
        self.for_agent(at, cx, async move |page, cx| {
            let spot = page.finds(&element, cx).await?;
            page.presses(click.at(spot), &writes, cx).await?;
            Ok(spot)
        })
    }

    pub fn hover_for_agent(
        &mut self,
        at: &AgentTab,
        element: String,
        cx: &mut Context<Self>,
    ) -> Task<Done<Spot>> {
        self.for_agent(at, cx, async move |page, cx| {
            let spot = page.finds(&element, cx).await?;
            page.inputs(input::hover(spot), cx).await?;
            Ok(spot)
        })
    }

    /// Drags one element to another. Gives where both are.
    pub fn drag_for_agent(
        &mut self,
        at: &AgentTab,
        (source, target): (String, String),
        writes: Writes,
        cx: &mut Context<Self>,
    ) -> Task<Done<(Spot, Spot)>> {
        self.for_agent(at, cx, async move |page, cx| {
            let both = page.update(cx, |tabs, _| {
                let source = tabs.pages.element(&page.at, &source);
                source.zip(tabs.pages.element(&page.at, &target))
            })?;
            let both = both.ok_or_else(|| Failure::stale(&format!("{source}/{target}")))?;
            let from = page.ready(&source, &both.0, false, cx).await?;
            let to = page.ready(&target, &both.1, false, cx).await?;
            page.presses(input::drag(from, to), &writes, cx).await?;
            Ok((from, to))
        })
    }

    /// Puts a text into a field, in the place of the one there.
    pub fn fill_for_agent(
        &mut self,
        at: &AgentTab,
        element: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Done<()>> {
        let script = move |element: &SeenElement| element.fill(&text);
        self.change_for_agent(at, element, script, cx)
    }

    /// Chooses what has this value in a list.
    pub fn select_for_agent(
        &mut self,
        at: &AgentTab,
        element: String,
        value: String,
        cx: &mut Context<Self>,
    ) -> Task<Done<()>> {
        let script = move |element: &SeenElement| element.select(&value);
        self.change_for_agent(at, element, script, cx)
    }

    fn change_for_agent(
        &mut self,
        at: &AgentTab,
        name: String,
        script: impl FnOnce(&SeenElement) -> String + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Done<()>> {
        self.for_agent(at, cx, async move |page, cx| {
            let element = page.element(&name, cx)?;
            let told = page.script(&script(&element), cx).await?;
            match SeenElement::changed(&told) {
                Used::Done(()) => Ok(()),
                Used::Gone | Used::TooLate => Err(Failure::stale(&name)),
            }
        })
    }
}

impl Page {
    async fn awaits(&self, awaited: Awaited, cx: &mut AsyncApp) -> Result<Came, Failure> {
        let said = |text: Option<String>| text.filter(|text| !text.is_empty());
        let (text, url) = (said(awaited.text), said(awaited.url));
        if text.is_none() && url.is_none() {
            return Err(Failure::unsupported("browser_wait requires text or url"));
        }
        let executor = cx.background_executor().clone();
        let end = executor.now() + awaited.patience.unwrap_or(WAITS);
        loop {
            if let Some(url) = &url {
                let is_there = self.update(cx, |tabs, id| {
                    let browser = tabs.get(id);
                    browser.is_some_and(|browser| browser.address.as_str().contains(url))
                })?;
                if is_there {
                    return Ok(Came::Url);
                }
            }
            if let Some(text) = &text {
                let shown = self.script(TEXT, cx).await?;
                if shown.as_str().is_some_and(|shown| shown.contains(text)) {
                    return Ok(Came::Text);
                }
            }
            executor.timer(NEXT_LOOK).await;
            if executor.now() >= end {
                break;
            }
        }
        Err(Failure::late(match (text, url) {
            (Some(text), _) => format!("Timed out waiting for browser text: {text}"),
            (None, url) => format!(
                "Timed out waiting for browser URL: {}",
                url.unwrap_or_default()
            ),
        }))
    }

    /// An element that the agent has seen since the page went somewhere.
    pub(super) fn element(&self, name: &str, cx: &mut AsyncApp) -> Result<SeenElement, Failure> {
        let element = self.update(cx, |tabs, _| tabs.pages.element(&self.at, name))?;
        element.ok_or_else(|| Failure::stale(name))
    }

    /// Waits until it can be used, and brings it into view.
    async fn ready(
        &self,
        name: &str,
        element: &SeenElement,
        writes: bool,
        cx: &mut AsyncApp,
    ) -> Result<Spot, Failure> {
        let told = self.script(&element.wait(writes), cx).await?;
        match SeenElement::found(&told) {
            Used::Done(spot) => Ok(spot),
            Used::Gone => Err(Failure::stale(name)),
            Used::TooLate => Err(Failure::not_ready(name)),
        }
    }

    async fn finds(&self, name: &str, cx: &mut AsyncApp) -> Result<Spot, Failure> {
        let element = self.element(name, cx)?;
        self.ready(name, &element, false, cx).await
    }

    async fn takes_keyboard(
        &self,
        name: &str,
        writes: bool,
        cx: &mut AsyncApp,
    ) -> Result<(Spot, Focused), Failure> {
        let element = self.element(name, cx)?;
        let spot = self.ready(name, &element, writes, cx).await?;
        let told = self.script(&element.focus(), cx).await?;
        match SeenElement::focused(&told) {
            Used::Done(focused) => Ok((spot, focused)),
            Used::Gone | Used::TooLate => Err(Failure::stale(name)),
        }
    }

    async fn inputs(&self, calls: Vec<input::Call>, cx: &mut AsyncApp) -> Result<(), Failure> {
        for (method, params) in calls {
            self.call(method, params, cx).await?;
        }
        Ok(())
    }

    /// Presses with the mouse, but not while the person writes.
    async fn presses(
        &self,
        calls: Vec<input::Call>,
        writes: &Writes,
        cx: &mut AsyncApp,
    ) -> Result<(), Failure> {
        if cx.update(|cx| writes(cx)) {
            return Err(Failure::person_writes());
        }
        // Menus of the page stay open while the person is somewhere else. It also works without.
        let on = json!({ "enabled": true });
        let _ = (self.call("Emulation.setFocusEmulationEnabled", on, cx)).await;
        self.inputs(calls, cx).await
    }

    /// What a script gives. It waits for a promise. Why it failed comes in the words of Electron.
    async fn script_or_why(
        &self,
        script: &str,
        cx: &mut AsyncApp,
    ) -> Result<Result<Value, String>, Failure> {
        let params = json!({
            "expression": script, "awaitPromise": true, "returnByValue": true,
            "allowUnsafeEvalBlockedByCSP": false,
        });
        let mut answer = self.call("Runtime.evaluate", params, cx).await?;
        if let Some(thrown) = answer.get("exceptionDetails") {
            let text = |path: &str| thrown.pointer(path).and_then(Value::as_str);
            let is_late = text("/text").is_some_and(|text| text.contains("(in promise)"));
            let says = text("/exception/description").filter(|_| is_late);
            let says = says.and_then(|says| says.lines().next());
            return Ok(Err(says.unwrap_or(FAILED).into()));
        }
        let value = answer.pointer_mut("/result/value");
        Ok(Ok(value.map(Value::take).unwrap_or_default()))
    }

    pub(super) async fn script(&self, script: &str, cx: &mut AsyncApp) -> Result<Value, Failure> {
        let told = self.script_or_why(script, cx).await?;
        told.map_err(|says| match says == FAILED {
            true => Failure::remote(&format!("Error: {says}")),
            false => Failure::remote(&says),
        })
    }
}

/// When the page wrote it.
pub(crate) fn logged(line: corso_browser_link::ConsoleLine) -> Logged {
    Logged { line, at: now() }
}
