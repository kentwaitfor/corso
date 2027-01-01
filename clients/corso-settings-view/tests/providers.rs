//! The page about the providers of a host, used without a window.

#[allow(dead_code, reason = "the other tests use the rest")]
mod sample;

use std::time::Duration;

use corso_settings::host::{Change, HostSettings};
use corso_settings::installation::{Found, Installation, Newer, News, Stage, Update};
use corso_settings::providers::{Choices, Chosen, Model, Provider, ProviderChange, Status};
use corso_settings_view::{HostPage, Page, names};
use corso_ui::driver::Driver;
use corso_ui::names::{Name, SHEET_BACK, SHEET_CLOSE};
use corso_ui::shell::Shell;
use corso_ui::theme::Preference;
use gpui::{Pixels, Size, px, size};
use sample::{App, SLOW, shell};

const WIDE: Size<Pixels> = size(px(1200.), px(1500.));

struct Person {
    driver: Driver,
    app: App,
}

fn model(id: &str) -> Model {
    Model {
        id: id.into(),
        label: format!("The {id}"),
        description: None,
    }
}

fn provider(id: &str, status: Status, models: &[&str]) -> Provider {
    Provider {
        id: id.into(),
        label: format!("My {id}"),
        is_on: true,
        status,
        models: models.iter().map(|id| model(id)).collect(),
        answered: None,
        docs: None,
    }
}

fn chosen(added: &[&str], shown: &[&str]) -> HostSettings {
    let own = Chosen {
        added: added.iter().map(|id| model(id)).collect(),
        shown: shown.iter().map(|id| (*id).into()).collect(),
    };
    HostSettings {
        providers: Choices {
            of: [("one".into(), own)].into(),
            has_shown: true,
        },
        ..HostSettings::default()
    }
}

impl Person {
    fn new() -> Self {
        let mut own = None;
        let mut driver = Driver::open(WIDE, Preference::Auto, |window, cx| {
            let (shell, app) = shell(window, cx);
            own = Some(app);
            shell
        });
        let app = own.expect("it was opened");
        driver.update(|_, cx| {
            app.screen.update(cx, |screen, cx| {
                // Nothing is told about another host yet.
                screen.set_host_store(Some(app.settings.clone()), cx);
                screen.open(Page::Host(HostPage::Providers), cx);
            });
        });
        Self { driver, app }
    }

    /// What the daemon finds when it looks for a program.
    fn install(&self, installation: Installation) {
        let programs = &self.app.settings.programs;
        *programs.installation.borrow_mut() = Some(Ok(installation));
    }

    fn newer(&self, newer: Newer) {
        *self.app.settings.programs.newer.borrow_mut() = Some(Ok(newer));
    }

    /// How many hear of updates.
    fn hearing(&self) -> usize {
        let hear = self.app.settings.programs.hear.borrow();
        hear.iter().filter(|hear| hear.strong_count() > 0).count()
    }

    fn hear(&mut self, news: News) {
        let hear = self.app.settings.programs.hear.borrow().clone();
        self.driver.update(|_, cx| {
            for hear in hear.iter().filter_map(|hear| hear.upgrade()) {
                hear(news.clone(), cx);
            }
        });
        self.driver.wait(Duration::from_millis(50));
    }

    fn asked(&self) -> Vec<(&'static str, bool)> {
        self.app.settings.programs.asked.take()
    }

    fn choose(&mut self, settings: HostSettings) {
        let screen = self.app.screen.clone();
        self.driver.update(|_, cx| {
            screen.update(cx, |screen, cx| screen.set_host_settings(settings, cx));
        });
    }

    fn tell(&mut self, told: Result<Vec<Provider>, String>) {
        let screen = self.app.screen.clone();
        self.driver.update(|_, cx| {
            screen.update(cx, |screen, cx| screen.set_providers(told, cx));
        });
    }

    fn click(&mut self, name: &Name) {
        self.driver.click(name);
        self.driver.wait(Duration::from_millis(400));
    }

    fn has(&mut self, name: &Name) -> bool {
        self.driver.find(name).is_some()
    }

    fn says(&mut self, text: &str) -> bool {
        self.has(&names::text(text))
    }

    /// What was asked of the only provider with models.
    fn changes(&self) -> Vec<ProviderChange> {
        let changes = self.app.settings.changes.take();
        let changes = changes.into_iter().map(|change| match change {
            Change::Provider(id, change) if id == "one" => change,
            other => panic!("{other:?}"),
        });
        changes.collect()
    }

