//! What agents do with a page.

use std::time::Duration;

use corso_browser::{AgentTab, AgentWindow, Dialog, DialogKind, Failure, FailureKind};
use corso_browser_link::{CallId, Message, QuestionId, Skipped, View};
use corso_browser_view::{Done, Shot, Turn};
use gpui::Task;
use serde_json::{Value, json};

use super::*;

/// What comes of a command, once it does.
struct Coming<T>(Rc<RefCell<Option<Done<T>>>>);

impl<T> Coming<T> {
    fn is_there(&self) -> bool {
        self.0.borrow().is_some()
    }

    fn done(&self) -> Done<T> {
        self.0.take().expect("it is done")
    }

    fn result(&self) -> Result<T, Failure> {
        self.done().result
    }
}

impl Person {
    fn agent<T: 'static, D: Into<Done<T>> + 'static>(
        &mut self,
        asks: impl FnOnce(&mut BrowserTabs, &AgentTab, &mut Context<BrowserTabs>) -> Task<D>,
    ) -> Coming<T> {
        let coming = Rc::new(RefCell::new(None));
        let (tabs, slot) = (self.tabs.clone(), coming.clone());
        let at = AgentTab {
            id: self.id.clone(),
            window: AgentWindow(1),
        };
        self.driver.update(move |_, cx| {
            let task = tabs.update(cx, |tabs, cx| asks(tabs, &at, cx));
            cx.spawn(async move |_| {
                let done = task.await.into();
                slot.replace(Some(done));
            })
            .detach();
        });
        self.settle();
        Coming(coming)
    }

    fn navigates(&mut self, url: &'static str) -> Coming<()> {
        self.agent(move |tabs, id, cx| tabs.navigate(id, url, cx))
    }

    /// The only call since the last time.
    fn called(&mut self) -> (CallId, String, Value) {
        let calls = self.asked_of_page().into_iter();
        let calls = calls.filter_map(|ask| match ask {
            PageAsk::Call { id, method, params } => Some((id, method, params)),
            _ => None,
        });
        let calls: Vec<_> = calls.collect();
        let [call] = &calls[..] else {
            panic!("{calls:?}");
        };
        call.clone()
    }

    /// Answers the only call, which has to be this one. Gives what it was called with.
    fn answers_call(&mut self, wanted: &str, result: Value) -> Value {
        let (id, method, params) = self.called();
        assert_eq!(method, wanted);
        self.tells(PageTell::Answered {
            id,
            result: Ok(result),
        });
        params
    }

    fn runs(&mut self, value: Value) {
        self.answers_call("Runtime.evaluate", json!({ "result": { "value": value } }));
    }
}

const PAGE: &str = "https://example.com/a";

#[test]
fn an_agent_waits_until_the_page_has_loaded() {
    let mut person = Person::at(None);
    person.asked();
    let went = person.navigates(PAGE);
    person.loads(true);
    let params = person.answers_call("Page.navigate", json!({ "frameId": "f", "loaderId": "l" }));
    assert_eq!(params, json!({ "url": PAGE }));
    person.driver.wait(Duration::from_secs(8));
    assert!(!went.is_there());
    person.loads(false);
    assert_eq!(went.result(), Ok(()));

    // Another place in the same page needs no loading.
    let went = person.navigates("https://example.com/a#b");
    person.loads(true);
    person.answers_call("Page.navigate", json!({ "frameId": "f" }));
    assert_eq!(went.result(), Ok(()));
}

#[test]
fn an_agent_hears_why_a_page_did_not_load() {
    let mut person = Person::at(None);
    person.asked();
    let went = person.navigates(PAGE);
    person.loads(true);
    let refused =
        json!({ "frameId": "f", "loaderId": "l", "errorText": "net::ERR_CONNECTION_REFUSED" });
    person.answers_call("Page.navigate", refused);
    person.tells(PageTell::LoadFailed {
        address: PAGE.into(),
        reason: "ERR_CONNECTION_REFUSED".into(),
        number: -102,
    });
    person.loads(false);
    let failure = went.result().unwrap_err();
    assert_eq!(failure.kind, FailureKind::Other);
    let says = format!("Error: ERR_CONNECTION_REFUSED (-102) loading '{PAGE}'");
    assert!(failure.says.ends_with(&says), "{failure:?}");

    // The page is still one that can go somewhere.
    let went = person.navigates(PAGE);
    person.loads(true);
    person.answers_call("Page.navigate", json!({ "frameId": "f", "loaderId": "m" }));
    person.loads(false);
    assert_eq!(went.result(), Ok(()));

    // A file to save takes the place of a page.
    let went = person.navigates(PAGE);
    person.answers_call("Page.navigate", json!({ "errorText": "net::ERR_ABORTED" }));
    let failure = went.result().unwrap_err();
    let says = format!("Error: ERR_ABORTED (-3) loading '{PAGE}'");
    assert!(failure.says.ends_with(&says), "{failure:?}");
}

