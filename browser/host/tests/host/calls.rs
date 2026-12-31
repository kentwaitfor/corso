//! What the app calls of Chromium itself.

use corso_browser_link::{CallId, PageAsk, PageId, PageTell, View};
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