    /// The models that can be checked, from top to bottom.
    fn order(&mut self, ids: &[&str]) -> Vec<String> {
        let mut places: Vec<_> = ids
            .iter()
            .filter_map(|id| Some((self.driver.find(&names::shown_model(id))?.top(), *id)))
            .collect();
        places.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("a place"));
        places.into_iter().map(|(_, id)| id.to_owned()).collect()
    }
}

#[test]
fn a_list_says_how_each_provider_is() {
    let mut person = Person::new();
    assert!(person.has(&names::NO_PROVIDERS_YET));
    let mut off = provider("off", Status::Unavailable, &[]);
    off.is_on = false;
    person.tell(Ok(vec![
        provider("one", Status::Ready, &["a", "b"]),
        provider("broken", Status::Failed(Some("No way".into())), &[]),
        provider("gone", Status::Unavailable, &[]),
        off,
    ]));
    for text in ["2 models", "No way", "Not installed", "Disabled"] {
        assert!(person.says(text), "{text}");
    }
    assert!(person.has(&names::provider_switch("off")));
    assert!(!person.has(&names::provider_switch("gone")));
    // The switch does not open the page.
    person.click(&names::provider_switch("one"));
    assert_eq!(person.changes(), [ProviderChange::Turn(false)]);
    assert!(!person.has(&names::PROVIDER_DETAIL));
}

#[test]
fn a_page_shows_what_there_is_about_a_provider() {
    let mut person = Person::new();
    let mut broken = provider("broken", Status::Failed(None), &[]);
    broken.docs = Some("https://example.com".into());
    person.tell(Ok(vec![
        provider("one", Status::Ready, &["a"]),
        broken,
        provider("gone", Status::Unavailable, &[]),
    ]));
    person.click(&names::provider("broken"));
    assert!(person.has(&names::PROVIDER_PROBLEM) && person.says("Unknown error"));
    // Those that a person added can still be changed.
    assert!(person.has(&names::ADD_MODEL) && !person.has(&names::MODELS));
    assert!(person.says("Provider status") && person.has(&names::PROVIDER_DOCS));
    person.click(&names::LOOK_AGAIN);
    assert_eq!(person.app.settings.looked.take(), ["broken"]);
    person.click(&names::PROVIDER_BACK);
    person.click(&names::provider("gone"));
    assert!(!person.has(&names::ADD_MODEL) && !person.has(&names::PROVIDER_PROBLEM));
    person.click(&names::PROVIDER_BACK);
    person.click(&names::provider("one"));
    assert!(person.has(&names::MODELS) && !person.says("Provider status"));
    // It left the host while its page was open.
    person.tell(Ok(vec![]));
    assert!(person.says("This provider isn't on this host"));
}

#[test]
fn checked_models_come_first_later() {
    let ids = ["a", "b", "c"];
    let mut person = Person::new();
    person.choose(chosen(&[], &["c"]));
    person.tell(Ok(vec![provider("one", Status::Ready, &ids)]));
    person.click(&names::provider("one"));
    assert_eq!(person.order(&ids), ["c", "a", "b"]);
    person.click(&names::shown_model("b"));
    let show = |ids: &[&str]| {
        let ids = ids.iter().map(|id| (*id).into());
        ProviderChange::Show(ids.collect())
    };
    assert_eq!(person.changes(), [show(&["c", "b"])]);
    // Nothing moves under the mouse.
    assert!(person.says("Shown (2)"));
    assert_eq!(person.order(&ids), ["c", "a", "b"]);
    person.click(&names::PROVIDER_BACK);
    person.click(&names::provider("one"));
    assert_eq!(person.order(&ids), ["c", "b", "a"]);
    person.click(&names::RESET_SHOWN);
    assert_eq!(person.changes(), [show(&[])]);
    assert!(person.says("All models shown"));
    assert_eq!(person.order(&ids), ids);
    person.click(&names::UNDO_RESET);
    assert_eq!(person.changes(), [show(&["c", "b"])]);
    assert_eq!(person.order(&ids), ["c", "b", "a"]);
    // What can't be saved goes back.
    person.app.settings.refusal.set(Some("There is no room"));
    person.click(&names::shown_model("a"));
    assert!(person.says("Shown (2)"));
}

