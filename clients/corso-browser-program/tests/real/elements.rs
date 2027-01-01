//! What agents do with the elements of a page.

use corso_browser::{
    AgentWindow, Click, Focused, SeenElement, SeenElements, Snapshot, Spot, Used, input, snapshot,
};
use serde_json::{Value, json};

use super::Tab;

const PAGE: &str = "<!doctype html><title>Agents</title>
<style>
    body { margin: 0; height: 3000px; }
    #far { position: absolute; top: 2000px; }
    #below { position: absolute; top: 1000px; left: 0; width: 80px; height: 20px; }
    #over { position: absolute; top: 1000px; left: 0; width: 80px; height: 20px; background: #fff; }
</style>
<h1 style='font-size:10px;margin:0'>Shop</h1>
<label>Name <input id='name' value='A'></label>
<button id='far' onclick='window.bought = event.isTrusted'>Buy</button>
<button id='below'>Below</button><div id='over'></div>
<select aria-label='Size'><option value='s'>Small</option><option value='l'>Large</option></select>
<input type='file' aria-label='Picture'>
<button hidden>Hidden</button><button disabled>Off</button>
<div contenteditable aria-label='Note' role='textbox'>Old</div>
<script>
    window.heard = [];
    for (const kind of ['input', 'change']) {
        addEventListener(kind, (event) => heard.push(kind + ' ' + event.target.value));
    }
</script>";

/// Ends once the page has painted something.
const PAINTED: &str = "new Promise((done) => new PerformanceObserver(() => done(true))
    .observe({ type: 'paint', buffered: true }))";

struct Read {
    tab: Tab,
    text: String,
    seen: SeenElements,
}

impl Read {
    fn new(name: &str) -> Self {
        let mut tab = Tab::with(name, PAGE);
        // Until a page has painted, Chromium drops each key and click for it, but not text. So does the one in Paseo.
        tab.script(PAINTED);
        let (snapshot, seen) = Snapshot::read(&tab.script(&snapshot(AgentWindow(1))));
        let text = snapshot.text;
        Self { tab, text, seen }
    }

    /// The element on the line with these words.
    fn element(&self, says: &str) -> SeenElement {
        let line = self.text.lines().find(|line| line.contains(says));
        let line = line.unwrap_or_else(|| panic!("no {says} in\n{}", self.text));
        let name = line
            .split_once("ref=")
            .expect("a name")
            .1
            .trim_end_matches(']');
        self.seen.get(name, AgentWindow(1)).expect("an element")
    }

    fn finds(&mut self, element: &SeenElement, writes: bool) -> Used<Spot> {
        SeenElement::found(&self.tab.script(&element.wait(writes)))
    }

    fn inputs(&mut self, calls: Vec<input::Call>) {
        for (method, params) in calls {
            self.tab.call(method, params);
        }
    }
}

#[test]
#[ignore = "needs the program with Chromium"]
fn an_agent_reads_what_is_on_a_page() {
    let read = Read::new("agents-snapshot");
    for part in [
        "heading \"Shop\"",
        "button \"Buy\"",
        "Picture",
        "Note",
        "Size",
    ] {
        assert!(read.text.contains(part), "no {part} in\n{}", read.text);
    }
    assert!(!read.text.contains("Hidden"), "{}", read.text);
}

#[test]
#[ignore = "needs the program with Chromium"]
fn an_agent_clicks_as_a_person_does() {
    let mut read = Read::new("agents-click");
    let buy = read.element("\"Buy\"");
    // It is far below, and comes into view.
    let Used::Done(spot) = read.finds(&buy, false) else {
        panic!("not found");
    };
    assert!(spot.y > 0. && spot.y < 100., "{spot:?}");
    read.inputs(Click::default().at(spot));
    assert_eq!(read.tab.script("window.bought"), json!(true));
    let below = read.element("\"Below\"");
    assert_eq!(read.finds(&below, false), Used::TooLate);
}

