//! HTML files in the program that has the web pages.

use corso_browser_link::{Held, Key};
use corso_browser_view::draw_documents;
use corso_html_preview::{Document, HtmlPreview, PREVIEW};

use super::*;

struct Sheet {
    preview: Option<Entity<HtmlPreview>>,
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.preview.clone())
    }
}

struct Reader {
    driver: Driver,
    program: Program,
    sheet: Entity<Sheet>,
}

impl Reader {
    fn sees(html: &'static str, program: Program) -> Self {
        let made = Rc::new(RefCell::new(None));
        let (out, start) = (made.clone(), program.start());
        let area = size(px(WIDTH), px(HEIGHT));
        let driver = Driver::open(area, Preference::Auto, move |window, cx| {
            let tabs = cx.new(|cx| BrowserTabs::new(Some(start), cx));
            draw_documents(&tabs, cx);
            let preview = HtmlPreview::new(html, window, cx);
            out.replace(Some(cx.entity()));
            Sheet {
                preview: preview.map(|preview| cx.new(|_| preview)),
            }
        });
        let sheet = made.take().expect("it was made");
        Self {
            driver,
            program,
            sheet,
        }
    }

    fn does(&mut self, act: impl FnOnce(&mut Sheet, &mut Context<Sheet>)) -> Vec<Ask> {
        self.program.asked.take();
        let sheet = self.sheet.clone();
        self.driver.update(|_, cx| {
            sheet.update(cx, |sheet, cx| {
                act(sheet, cx);
                cx.notify();
            });
        });
        self.driver.wait(std::time::Duration::from_millis(20));
        self.program.asked.take()
    }
}

fn of_page(ask: PageAsk) -> Ask {
    Ask::Page {
        page: PageId(1),
        ask,
    }
}

#[test]
fn a_file_opens_as_a_document_and_follows_its_changes() {
    let mut reader = Reader::sees("<p>one", Program::default());
    let asked = reader.program.asked.take();
    let Some(Ask::OpenDocument { address, view, .. }) = asked.first() else {
        panic!("{asked:?}");
    };
    assert_eq!(*address, Document::new("<p>one").address());
    assert_eq!((view.width as f32, view.height as f32), (WIDTH, HEIGHT));
    assert!(reader.driver.find(&PREVIEW).is_some());
    assert!(reader.driver.find(&names::ADDRESS).is_none());

    let show = |html: &'static str| {
        move |sheet: &mut Sheet, cx: &mut Context<Sheet>| {
            let preview = sheet.preview.clone().expect("a preview");
            preview.update(cx, |preview, cx| preview.show(html, cx));
        }
    };
    let address = Document::new("<p>two").address();
    let load = of_page(PageAsk::Load { address });
    assert_eq!(reader.does(show("<p>two")), [load]);

    let closed = reader.does(|sheet, _| sheet.preview = None);
    assert!(closed.contains(&of_page(PageAsk::Close)), "{closed:?}");
}

#[test]
fn the_page_gets_the_pointer() {
    let mut reader = Reader::sees("<p>one", Program::default());
    reader.program.asked.take();
    reader.driver.click_at(at(10., 20.));
    let asked = reader.program.asked.take();
    let presses = |ask: &Ask| matches!(ask, Ask::Page { ask: PageAsk::Button { at, pressed: true, .. }, .. } if (at.x, at.y) == (10., 20.));
    assert!(asked.iter().any(presses), "{asked:?}");
}

/// As in Paseo, where the app hears no keys from within a frame.
#[test]
fn a_key_that_it_has_no_use_for_is_lost() {
    let mut reader = Reader::sees("<p>one", Program::default());
    let platform = Platform {
        is_mac: false,
        is_desktop: true,
    };
    reader
        .driver
        .update(|_, cx| shortcuts::pretend(platform, cx));
    reader.driver.click_at(at(10., 20.));
    reader.program.asked.take();
    let tells = reader.program.tells.borrow().clone().expect("it runs");
    let key = Key::named("r");
    let tell = PageTell::KeyUnused {
        key,
        repeated: false,
        held: Held {
            control: true,
            ..Held::default()
        },
        writes: false,
    };
    let page = PageId(1);
    tells
        .send_blocking(Told::Said(Tell::Page { page, tell }))
        .expect("somebody hears it");
    reader.driver.wait(std::time::Duration::from_millis(20));
    assert_eq!(reader.program.asked.take(), []);
}

/// Whoever draws the file shows its source then.
#[test]
fn there_is_none_without_the_program() {
    let program = Program::default();
    program.is_missing.set(true);
    let mut reader = Reader::sees("<p>one", program);
    let has_none = reader
        .driver
        .update(|_, cx| reader.sheet.read(cx).preview.is_none());
    assert!(has_none);
}

#[test]
fn it_says_so_when_the_program_stops() {
    let mut reader = Reader::sees("<p>one", Program::default());
    reader.program.tells.take();
    reader.driver.wait(std::time::Duration::from_millis(20));
    assert!(reader.driver.find(&names::TROUBLE).is_some());
    reader.program.asked.take();
    reader.driver.click(&names::START_AGAIN);
    reader.driver.wait(std::time::Duration::from_millis(20));
    let asked = reader.program.asked.take();
    let opens = |ask: &Ask| matches!(ask, Ask::OpenDocument { .. });
    assert!(asked.iter().any(opens), "{asked:?}");
}
