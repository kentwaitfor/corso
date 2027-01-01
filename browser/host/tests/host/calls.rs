//! What the app calls of Chromium itself.

use corso_browser_link::{CallId, Level, PageAsk, PageId, PageTell, View};
use serde_json::{Value, json};

use crate::program::{Program, VIEW, serve};

const ONE: PageId = PageId(1);

/// Red at the top, and blue far below what is in view. Its ground is clear.
const PAGE: &str = "<!doctype html><title>Long</title><body style='margin:0;height:2000px'>
<div style='width:100px;height:100px;background:#f00'></div>
<div style='position:absolute;top:1900px;width:100px;height:100px;background:#00f'></div>";

fn call(program: &mut Program, number: u32, method: &str, params: Value) -> Result<Value, String> {
    let asked = CallId(number);
    let method = method.to_owned();
    let what = method.clone();
    program.of(
        ONE,
        PageAsk::Call {
            id: asked,
            method,
            params,
        },
    );
    program.wait_of(ONE, &what, |tell| match tell {
        PageTell::Answered { id, result } if *id == asked => Some(result.clone()),
        _ => None,
    })
}

/// The size of a picture and its color at these places. The page itself reads it.
fn read(program: &mut Program, answer: &Value, places: &[(u32, u32)]) -> Value {
    let png = answer["data"].as_str().unwrap();
    let places = json!(places);
    let script = format!(
        "(async () => {{
            const picture = new Image();
            picture.src = 'data:image/png;base64,{png}';
            await picture.decode();
            const canvas = new OffscreenCanvas(picture.width, picture.height);
            const context = canvas.getContext('2d');
            context.drawImage(picture, 0, 0);
            const at = ([x, y]) => [...context.getImageData(x, y, 1, 1).data];
            return [picture.width, picture.height, ...{places}.map(at)];
        }})()"
    );
    program.run(ONE, &script).unwrap()
}

#[test]
fn a_call_brings_what_chromium_gives_or_why_not() {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(PAGE)));
    let metrics = call(&mut program, 1, "Page.getLayoutMetrics", json!({})).unwrap();
    assert_eq!(metrics["cssContentSize"]["height"], json!(2000));
    let failure = call(&mut program, 2, "Page.nothing", json!({})).unwrap_err();
    assert!(failure.contains("wasn't found"), "{failure}");
    // The numbers of scripts and of calls do not mix.
    assert_eq!(program.run(ONE, "document.title"), Ok("Long".into()));
}

#[test]
fn the_view_and_what_is_below_it_become_pictures() {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(PAGE)));
    let double = View { scale: 2., ..VIEW };
    program.of(ONE, PageAsk::Resize { view: double });
    program.see(ONE, "twice as many points", |picture| {
        picture.width == VIEW.width * 2
    });
    let shot = "Page.captureScreenshot";
    let (red, blue, clear) = ([255, 0, 0, 255], [0, 0, 255, 255], [0; 4]);
    let view = call(&mut program, 1, shot, json!({ "format": "png" })).unwrap();
    let seen = read(&mut program, &view, &[(199, 199), (201, 201)]);
    assert_eq!(seen, json!([800, 600, red, clear]));

    // Chromium has no more than the size of the view at a time, and would repeat that. The page keeps its place and its
    // measures.
    let clip = json!({ "x": 0, "y": 1800, "width": 400, "height": 200, "scale": 1 });
    let end = json!({ "format": "png", "captureBeyondViewport": true, "clip": clip });
    let end = call(&mut program, 2, shot, end).unwrap();
    let seen = read(&mut program, &end, &[(10, 190), (10, 210), (700, 210)]);
    assert_eq!(seen, json!([800, 400, clear, blue, clear]));
    let measures = "[scrollY, innerHeight]";
    assert_eq!(program.run(ONE, measures), Ok(json!([0, 300])));
}

#[test]
fn a_page_goes_where_it_is_called_or_says_why_not() {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(PAGE)));
    let go = "Page.navigate";
    let there = format!("http://127.0.0.1:{}/there", serve("<title>There</title>"));
    let went = call(&mut program, 1, go, json!({ "url": there })).unwrap();
    assert_eq!(went.get("errorText"), None);
    program.becomes(ONE, "document.title", "There");

    let nowhere = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let nowhere = format!("http://{nowhere}/");
    let failed = call(&mut program, 2, go, json!({ "url": nowhere })).unwrap();
    assert_eq!(failed["errorText"], json!("net::ERR_CONNECTION_REFUSED"));

    // Not even this way does a page get to the files of the machine.
    let file = json!({ "url": "file:///etc/hostname" });
    let refused = call(&mut program, 3, go, file).unwrap();
    assert_eq!(refused["errorText"], json!("net::ERR_ABORTED"));
}

