//! What agents run in a page.

use std::net::TcpListener;
use std::time::{Duration, Instant};

use corso_browser::logs::NETWORK;
use corso_browser::{Evaluated, Function, Heard, Loaded, NotEvaluated};
use corso_browser_link::{CallId, PageAsk};
use serde_json::{Value, json};

use super::{Tab, serve_page, sleep};

impl Tab {
    /// With this page, once it is there.
    pub fn with(name: &str, page: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap().to_string();
        serve_page(listener, page);
        let mut tab = Self::at(name, &at);
        tab.becomes("the page", |tab| {
            tab.now().title == "Agents" && !tab.now().is_loading
        });
        tab
    }

    pub fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.id.clone();
        let asked = CallId(1);
        let method = method.to_owned();
        let what = method.clone();
        let ask = PageAsk::Call {
            id: asked,
            method,
            params,
        };
        self.pages.ask(&id, ask);
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            assert!(Instant::now() < end, "no answer to {what}");
            match self.told.try_recv().map(|told| self.pages.hear(told)) {
                Ok(Heard::Answered(_, answer)) => return answer.unwrap(),
                Ok(_) => {}
                Err(_) => sleep(Duration::from_millis(5)),
            }
        }
    }

    pub fn script(&mut self, script: &str) -> Value {
        let params = json!({ "expression": script, "awaitPromise": true, "returnByValue": true });
        let mut told = self.call("Runtime.evaluate", params);
        assert_eq!(told.get("exceptionDetails"), None, "{told}");
        told["result"]["value"].take()
    }

    fn evaluate(&mut self, function: &str) -> Result<Evaluated, NotEvaluated> {
        let function = Function::new(function.into());
        let (method, params) = function.tries();
        if let Some(mistake) = Function::mistake(&self.call(method, params)) {
            return Err(mistake);
        }
        Evaluated::read(&self.script(&function.script(None)))
    }
}

/// It does not let anybody call `eval`.
const PAGE: &str = "<!doctype html><title>Agents</title>
<meta http-equiv='Content-Security-Policy' content=\"script-src 'unsafe-inline'\">
<script>window.count = 5;</script>";

#[test]
#[ignore = "needs the program with Chromium"]
fn a_function_of_an_agent_gives_what_it_returns() {
    let mut tab = Tab::with("agents-evaluate", PAGE);
    let mut gives = |function: &str| tab.evaluate(function).map(|gave| (gave.json, gave.is_cut));
    let good = |json: &str| Ok((json.to_owned(), false));
    assert_eq!(gives("() => count + 1"), good("6"));
    assert_eq!(gives("async () => ({ a: [count] })"), good("{\"a\":[5]}"));
    assert_eq!(gives("() => {}"), good("null"));
    assert_eq!(
        gives("function () { return typeof readFunction }"),
        good("\"undefined\"")
    );
    let bad = |says: &str| Err(NotEvaluated::Threw(says.into()));
    assert_eq!(gives("() => { throw new Error('No') }"), bad("No"));
    assert_eq!(
        gives("5"),
        bad("browser_evaluate input must evaluate to a function.")
    );
    assert_eq!(gives("() => {"), bad("Unexpected token ')'"));
    let (long, is_cut) = gives("() => 'a'.repeat(90000)").unwrap();
    assert_eq!((long.len(), is_cut), (79_003, true));
}

#[test]
#[ignore = "needs the program with Chromium"]
fn an_agent_sees_what_a_page_has_loaded() {
    let mut tab = Tab::with("agents-loaded", PAGE);
    let told = tab.script(NETWORK);
    // The page itself comes last.
    let own = Loaded::last(&told, 50).pop().expect("the page");
    let is = (own.kind.as_deref(), own.method.as_deref(), own.status);
    assert_eq!(is, (Some("navigation"), Some("GET"), Some(200)));
}