#[test]
fn models_stay_while_the_daemon_looks_again() {
    let mut person = Person::new();
    person.tell(Ok(vec![provider("one", Status::Ready, &["a", "b"])]));
    person.click(&names::provider("one"));
    person.tell(Ok(vec![provider("one", Status::Loading, &[])]));
    assert!(!person.says("Loading models..."));
    person.tell(Ok(vec![provider("one", Status::Ready, &[])]));
    assert!(person.says("No models detected"));
}

#[test]
fn a_search_finds_models_of_both_kinds() {
    let mut person = Person::new();
    person.choose(chosen(&["large-own"], &[]));
    person.tell(Ok(vec![provider(
        "one",
        Status::Ready,
        &["small", "large"],
    )]));
    person.click(&names::provider("one"));
    person.click(&names::MODEL_SEARCH);
    person.driver.type_text("larg");
    assert_eq!(person.order(&["small", "large"]), ["large"]);
    assert!(person.has(&names::remove_model("large-own")));
    person.driver.type_text("zz");
    assert!(person.says("No models match your search"));
    person.click(&names::CLEAR_MODEL_SEARCH);
    assert_eq!(person.order(&["small", "large"]), ["small", "large"]);
}

#[test]
fn a_person_adds_and_removes_models() {
    let mut person = Person::new();
    person.choose(chosen(&["own"], &[]));
    person.tell(Ok(vec![provider("one", Status::Ready, &["a"])]));
    person.click(&names::provider("one"));
    person.click(&names::ADD_MODEL);
    person.click(&names::MODEL_ID);
    // It is there already.
    person.driver.type_text("own");
    person.click(&names::SAVE_MODEL);
    person.driver.type_text("er ");
    person.app.settings.refusal.set(Some("There is no room"));
    person.click(&names::SAVE_MODEL);
    assert!(person.has(&names::MODEL_PROBLEM));
    person.click(&names::MODEL_ID);
    person.driver.press("enter");
    person.driver.wait(Duration::from_millis(400));
    assert_eq!(person.changes(), [ProviderChange::AddModel("owner".into())]);
    assert!(!person.has(&names::ADD_MODEL_SHEET));
    person.click(&names::remove_model("own"));
    assert_eq!(
        person.changes(),
        [ProviderChange::RemoveModel("own".into())]
    );
}

#[test]
fn the_button_says_that_a_model_is_being_added() {
    let mut person = Person::new();
    person.tell(Ok(vec![provider("one", Status::Ready, &["a"])]));
    person.click(&names::provider("one"));
    person.click(&names::ADD_MODEL);
    person.click(&names::MODEL_ID);
    person.driver.type_text("new");
    person.app.settings.is_slow.set(true);
    person.click(&names::SAVE_MODEL);
    let button = person.driver.heard(&names::SAVE_MODEL).expect("a button");
    assert_eq!(button.label.as_deref(), Some("Adding..."));
    // It is not saved twice.
    person.click(&names::SAVE_MODEL);
    assert_eq!(person.changes(), [ProviderChange::AddModel("new".into())]);
    person.driver.wait(SLOW);
    person.driver.wait(Duration::from_millis(400));
    assert!(!person.has(&names::ADD_MODEL_SHEET));
}

#[test]
fn a_long_error_fits_into_a_narrow_window() {
    let mut person = Person::new();
    let narrow = size(px(390.), px(844.));
    person.driver.resize(narrow);
    let long = "/a/path/without/any/space".repeat(12);
    let why = format!("The program ended before it answered.\n{long}\nexit code 1");
    person.tell(Ok(vec![provider("one", Status::Failed(Some(why)), &[])]));
    let fits = |person: &mut Person, name: &Name| {
        let place = person.driver.find(name).expect("it is there");
        assert!(
            place.left() >= px(0.) && place.right() <= narrow.width,
            "{place:?}"
        );
        place
    };
    let row = fits(&mut person, &names::provider("one"));
    // One line of it, and the switch keeps its place.
    assert!(row.size.height < px(90.), "{row:?}");
    let switch = fits(&mut person, &names::provider_switch("one"));
    assert!(switch.right() <= row.right());
    person.click(&names::provider("one"));
    let problem = fits(&mut person, &names::PROVIDER_PROBLEM);
    assert!(
        problem.size.height > px(100.),
        "all of it is to read: {problem:?}"
    );
}

