//! Things that are dragged over a page, and files from other programs.

use std::fs;
use std::thread::sleep;
use std::time::{Duration, Instant};

use corso_browser_link::{
    Button, CallId, Cursor, DragPicture, FileDrag, Held, Key, PageAsk, PageId, PageTell, Point,
};
use serde_json::json;

use crate::program::{Program, folder, serve};

const PAGE: &str = "<!doctype html><title>Drag</title>
<style>body { margin: 0; background: green } div, a, input { position: absolute; left: 0; width: 100px; height: 40px }</style>
<div id=from draggable=true style='top:0;background:red'>Carry</div>
<div id=to style='top:100px;background:blue'></div>
<a id=link href='/other' style='top:160px;background:white'>Link</a>
<input style='top:220px'>
<script>
  var heard = [], dropped, effect, overs = 0;
  for (const type of ['dragstart', 'dragleave', 'drop', 'dragend', 'mouseup', 'keydown'])
    addEventListener(type, () => heard.push(type));
  from.addEventListener('dragstart', (event) => event.dataTransfer.setData('text/plain', 'carried'));
  addEventListener('dragend', (event) => { effect = event.dataTransfer.dropEffect });
  to.addEventListener('dragover', (event) => { overs++; event.dataTransfer.dropEffect = want; event.preventDefault() });
  var want = 'move';
  to.addEventListener('drop', async (event) => {
    event.preventDefault();
    dropped = event.dataTransfer.getData('text/plain');
    const files = [...event.dataTransfer.files];
    if (files.length) dropped = await Promise.all(files.map(async (file) => [file.name, await file.text()]));
  });
</script>";

const ONE: PageId = PageId(1);
const LEFT: Held = Held {
    shift: false,
    control: false,
    alt: false,
    platform: false,
    button: Some(Button::Left),
};
const FROM: Point = Point { x: 20., y: 20. };
const TO: Point = Point { x: 20., y: 120. };
const LINK: Point = Point { x: 20., y: 180. };
const INPUT: Point = Point { x: 20., y: 240. };
const GROUND: Point = Point { x: 300., y: 200. };

fn start() -> Program {
    let mut program = Program::start(&[]);
    program.open_fully(ONE, &format!("http://127.0.0.1:{}/", serve(PAGE)));
    program.see(ONE, "the page", |picture| {
        picture.at(300, 200) == [0, 128, 0]
    });
    // On a busy machine, Chromium still drops what comes right after the first picture.
    let end = Instant::now() + Duration::from_secs(20);
    while program.run(ONE, "heard.length") == Ok(json!(0)) {
        assert!(Instant::now() < end, "the page hears nothing");
        button(&mut program, GROUND, true);
        button(&mut program, GROUND, false);
    }
    // Scripts and the mouse come in the same order as they were sent, so nothing of this is left.
    program.run(ONE, "heard = []").unwrap();
    program
}

fn button(program: &mut Program, at: Point, pressed: bool) {
    let ask = PageAsk::Button {
        at,
        button: Button::Left,
        pressed,
        clicks: 1,
        held: if pressed { LEFT } else { Held::default() },
    };
    program.of(ONE, ask);
}

fn go(program: &mut Program, at: Point) {
    program.of(ONE, PageAsk::PointerMoved { at, held: LEFT });
}

/// Until the pointer carries what is there.
fn pick_up(program: &mut Program, from: Point) -> DragPicture {
    let held = Held::default();
    program.of(ONE, PageAsk::PointerMoved { at: from, held });
    button(program, from, true);
    for by in [2., 6., 10., 14.] {
        let at = Point {
            x: from.x + by,
            ..from
        };
        go(program, at);
    }
    let picture = program.wait_of(ONE, "the drag", |tell| match tell {
        PageTell::Carries { picture } => Some(picture.clone()),
        _ => None,
    });
    picture.expect("a picture")
}

fn is_put_down(program: &mut Program) {
    program.wait_of(ONE, "the end", |tell| {
        matches!(tell, PageTell::Carries { picture: None }).then_some(())
    });
}

fn sees_cursor(program: &mut Program, right: Cursor) {
    program.wait_of(ONE, "the cursor", |tell| {
        matches!(tell, PageTell::Cursor { cursor } if *cursor == right).then_some(())
    });
}

#[test]
fn an_element_is_dropped_on_another_one() {
    let mut program = start();
    let picture = pick_up(&mut program, FROM);
    assert_eq!((picture.width, picture.height), (100., 40.));
    assert_eq!(picture.at, FROM);
    go(&mut program, TO);
    button(&mut program, TO, false);
    is_put_down(&mut program);
    program.becomes(ONE, "dropped", "carried");
    program.becomes(ONE, "effect", "move");
    program.becomes(ONE, "heard.join()", "dragstart,drop,dragend");
}

#[test]
fn the_cursor_tells_what_would_happen_and_is_the_old_one_again() {
    let mut program = start();
    program
        .run(ONE, "want = 'copy'; from.style.cursor = 'pointer'")
        .unwrap();
    pick_up(&mut program, FROM);
    go(&mut program, TO);
    sees_cursor(&mut program, Cursor::Copy);
    button(&mut program, TO, false);
    is_put_down(&mut program);
    sees_cursor(&mut program, Cursor::Hand);
    program.becomes(ONE, "effect", "copy");
}

#[test]
fn a_page_hears_of_what_rests_over_it() {
    let mut program = start();
    pick_up(&mut program, FROM);
    go(&mut program, TO);
    program.becomes(ONE, "overs > 2", true);
}

