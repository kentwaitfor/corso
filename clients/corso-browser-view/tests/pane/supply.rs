//! How the program comes to a computer that does not have it, and how a newer one takes its place.

use async_channel::Receiver;
use corso_browser_view::{Arrives, Download, Supply, draw_documents};
use corso_html_preview::HtmlPreview;
use gpui::{App, Task};

use super::*;

/// What can be downloaded, and how the download goes on.
#[derive(Clone, Default)]
struct Shelf {
    has_one: Rc<Cell<bool>>,
    is_away: Rc<Cell<bool>>,
    looks: Rc<Cell<usize>>,
    tells: Rc<RefCell<Option<Sender<Arrives>>>>,
}

impl Supply for Shelf {
    fn look(&self, _: &mut App) -> Task<Result<Option<Rc<dyn Download>>, String>> {
        self.looks.set(self.looks.get() + 1);
        if self.is_away.get() {
            return Task::ready(Err("The server does not answer.".into()));
        }
        let found = self
            .has_one
            .get()
            .then(|| Rc::new(self.clone()) as Rc<dyn Download>);
        Task::ready(Ok(found))
    }
}

impl Download for Shelf {
    fn bytes(&self) -> u64 {
        151_200_000
    }

    fn start(&self, _: &mut App) -> Receiver<Arrives> {
        let (sender, arrives) = unbounded();
        self.tells.replace(Some(sender));
        arrives
    }
}

impl Shelf {
    fn offers(&self) {
        self.has_one.set(true);
    }
}

impl Person {
    /// The program is not there, unless `has_program`.
    fn with_shelf(shelf: &Shelf, has_program: bool) -> Self {
        let program = Program::default();
        program.is_missing.set(!has_program);
        // The pane would start it before anybody knows where to download it.
        let mut person = Self::with(Some("example.com"), program, true);
        let (tabs, shelf) = (person.tabs.clone(), Box::new(shelf.clone()));
        person
            .driver
            .update(|_, cx| tabs.update(cx, |tabs, cx| tabs.set_supply(shelf, cx)));
        person
    }

    fn reads(&mut self) -> String {
        let heard = self.driver.heard(&names::TROUBLE);
        heard.and_then(|heard| heard.label).unwrap_or_default()
    }

    fn arrives(&mut self, shelf: &Shelf, step: Arrives) {
        let tells = shelf.tells.borrow().clone().expect("a download");
        tells.send_blocking(step).expect("somebody hears it");
        self.settle();
    }

    fn presses(&mut self, name: &corso_ui::names::Name) {
        self.driver.click(name);
        self.settle();
    }
}

#[test]
fn a_missing_browser_is_downloaded_and_started() {
    let shelf = Shelf::default();
    shelf.offers();
    let mut person = Person::with_shelf(&shelf, false);
    person.presses(&names::START_AGAIN);
    assert!(person.reads().contains("152 MB"), "{}", person.reads());

    person.presses(&names::DOWNLOAD);
    person.arrives(&shelf, Arrives::Bytes(34_000_000));
    assert_eq!(person.reads(), "Downloading the browser. 34 of 152 MB");
    assert!(person.driver.find(&names::PROGRESS).is_some());
    person.arrives(&shelf, Arrives::Unpacks);
    assert!(person.driver.find(&names::CANCEL_DOWNLOAD).is_none());

    person.program.is_missing.set(false);
    person.arrives(&shelf, Arrives::Ready);
    assert!(person.driver.find(&names::TROUBLE).is_none());
    assert!(matches!(person.asked()[0], Ask::Open { .. }));
}

#[test]
fn a_download_can_be_cancelled_and_tried_again() {
    let shelf = Shelf::default();
    shelf.offers();
    let mut person = Person::with_shelf(&shelf, false);
    person.presses(&names::START_AGAIN);
    person.presses(&names::DOWNLOAD);
    person.presses(&names::CANCEL_DOWNLOAD);
    assert!(
        shelf
            .tells
            .borrow()
            .as_ref()
            .expect("a download")
            .is_closed()
    );
    person.presses(&names::DOWNLOAD);
    person.arrives(&shelf, Arrives::Failed("The disk is full.".into()));
    assert_eq!(
        person.reads(),
        "The browser was not downloaded. The disk is full."
    );
    person.presses(&names::DOWNLOAD);
    person.arrives(&shelf, Arrives::Bytes(1));
    assert_eq!(person.reads(), "Downloading the browser. 1 of 152 MB");
}

#[test]
fn nobody_has_to_wait_for_a_download_that_is_not_there() {
    let shelf = Shelf::default();
    let mut person = Person::with_shelf(&shelf, false);
    person.presses(&names::START_AGAIN);
    assert!(person.driver.find(&names::DOWNLOAD).is_none());
    assert!(person.driver.find(&names::START_AGAIN).is_some());
    // The next try looks again.
    shelf.is_away.set(true);
    person.presses(&names::START_AGAIN);
    assert!(
        person.reads().contains("does not answer"),
        "{}",
        person.reads()
    );
    assert_eq!(shelf.looks.get(), 2);
}

#[test]
fn a_newer_browser_comes_by_itself_and_starts_when_somebody_wants() {
    let shelf = Shelf::default();
    let mut person = Person::with_shelf(&shelf, true);
    shelf.offers();
    // The one that runs is from before.
    person.driver.wait(std::time::Duration::from_hours(25));
    person.settle();
    assert!(person.driver.find(&names::NEWER).is_none());
    person.arrives(&shelf, Arrives::Ready);
    assert!(person.driver.find(&names::NEWER).is_some());
    assert!(person.driver.find(&names::TROUBLE).is_none());

    shelf.has_one.set(false);
    person.asked();
    person.presses(&names::RENEW);
    assert_eq!(person.asked(), [Ask::Quit]);
    // The newer one waits until the other has left.
    assert_eq!(person.program.starts.get(), 1);
    person.program.tells.take();
    person.settle();
    assert_eq!(person.program.starts.get(), 2);
    assert!(person.driver.find(&names::NEWER).is_none());
    assert!(person.driver.find(&names::TROUBLE).is_none());
}

/// The first look takes a moment, and the source of the file is there until then.
#[test]
fn a_file_offers_the_download_as_soon_as_there_is_one() {
    let shelf = Shelf::default();
    let mut person = Person::with_shelf(&shelf, false);
    let tabs = person.tabs.clone();
    person.driver.update(|_, cx| draw_documents(&tabs, cx));
    let draws = |person: &mut Person| {
        let draw =
            |window: &mut Window, cx: &mut App| HtmlPreview::new("<p>", window, cx).is_some();
        person.driver.update(draw)
    };
    assert!(!draws(&mut person));
    shelf.offers();
    person.presses(&names::START_AGAIN);
    assert!(draws(&mut person));
}
