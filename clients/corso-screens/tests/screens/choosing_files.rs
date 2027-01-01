//! Choosing files where GPUI has no dialog for it, with a chooser of the app's own.

use corso_ui::file_chooser::{Chosen, ChosenFile, FileChooser, Kind, NotOffered, use_chooser};
use gpui::Task;

use super::*;

/// Name, media type and whether it can be read.
type Offered = (&'static str, &'static str, bool);

/// Like the dialog of a browser, which tells a media type and no path.
#[derive(Clone, Default)]
struct Browser {
    asked: Rc<RefCell<Vec<Kind>>>,
    offers: Rc<Cell<Option<&'static [Offered]>>>,
}

impl FileChooser for Browser {
    fn choose(&self, kind: Kind, _: &gpui::App) -> Task<Chosen> {
        self.asked.borrow_mut().push(kind);
        let files = self.offers.get().ok_or(NotOffered).map(|files| {
            let files = files.iter().map(|&(name, mime, can_be_read)| {
                ChosenFile::new(name.into(), Some(mime.into()), move |_| {
                    let bytes = can_be_read.then(|| PICTURE.to_vec());
                    Task::ready(bytes.ok_or_else(|| std::io::Error::other("It is gone")))
                })
            });
            Some(files.collect())
        });
        Task::ready(files)
    }
}

fn open() -> (App, Browser) {
    let mut app = App::open_chat(Turn::default());
    let browser = Browser::default();
    let own = browser.clone();
    app.driver.update(|_, cx| use_chooser(own, cx));
    (app, browser)
}

fn choose(app: &mut App, browser: &Browser, from: &Name, offers: Option<&'static [Offered]>) {
    browser.offers.set(offers);
    app.driver.click(&composer::ATTACH);
    app.driver.click(from);
}

#[test]
fn files_without_a_path_go_with_a_message() {
    let (mut app, browser) = open();
    let file = Some(&[("a.csv", "text/csv", true)][..]);
    choose(&mut app, &browser, &composer::ADD_FILE, file);
    assert_eq!(app.asked.take(), ["keep a.csv"]);
    // The name says nothing about it.
    let picture = Some(&[("b", "image/png", true)][..]);
    choose(&mut app, &browser, &composer::ADD_PICTURE, picture);
    assert_eq!(browser.asked.take(), [Kind::Files, Kind::Pictures]);
    app.driver.click(&composer::SEND);
    assert_eq!(app.asked.take(), ["send a:  + b + a.csv"]);
}

#[test]
fn what_is_no_picture_is_refused_whatever_its_name() {
    let (mut app, browser) = open();
    app.driver.update(|_, cx| cx.set_global(PhoneApp(true)));
    let wrong: [Option<&'static [Offered]>; 3] = [
        Some(&[("a.png", "image/svg+xml", true)]),
        Some(&[("a.png", "image/png", false)]),
        None,
    ];
    for offers in wrong {
        choose(&mut app, &browser, &composer::ADD_PICTURE, offers);
        assert_eq!(app.said(), "Failed to select image");
        assert!(!app.is_there(&composer::TRAY));
    }
    choose(&mut app, &browser, &composer::ADD_FILE, None);
    assert_eq!(app.said(), "Failed to upload file");
    assert!(app.asked.take().is_empty());
}