#[test]
fn a_provider_opens_over_a_list_of_models() {
    let mut person = Person::new();
    let screen = person.app.screen.clone();
    person.driver.update(|window, cx| {
        screen.update(cx, |screen, cx| {
            screen.show_provider("one".into(), window, cx);
        });
    });
    person.driver.wait(Duration::from_millis(400));
    let title = |person: &mut Person| {
        let sheet = person.driver.heard(&names::PROVIDER_SHEET);
        sheet.and_then(|sheet| sheet.label)
    };
    assert_eq!(title(&mut person).as_deref(), Some("one"));
    person.tell(Ok(vec![provider("one", Status::Ready, &["a", "b"])]));
    assert_eq!(title(&mut person).as_deref(), Some("My one"));
    // Its page is the same, but nothing leads back to the list of all.
    assert!(person.has(&names::PROVIDER_DETAIL));
    assert!(!person.has(&names::PROVIDER_BACK));
    // The settings behind it still show all of them.
    assert!(person.has(&names::PROVIDER_LIST));

    person.click(&names::ADD_MODEL);
    assert!(person.has(&names::ADD_MODEL_SHEET));
    person.driver.press("escape");
    person.driver.wait(Duration::from_millis(400));
    assert!(!person.has(&names::ADD_MODEL_SHEET));
    assert!(person.has(&names::PROVIDER_DETAIL));
    person.click(&names::PROVIDER_ON);
    assert_eq!(person.changes(), [ProviderChange::Turn(false)]);
    person.driver.press("escape");
    person.driver.wait(Duration::from_millis(400));
    assert!(!person.has(&names::PROVIDER_SHEET));
}

/// The first setup shows the list. It is a window of its own here.
#[test]
fn the_setup_opens_a_provider_as_a_page_of_its_own() {
    for window in [WIDE, size(px(390.), px(844.))] {
        let mut person = Person::new();
        person.driver.resize(window);
        person.tell(Ok(vec![provider("one", Status::Ready, &["a", "b"])]));
        let screen = person.app.screen.clone();
        person.driver.update(|window, cx| {
            let list = screen.read(cx).providers_for_setup();
            let shell = window.root::<Shell>().flatten().expect("the shell");
            shell.update(cx, |shell, cx| shell.show_in_front(list, window, cx));
        });
        person.click(&names::provider("one"));
        person.driver.wait(Duration::from_secs(1));
        let sheet = person
            .driver
            .heard(&names::PROVIDER_SHEET)
            .expect("a sheet");
        assert_eq!(sheet.label.as_deref(), Some("My one"));
        assert!(!person.has(&SHEET_CLOSE));
        let back = person.driver.heard(&SHEET_BACK).expect("a way back");
        assert_eq!(back.label.as_deref(), Some("Back to providers"));
        if window == WIDE {
            let card = Name::new("provider-settings-sheet-card");
            let card = person.driver.find(&card).expect("a card");
            assert_eq!((card.size.width, card.size.height), (px(880.), px(640.)));
        }
        person.click(&SHEET_BACK);
        person.driver.wait(Duration::from_secs(1));
        assert!(!person.has(&names::PROVIDER_SHEET));
        assert!(person.has(&names::provider("one")));
    }
}

fn installed(version: &str) -> Installation {
    Installation {
        found: Some(Found::Installed(Some(version.into()))),
        update_page: Some("https://example.com/update".into()),
        can_update: true,
        ..Installation::default()
    }
}

fn update(stage: Stage, output: &[&str]) -> Update {
    let output = output.iter().map(|text| (*text).into()).collect();
    Update::new("one".into(), stage, output, false)
}