#[test]
#[ignore = "needs the program with Chromium"]
fn an_agent_writes_into_fields() {
    let mut read = Read::new("agents-write");
    let name = read.element("textbox \"Name");
    let told = read.tab.script(&name.fill("B"));
    assert_eq!(SeenElement::changed(&told), Used::Done(()));
    let heard = |read: &mut Read| read.tab.script("heard.splice(0)");
    assert_eq!(heard(&mut read), json!(["input B", "change B"]));
    // Behind what is there.
    assert!(matches!(read.finds(&name, true), Used::Done(_)));
    let focused = read.tab.script(&name.focus());
    assert_eq!(SeenElement::focused(&focused), Used::Done(Focused::Yes));
    read.inputs(input::write("C"));
    read.inputs(input::press("d"));
    assert_eq!(heard(&mut read), json!(["input BC", "input BCd"]));

    let note = read.element("Note");
    read.tab.script(&note.focus());
    read.inputs(input::write("er"));
    let text = "document.querySelector('[contenteditable]').textContent";
    assert_eq!(read.tab.script(text), json!("Older"));

    heard(&mut read);
    let size = read.element("Size");
    let told = read.tab.script(&size.select("l"));
    assert_eq!(SeenElement::changed(&told), Used::Done(()));
    assert_eq!(heard(&mut read), json!(["input l", "change l"]));
}

#[test]
#[ignore = "needs the program with Chromium"]
fn an_element_that_became_another_one_is_gone() {
    let mut read = Read::new("agents-gone");
    let buy = read.element("\"Buy\"");
    read.tab
        .script("document.getElementById('far').textContent = 'Delete all'");
    assert_eq!(read.finds(&buy, false), Used::Gone);
    let told = read.tab.script(&buy.focus());
    assert_eq!(SeenElement::focused(&told), Used::Gone);
    let name = read.element("textbox \"Name");
    read.tab.script("document.getElementById('name').remove()");
    let told = read.tab.script(&name.fill("B"));
    assert_eq!(SeenElement::changed(&told), Used::Gone);
}

/// Pages do not get to files any other way.
#[test]
#[ignore = "needs the program with Chromium"]
fn an_agent_gives_a_page_a_file() {
    let mut read = Read::new("agents-upload");
    let file = read.tab.data.join("note.txt");
    std::fs::write(&file, "Hello").unwrap();
    let field = read.element("Picture").expression();
    let find = json!({ "expression": field, "returnByValue": false });
    let found = read.tab.call("Runtime.evaluate", find);
    let object = &found["result"]["objectId"];
    let told = read
        .tab
        .call("DOM.describeNode", json!({ "objectId": object }));
    let node: &Value = &told["node"]["backendNodeId"];
    let give = json!({ "backendNodeId": node, "files": [file] });
    read.tab.call("DOM.setFileInputFiles", give);
    let text = "document.querySelector('[type=file]').files[0].text()";
    assert_eq!(read.tab.script(text), json!("Hello"));
}

/// In Paseo, each window has a page of its own.
#[test]
#[ignore = "needs the program with Chromium"]
fn what_one_window_reads_changes_nothing_for_another() {
    let mut read = Read::new("agents-windows");
    let buy = read.element("\"Buy\"");
    let before = "document.body.prepend(document.getElementById('far').cloneNode(true))";
    read.tab.script(before);
    let other = AgentWindow(2);
    let (_, seen) = Snapshot::read(&read.tab.script(&snapshot(other)));
    // The first button is another one now, and looks the same.
    let new = seen.get("@e1", other).expect("an element");
    let is_first = |element: &SeenElement| {
        let element = element.expression();
        format!("{element} === document.querySelector('button')")
    };
    assert_eq!(read.tab.script(&is_first(&new)), json!(true));
    assert_eq!(read.tab.script(&is_first(&buy)), json!(false));
    assert!(matches!(read.finds(&buy, false), Used::Done(_)));
}
