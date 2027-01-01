//! Documents that nobody trusts.

use corso_browser_link::{Ask, Button, Held, PageAsk, PageId, PageTell, Point};

use crate::program::{Program, VIEW, serve};

const ONE: PageId = PageId(1);
const RED: [u8; 3] = [255, 0, 0];
const LIME: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];

fn address(html: &str) -> String {
    let bytes = html.bytes().map(|byte| format!("%{byte:02X}"));
    format!("data:text/html;charset=utf-8,{}", bytes.collect::<String>())
}

fn show(program: &mut Program, html: &str) {
    program.ask(&Ask::OpenDocument {
        page: ONE,
        address: address(html),
        view: VIEW,
    });
}

fn click(program: &mut Program) {
    for pressed in [true, false] {
        program.of(
            ONE,
            PageAsk::Button {
                at: Point { x: 50., y: 50. },
                button: Button::Left,
                pressed,
                clicks: 1,
                held: Held::default(),
            },
        );
    }
}

/// A red link in the corner.
fn with_link(to: &str, on_click: &str) -> String {
    let style = "display:block;width:100px;height:100px;background:#f00";
    format!(
        "<!doctype html><body style='margin:0'><a href='{to}' style='{style}' onclick=\"{on_click}\"></a>"
    )
}

#[test]
fn a_document_runs_its_scripts_on_white() {
    let mut program = Program::start(&[]);
    show(
        &mut program,
        "<!doctype html><body style='margin:0'><script>
        document.body.innerHTML = '<div style=\"width:100px;height:100px;background:#f00\">'</script>",
    );
    program.see(ONE, "a red corner on white", |picture| {
        picture.at(50, 50) == RED && picture.at(300, 200) == WHITE
    });
    let address = address("<body style='background:#00f'>");
    program.of(ONE, PageAsk::Load { address });
    program.see(ONE, "the other document", |picture| {
        picture.at(50, 50) == BLUE && picture.at(300, 200) == BLUE
    });
}

/// The app gives it no longer ones.
#[test]
fn a_document_can_be_as_long_as_an_address() {
    let mut program = Program::start(&[]);
    let start = "<body style='background:#0f0'><!--";
    let rest = "a".repeat((2 * 1024 * 1024 - 100) / 3 - start.len());
    show(&mut program, &format!("{start}{rest}"));
    program.see(ONE, "the color", |picture| picture.at(50, 50) == LIME);
}

#[test]
fn a_document_reaches_nothing_around_it() {
    let mut program = Program::start(&[]);
    let html = "<!doctype html><body>
        <a id=file download=a.txt href='data:text/plain,a'>file</a><script>
        const fails = act => { try { act(); return false } catch { return true } };
        file.click();
        alert('hello');
        const kept = [
            fails(() => parent.document.title),
            fails(() => { top.location.href = 'http://localhost/' }),
            fails(() => localStorage.length),
            fails(() => document.cookie),
            window.open('about:blank') === null,
            confirm('sure?') === false,
            origin === 'null',
        ];
        document.body.style.background = kept.every(Boolean) ? '#0f0' : '#f00';</script>";
    show(&mut program, html);
    program.see(ONE, "that nothing worked", |picture| {
        picture.at(300, 250) == LIME
    });
    // What it wanted would have been told before this answer.
    program.becomes(ONE, "location.href", "about:blank");
    assert!(!program.now(ONE, |tell| matches!(
        tell,
        PageTell::Says { .. }
            | PageTell::WantsFiles { .. }
            | PageTell::WantsPage { .. }
            | PageTell::Popup { .. }
    )));
}

/// As in Paseo.
#[test]
fn a_link_leads_to_the_web_within_the_frame() {
    let mut program = Program::start(&[]);
    let at = serve("<body style='background:#00f'>");
    show(
        &mut program,
        &with_link(&format!("http://127.0.0.1:{at}/"), ""),
    );
    program.see(ONE, "the link", |picture| picture.at(50, 50) == RED);
    click(&mut program);
    program.see(ONE, "the other page", |picture| {
        picture.at(300, 200) == BLUE
    });
    program.becomes(ONE, "location.href", "about:blank");
}

#[test]
fn a_link_leads_to_no_file() {
    let mut program = Program::start(&[]);
    let later = "setTimeout(() => this.style.background = '#0f0', 500)";
    show(&mut program, &with_link("file:///", later));
    program.see(ONE, "the link", |picture| picture.at(50, 50) == RED);
    click(&mut program);
    program.see(ONE, "that it is still there", |picture| {
        picture.at(50, 50) == LIME
    });
}

/// Some of it is refused because of its frame, and the rest as for every page.
#[test]
fn a_document_may_do_nothing_that_has_to_be_asked_for() {
    let mut program = Program::start(&[]);
    let html = "<!doctype html><body><script>
        const refused = async (act) => {
            try { const given = await act(); return given === false || given === 'denied' } catch { return true }
        };
        (async () => {
            const all = await Promise.all([
                () => new Promise((done, fails) => navigator.geolocation.getCurrentPosition(done, fails)),
                () => navigator.mediaDevices.getUserMedia({ audio: true }),
                () => navigator.mediaDevices.getDisplayMedia(),
                () => navigator.clipboard.readText(),
                () => navigator.wakeLock.request('screen'),
                () => navigator.requestMIDIAccess(),
                () => Notification.requestPermission(),
                () => navigator.storage.persist(),
                () => document.requestStorageAccess(),
                () => getScreenDetails(),
                () => queryLocalFonts(),
                () => navigator.usb.requestDevice({ filters: [] }),
            ].map(refused));
            document.body.style.background = all.every(Boolean) ? '#0f0' : '#f00';
        })()</script>";
    show(&mut program, html);
    program.see(ONE, "that all of it was refused", |picture| {
        picture.at(300, 250) == LIME
    });
}