#[test]
fn escape_and_the_outside_end_it_without_a_drop() {
    for is_escape in [true, false] {
        let mut program = start();
        pick_up(&mut program, FROM);
        go(&mut program, TO);
        if is_escape {
            let (key, held) = (Key::named("escape"), LEFT);
            let ask = PageAsk::KeyDown {
                key,
                text: None,
                repeated: false,
                held,
            };
            program.of(ONE, ask);
        } else {
            let outside = Point { x: -20., y: 120. };
            go(&mut program, outside);
            button(&mut program, outside, false);
        }
        is_put_down(&mut program);
        program.becomes(ONE, "effect", "none");
        program.becomes(
            ONE,
            "heard.includes('drop') || heard.includes('keydown')",
            false,
        );
        // The next one works.
        pick_up(&mut program, FROM);
        go(&mut program, TO);
        button(&mut program, TO, false);
        program.becomes(ONE, "dropped", "carried");
    }
}

#[test]
fn text_moves_into_a_field() {
    let mut program = start();
    pick_up(&mut program, FROM);
    go(&mut program, INPUT);
    button(&mut program, INPUT, false);
    program.becomes(ONE, "document.querySelector('input').value", "carried");
}

/// In Paseo nothing that is dropped takes the page away.
#[test]
fn a_page_stays_when_it_wants_no_link_or_file() {
    let mut program = start();
    let file = folder().join("note.txt");
    fs::write(&file, "x").ok();
    pick_up(&mut program, LINK);
    go(&mut program, GROUND);
    button(&mut program, GROUND, false);
    is_put_down(&mut program);
    let files = vec![file];
    let drags = [
        FileDrag::Enter { at: GROUND, files },
        FileDrag::Drop { at: GROUND },
    ];
    for drag in drags {
        program.of(ONE, PageAsk::DragFiles { drag });
    }
    sleep(Duration::from_millis(500));
    assert_eq!(program.run(ONE, "location.pathname"), Ok(json!("/")));
    let leaves =
        |tell: &PageTell| matches!(tell, PageTell::Leaves { address } if !address.ends_with('/'));
    assert!(!program.now(ONE, leaves), "it wanted to go");
}

#[test]
fn a_page_reads_the_files_that_it_gets() {
    let mut program = start();
    let folder = folder();
    let files = ["one.txt", "ö two.txt"].map(|name| folder.join(name));
    for file in &files {
        fs::write(file, "text").unwrap();
    }
    let drags = [
        FileDrag::Enter {
            at: GROUND,
            files: files.to_vec(),
        },
        FileDrag::Move { at: TO },
        FileDrag::Drop { at: TO },
    ];
    for drag in drags {
        program.of(ONE, PageAsk::DragFiles { drag });
    }
    let right = json!([["one.txt", "text"], ["ö two.txt", "text"]]);
    program.becomes(ONE, "dropped", right);
    program.becomes(ONE, "heard.join()", "dragleave,drop");
}

#[test]
fn files_that_leave_again_are_not_dropped() {
    let mut program = start();
    let files = vec![folder().join("note.txt")];
    let drags = [
        FileDrag::Enter { at: GROUND, files },
        FileDrag::Leave,
        FileDrag::Drop { at: TO },
    ];
    for drag in drags {
        program.of(ONE, PageAsk::DragFiles { drag });
    }
    program.becomes(ONE, "heard.join()", "dragleave");
}

/// Agents use the mouse through Chromium's tools, which run the drag themselves.
#[test]
fn an_agent_drags_without_the_pointer_of_the_person() {
    let mut program = start();
    let moves = [
        ("mouseMoved", FROM, 0),
        ("mousePressed", FROM, 1),
        ("mouseMoved", Point { x: 20., y: 70. }, 1),
        ("mouseMoved", TO, 1),
        // An element hears first that something came, and only then can it say that it wants it.
        ("mouseMoved", TO, 1),
        ("mouseReleased", TO, 0),
    ];
    for (number, (kind, at, buttons)) in moves.into_iter().enumerate() {
        let button = if number == 0 { "none" } else { "left" };
        let params = json!({
            "type": kind, "x": at.x, "y": at.y, "button": button, "buttons": buttons, "clickCount": 1,
        });
        let id = CallId(number as u32);
        let method = "Input.dispatchMouseEvent".into();
        program.of(ONE, PageAsk::Call { id, method, params });
        program.wait_of(ONE, kind, |tell| match tell {
            PageTell::Answered { id: of, result } if *of == id => Some(result.clone().unwrap()),
            _ => None,
        });
    }
    // How soon it starts decides whether it comes over the first element once more.
    let heard = "heard.filter((type) => type !== 'dragleave').join()";
    program.becomes(ONE, heard, "dragstart,drop,dragend");
    assert!(!program.now(ONE, |tell| matches!(tell, PageTell::Carries { .. })));
}

#[test]
fn a_drag_ends_with_its_page() {
    for address in ["chrome://crash", "about:blank"] {
        let mut program = start();
        pick_up(&mut program, FROM);
        go(&mut program, TO);
        let address = address.into();
        program.of(ONE, PageAsk::Load { address });
        program.wait_of(ONE, "a page that is gone", |tell| {
            let is_gone = match tell {
                PageTell::PageCrashed { .. } => true,
                PageTell::Address { address } => address == "about:blank",
                _ => false,
            };
            is_gone.then_some(())
        });
        go(&mut program, GROUND);
        button(&mut program, GROUND, false);
        is_put_down(&mut program);
    }
}