#[test]
fn a_program_is_updated_from_its_page() {
    let mut person = Person::new();
    person.install(installed("1.2"));
    person.newer(Newer::yes(vec!["1.3".into()], Some("A big one".into())));
    person.tell(Ok(vec![provider("one", Status::Ready, &["a"])]));
    person.driver.wait(Duration::from_millis(50));
    assert!(person.says("1.2 · Update available"));
    person.click(&names::provider("one"));
    assert_eq!(person.hearing(), 1);
    assert!(person.has(&names::PROGRAM) && person.has(&names::PROGRAM_VERSION));
    assert!(person.says("Update available") && person.says("A big one"));
    assert!(!person.has(&names::UPDATE_RUN));

    person.click(&names::START_UPDATE);
    assert!(person.asked().contains(&("update", false)));
    let label = |person: &mut Person| {
        let button = person.driver.heard(&names::START_UPDATE);
        button.and_then(|button| button.label)
    };
    assert_eq!(label(&mut person).as_deref(), Some("Updating..."));
    // It has not written anything.
    assert!(!person.has(&names::UPDATE_RUN));
    person.hear(News::More(update(Stage::Running, &["Fetching\n"])));
    assert!(person.has(&names::UPDATE_OUTPUT));
    // Nobody starts it twice.
    person.click(&names::START_UPDATE);
    assert!(person.asked().is_empty());

    person.install(installed("1.3"));
    person.newer(Newer::No);
    person.hear(News::More(update(
        Stage::Done(Some("All good".into())),
        &[],
    )));
    assert_eq!(person.asked(), [("version", false), ("newer", false)]);
    assert!(person.says("Updated") && person.has(&names::UPDATE_MESSAGE));
    assert!(person.says("Up to date") && person.has(&names::UPDATE_OUTPUT));
    assert_eq!(label(&mut person).as_deref(), Some("Update"));

    person.click(&names::PROVIDER_BACK);
    assert!(person.says("1.3 · 1 model"));
}

#[test]
fn an_update_that_fails_leads_to_the_instructions() {
    let mut person = Person::new();
    person.install(installed("1.2"));
    person.newer(Newer::Unknown(Some("No network".into())));
    person.tell(Ok(vec![provider("one", Status::Ready, &["a"])]));
    person.click(&names::provider("one"));
    assert!(person.says("Couldn't check for updates") && person.says("No network"));
    let programs = &person.app.settings.programs;
    programs.refusal.set(Some("Another one runs"));
    person.click(&names::START_UPDATE);
    assert!(person.says("Update failed") && person.has(&names::UPDATE_MESSAGE));
    assert!(person.has(&names::FAILED_UPDATE_GUIDE));
    // The next start takes that away.
    person.click(&names::START_UPDATE);
    assert!(!person.has(&names::UPDATE_RUN));
    person.hear(News::More(update(Stage::Failed("No room".into()), &["x"])));
    assert!(person.says("Update failed") && person.has(&names::UPDATE_OUTPUT));
    person.click(&names::PROVIDER_BACK);
    assert!(person.says("No room"));
    person.hear(News::Gone("one".into()));
    assert!(person.says("1.2 · 1 model"));
}

#[test]
fn a_page_says_when_the_program_is_not_there() {
    let mut person = Person::new();
    let guide = Some("https://example.com/install".to_owned());
    person.install(Installation {
        found: Some(Found::NotInstalled),
        install_page: guide.clone(),
        ..Installation::default()
    });
    let mut off = provider("one", Status::Failed(Some("No such file".into())), &[]);
    off.is_on = false;
    person.tell(Ok(vec![off]));
    person.driver.wait(Duration::from_millis(50));
    // To turn it on would change nothing.
    assert!(person.says("Not installed"));
    assert!(!person.has(&names::provider_switch("one")));
    person.click(&names::provider("one"));
    assert!(person.has(&names::INSTALL_PROGRAM) && !person.has(&names::PROVIDER_PROBLEM));
    assert!(!person.has(&names::PROGRAM_UPDATES));

    // Nobody could look. The daemon is asked again, and not for what it still knows.
    person.install(Installation {
        found: Some(Found::Failed("It crashed".into())),
        install_page: guide,
        ..Installation::default()
    });
    person.asked();
    person.click(&names::LOOK_AGAIN);
    assert_eq!(person.asked(), [("version", true)]);
    assert!(person.says("Couldn't check this installation") && person.says("It crashed"));
    assert!(person.has(&names::INSTALL_GUIDE));
}

#[test]
fn nobody_follows_a_program_that_is_not_to_see() {
    let mut person = Person::new();
    person.install(installed("1.2"));
    let both = ["one", "two"].map(|id| provider(id, Status::Ready, &["a"]));
    person.tell(Ok(both.into()));
    person.driver.wait(Duration::from_millis(50));
    assert_eq!(person.hearing(), 2);
    person.click(&names::provider("one"));
    assert_eq!(person.hearing(), 1);
    person.click(&names::PROVIDER_BACK);
    assert_eq!(person.hearing(), 2);
    let screen = person.app.screen.clone();
    person.driver.update(|_, cx| {
        screen.update(cx, |screen, cx| {
            screen.open(Page::Host(HostPage::Tools), cx);
        });
    });
    person.driver.wait(Duration::from_millis(50));
    assert_eq!(person.hearing(), 0);
}