#[test]
fn the_app_hears_the_console_only_from_when_it_wants_to() {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(PAGE)));
    program.run(ONE, "console.log('before')").unwrap();
    program.of(ONE, PageAsk::HearConsole);
    let all = "console.debug('a'); console.log('b', 1); console.warn('c'); console.error('d')";
    program.run(ONE, all).unwrap();
    use Level::{Error, Info, Verbose, Warning};
    for (level, text) in [(Verbose, "a"), (Info, "b 1"), (Warning, "c"), (Error, "d")] {
        let line = program.wait_of(ONE, "a line", |tell| match tell {
            PageTell::Console { line } => Some(line.clone()),
            _ => None,
        });
        assert_eq!((line.level, line.text.as_str()), (level, text));
    }
}

/// A field that says what happens to it.
const FIELD: &str = "<!doctype html><title>Field</title><body style='margin:0;padding-top:60px'>Name
<input style='position:absolute;left:0;top:0;width:200px;height:50px'>
<script>
    const heard = [];
    for (const kind of ['mousemove', 'mousedown', 'click', 'dblclick', 'keydown', 'keypress', 'keyup', 'wheel']) {
        addEventListener(kind, (event) => heard.push(
            [kind, event.key ?? event.deltaY ?? event.button, event.isTrusted, event.shiftKey].join(' ')));
    }
</script>";

/// Ends once the page has painted its text.
const PAINTED: &str = "new Promise((done) => new PerformanceObserver((list) =>
    list.getEntriesByName('first-contentful-paint').length && done(true)
).observe({ type: 'paint', buffered: true }))";

/// As an agent does it, while nobody uses the window of the page.
#[test]
fn a_page_is_pressed_and_written_in_without_a_person() {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(FIELD)));
    // Until then, Chromium drops each key and click for the page, but not text. So does the one in Paseo.
    assert_eq!(program.run(ONE, PAINTED), Ok(json!(true)));
    let heard = "heard.splice(0)";
    let (mouse, key) = ("Input.dispatchMouseEvent", "Input.dispatchKeyEvent");
    let on = json!({ "enabled": true });
    call(&mut program, 1, "Emulation.setFocusEmulationEnabled", on).unwrap();
    let at = |kind: &str| {
        json!({
            "type": kind, "x": 20, "y": 20, "button": "left", "clickCount": 1, "modifiers": 8,
            "buttons": if kind == "mousePressed" { 1 } else { 0 },
        })
    };
    let moved = json!({ "type": "mouseMoved", "x": 20, "y": 20, "button": "none", "modifiers": 8 });
    call(&mut program, 2, mouse, moved).unwrap();
    call(&mut program, 3, mouse, at("mousePressed")).unwrap();
    call(&mut program, 4, mouse, at("mouseReleased")).unwrap();
    let clicked = [
        "mousemove 0 true true",
        "mousedown 0 true true",
        "click 0 true true",
    ];
    assert_eq!(program.run(ONE, heard), Ok(json!(clicked)));
    let field = "document.querySelector('input')";
    let is_in = format!("document.activeElement === {field}");
    assert_eq!(program.run(ONE, &is_in), Ok(json!(true)));

    call(
        &mut program,
        5,
        "Input.insertText",
        json!({ "text": "Hällo" }),
    )
    .unwrap();
    let event = |kind: &str| json!({ "type": kind, "windowsVirtualKeyCode": 0x41, "code": "KeyA", "key": "a", "modifiers": 0 });
    call(&mut program, 6, key, event("rawKeyDown")).unwrap();
    let mut letter = event("char");
    letter["text"] = "a".into();
    letter["unmodifiedText"] = "a".into();
    call(&mut program, 7, key, letter).unwrap();
    call(&mut program, 8, key, event("keyUp")).unwrap();
    program.becomes(ONE, &format!("{field}.value"), "Hälloa");
    let typed = [
        "keydown a true false",
        "keypress a true false",
        "keyup a true false",
    ];
    assert_eq!(program.run(ONE, heard), Ok(json!(typed)));

    let wheel = json!({ "type": "mouseWheel", "x": 20, "y": 100, "deltaX": 0, "deltaY": 40 });
    call(&mut program, 9, mouse, wheel).unwrap();
    program.becomes(ONE, "heard.join()", "wheel 40 true false");
}

/// So an agent hears what is wrong with its function, before anything of it does something.
#[test]
fn chromium_says_what_is_wrong_with_a_script_and_changes_nothing() {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(PAGE)));
    let mut tries = |number: u32, script: &str| {
        let params = json!({ "expression": script, "throwOnSideEffect": true, "timeout": 1000 });
        let told = call(&mut program, number, "Runtime.evaluate", params).unwrap();
        let thrown = told.pointer("/exceptionDetails/exception/description");
        thrown.map(|says| says.as_str().unwrap().to_owned())
    };
    assert_eq!(tries(1, "(() => document.title = 'Other')"), None);
    let wrong = |says: &str| Some(format!("SyntaxError: {says}"));
    assert_eq!(tries(2, "(() => { )"), wrong("Unexpected token ')'"));
    assert_eq!(tries(3, "(1"), wrong("Unexpected end of input"));
    // Thrown by the script itself.
    let own = tries(4, "(() => { throw new SyntaxError('Own') })()").unwrap();
    assert!(own.starts_with("SyntaxError: Own\n    at "), "{own}");
    tries(5, "(document.title = 'Other')");
    assert_eq!(program.run(ONE, "document.title"), Ok("Long".into()));
}