#[test]
fn an_agent_gets_only_to_the_web() {
    let mut person = Person::at(None);
    person.asked();
    for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,a",
    ] {
        let failure = person.navigates(url).result().unwrap_err();
        assert_eq!(failure.kind, FailureKind::Denied);
        assert_eq!(
            failure.says,
            "Browser navigation only supports http and https URLs."
        );
    }
    assert_eq!(person.asked_of_page(), []);
}

#[test]
fn an_agent_goes_only_where_the_page_has_been() {
    let mut person = Person::at(None);
    person.asked();
    let turns = |person: &mut Person, turn| {
        let done = person.agent(move |tabs, id, cx| tabs.turn(id, turn, cx));
        (
            done.result().map_err(|failure| failure.says),
            person.asked_of_page(),
        )
    };
    let refused = |says: &str| (Err(says.into()), vec![]);
    let (back, asked) = turns(&mut person, Turn::Back);
    assert_eq!(asked, [PageAsk::HearConsole]);
    assert_eq!((back, vec![]), refused("There is nothing to go back to."));
    let forward = turns(&mut person, Turn::Forward);
    assert_eq!(forward, refused("There is nothing to go forward to."));
    // It does not wait for any of these.
    person.loads(true);
    person.loads(false);
    assert_eq!(
        turns(&mut person, Turn::Back),
        (Ok(()), vec![PageAsk::Back])
    );
    let reload = vec![PageAsk::Reload { anew: false }];
    assert_eq!(turns(&mut person, Turn::Reload), (Ok(()), reload));
}

fn says(text: &str, asks: bool) -> PageTell {
    PageTell::Says {
        question: QuestionId(7),
        message: Message {
            text: text.into(),
            asks,
        },
    }
}

#[test]
fn nobody_is_asked_what_a_page_says_to_an_agent() {
    let mut person = Person::at(None);
    person.asked();
    let went = person.navigates(PAGE);
    let (id, ..) = person.called();
    for (asks, yes) in [(false, true), (true, false)] {
        person.tells(says("Hello", asks));
        let question = QuestionId(7);
        assert_eq!(person.asked_of_page(), [PageAsk::Answer { question, yes }]);
    }
    let skipped = Skipped::Prompt {
        text: "Name?".into(),
        given: "Ada".into(),
    };
    person.tells(PageTell::Skipped { skipped });
    let skipped = Skipped::Leaving;
    person.tells(PageTell::Skipped { skipped });
    let result = Ok(json!({ "frameId": "f" }));
    person.tells(PageTell::Answered { id, result });
    let done = went.done();
    assert_eq!(done.result, Ok(()));
    let told = |dialog: &Dialog| (dialog.kind, dialog.text.clone(), dialog.given.clone());
    let dialogs: Vec<_> = done.dialogs.iter().map(told).collect();
    let none = || Some(String::new());
    assert_eq!(
        dialogs,
        [
            (DialogKind::Alert, "Hello".into(), none()),
            (DialogKind::Confirm, "Hello".into(), none()),
            (DialogKind::Prompt, "Name?".into(), Some("Ada".into())),
            (DialogKind::Leaving, String::new(), none()),
        ]
    );
    // From now on the person is asked again.
    person.tells(says("Hello", true));
    assert_eq!(person.asked_of_page(), []);
}

#[test]
fn an_agent_gives_a_page_its_size() {
    let mut person = Person::at(None);
    person.asked();
    let resizes = |person: &mut Person| {
        person.agent(|tabs, id, cx| {
            let resized = tabs.resize_for_agent(id, (300, 200), cx);
            cx.spawn(async move |_, _| Done::from(resized.await))
        })
    };
    let resized = resizes(&mut person);
    let tabs = person.tabs.clone();
    let viewport = person.driver.update(|_, cx| {
        let tab = tabs.read(cx).get(&BrowserId("tab".into()));
        tab.map(|tab| tab.viewport)
    });
    let fixed = Viewport::Fixed {
        width: 300,
        height: 200,
    };
    assert_eq!(viewport, Some(fixed));
    let asked = person.asked_of_page();
    let has_size = |ask: &PageAsk| {
        matches!(
            ask,
            PageAsk::Resize {
                view: View {
                    width: 300,
                    height: 200,
                    ..
                }
            }
        )
    };
    assert!(asked.iter().any(has_size), "{asked:?}");
    let Some(PageAsk::Call { id, .. }) = asked.last().cloned() else {
        panic!("{asked:?}");
    };
    // The page is not there yet.
    let value = |size: Value| Ok(json!({ "result": { "value": size } }));
    let result = value(json!([800, 564]));
    person.tells(PageTell::Answered { id, result });
    assert!(!resized.is_there());
    person.runs(json!([300, 200]));
    assert_eq!(resized.result(), Ok(()));

    let resized = resizes(&mut person);
    person.driver.wait(Duration::from_secs(6));
    let failure = resized.result().unwrap_err();
    assert_eq!((failure.kind, failure.again), (FailureKind::TooLate, false));
}

fn png(color: [u8; 4]) -> String {
    use base64::Engine as _;
    let picture = image::RgbaImage::from_pixel(4, 2, image::Rgba(color));
    let mut png = io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    base64::prelude::BASE64_STANDARD.encode(png.into_inner())
}

impl Person {
    fn shoots(&mut self, is_full: bool) -> Coming<Shot> {
        self.agent(move |tabs, id, cx| tabs.shoot(id, is_full, cx))
    }
}

#[test]
fn an_agent_sees_a_page_once_there_is_something_on_it() {
    let mut person = Person::at(None);
    person.asked();
    let shot = person.shoots(false);
    // The next one waits for this one.
    let next = person.shoots(true);
    person.runs(Value::Null);
    let capture = "Page.captureScreenshot";
    let params = person.answers_call(capture, json!({ "data": png([0; 4]) }));
    assert_eq!(params, json!({ "format": "png" }));
    person.driver.wait(Duration::from_millis(250));
    assert!(!shot.is_there());
    let red = png([255, 0, 0, 255]);
    person.answers_call(capture, json!({ "data": red }));
    let wanted = Shot {
        png: red.clone(),
        width: 4,
        height: 2,
    };
    assert_eq!(shot.result(), Ok(wanted));

    person.runs(Value::Null);
    let size = json!({ "cssContentSize": { "width": 799.5, "height": 900 } });
    person.answers_call("Page.getLayoutMetrics", size);
    for (y, height) in [(0, 564), (564, 336)] {
        let params = person.answers_call(capture, json!({ "data": red }));
        let clip = json!({ "x": 0, "y": y, "width": 800, "height": height, "scale": 1 });
        assert_eq!(params["clip"], clip);
        assert_eq!(params["captureBeyondViewport"], json!(true));
    }
    let shot = next.result().unwrap();
    assert_eq!((shot.width, shot.height), (800, 900));
}

#[test]
fn an_agent_waits_five_seconds_for_a_picture() {
    let mut person = Person::at(None);
    person.asked();
    let shot = person.shoots(false);
    person.driver.wait(Duration::from_secs(6));
    let failure = shot.result().unwrap_err();
    assert_eq!(failure, Failure::nothing_drawn());
    // The next one is not held up by that.
    person.asked();
    person.shoots(false);
    person.runs(Value::Null);
}

#[test]
fn a_tab_that_closes_ends_what_an_agent_does() {
    let mut person = Person::at(None);
    person.asked();
    let shot = person.shoots(false);
    let (tabs, id) = (person.tabs.clone(), person.id.clone());
    person
        .driver
        .update(|_, cx| tabs.update(cx, |tabs, cx| tabs.close(&id, cx)));
    person.settle();
    assert_eq!(shot.result(), Err(Failure::tab_closed(&person.id)));
}
