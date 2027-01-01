//! The profiles in the settings.

use corso_browser::{ProfileSlug, Profiles};
use corso_browser_link::ClearId;
use corso_browser_view::ProfileSettings;
use corso_ui::card::text_name;
use corso_ui::identity::{self, Identity};
use corso_ui::names::Name;
use corso_ui::question::{NO, QUESTION, YES};
use corso_ui::shell::Shell;
use corso_ui::toast::TOAST;

use super::*;

const TWO: &str = r#"{"version":1,"profiles":[{"slug":"work","name":"Work","color":"teal"},{"slug":"home","name":"Home","color":"violet"}]}"#;

struct Settings {
    driver: Driver,
    program: Program,
    tabs: Entity<BrowserTabs>,
}

fn slug(name: &str) -> ProfileSlug {
    ProfileSlug::read(name).unwrap()
}

impl Settings {
    /// With a tab for each of these profiles.
    fn with(profiles: &str, tabs_of: &[&str]) -> Self {
        let program = Program::default();
        let made = Rc::new(RefCell::new(None));
        let (out, start) = (made.clone(), program.start());
        let (profiles, tabs_of) = (profiles.to_owned(), tabs_of.join(","));
        let driver = Driver::open(
            size(px(900.), px(700.)),
            Preference::Auto,
            move |window, cx| {
                let mut browsers = String::new();
                for (at, slug) in tabs_of
                    .split(',')
                    .filter(|slug| !slug.is_empty())
                    .enumerate()
                {
                    let comma = if at == 0 { "" } else { "," };
                    browsers += &format!(
                        r#"{comma}"{at}":{{"browserId":"{at}","url":"https://example.com","title":"","isLoading":false,"canGoBack":false,"canGoForward":false,"faviconUrl":null,"lastError":null,"createdAt":1,"profileSlug":"{slug}"}}"#
                    );
                }
                storage(cx).write(Profiles::NAME, &profiles);
                storage(cx).write(
                    Browsers::NAME,
                    &format!(r#"{{"state":{{"browsersById":{{{browsers}}}}},"version":0}}"#),
                );
                let tabs = cx.new(|cx| BrowserTabs::new(Some(start), cx));
                let mut shell = Shell::new(window, cx);
                let own = cx.weak_entity();
                let part = cx.new(|cx| ProfileSettings::new(own, tabs.clone(), window, cx));
                shell.start(cx);
                shell.show_in_front(part.into(), window, cx);
                out.replace(Some(tabs));
                shell
            },
        );
        let tabs = made.take().expect("it was made");
        let mut settings = Self {
            driver,
            program,
            tabs,
        };
        settings.settle();
        settings
    }

    fn settle(&mut self) {
        self.driver.wait(std::time::Duration::from_millis(400));
    }

    fn says(&mut self, text: &str) -> bool {
        self.driver.find(&text_name(text)).is_some()
    }

    fn label(&mut self, name: &Name) -> Option<String> {
        self.driver.heard(name)?.label
    }

    fn act(&mut self, act: &str, profile: &str) {
        self.driver.click(&names::row_menu(&slug(profile)));
        self.driver.click(&names::row_act(act, &slug(profile)));
        self.settle();
    }

    fn answer(&mut self, answer: &Name) {
        self.driver.click(answer);
        self.settle();
    }

    fn cleared(&mut self, id: u32, done: bool) {
        let tells = self.program.tells.borrow().clone().expect("it runs");
        let id = ClearId(id);
        let told = Told::Said(Tell::Cleared { id, done });
        tells.send_blocking(told).expect("somebody hears it");
        self.settle();
    }

    fn kept(&mut self) -> String {
        let kept = self.driver.update(|_, cx| storage(cx).read(Profiles::NAME));
        kept.expect("there are some")
    }

    fn names(&mut self) -> Vec<(String, String)> {
        let kept = Profiles::read(Some(&self.kept()));
        let name = |one: &corso_browser::Profile| (one.slug().to_string(), one.name().to_owned());
        kept.all().iter().map(name).collect()
    }
}

fn pair(slug: &str, name: &str) -> (String, String) {
    (slug.into(), name.into())
}

#[test]
fn each_profile_has_a_row() {
    let mut settings = Settings::with(TWO, &["default", "work", "work"]);
    for (text, is_there) in [
        ("Browser profiles", true),
        ("Default", true),
        ("Used by new browser tabs · 1 open", true),
        ("Work", true),
        ("2 open", true),
        ("Home", true),
        ("0 open", false),
    ] {
        assert_eq!(settings.says(text), is_there, "{text}");
    }
    let menu = settings.label(&names::row_menu(&slug("work")));
    assert_eq!(menu.as_deref(), Some("Actions for Work"));
}

#[test]
fn what_pages_have_kept_is_cleared_after_a_question() {
    let mut settings = Settings::with(TWO, &[]);
    settings.driver.click(&names::CLEAR_DEFAULT);
    let asked = settings.label(&QUESTION);
    assert!(asked.unwrap().contains("Clear browser data?"));
    settings.answer(&NO);
    assert_eq!(settings.program.starts.get(), 0);

    settings.driver.click(&names::CLEAR_DEFAULT);
    settings.answer(&YES);
    let clear = |id, profile: Option<&str>| {
        let (id, profile) = (ClearId(id), profile.map(str::to_owned));
        [Ask::Clear { id, profile }]
    };
    assert_eq!(settings.program.asked.take(), clear(1, None));
    let label = settings.label(&names::CLEAR_DEFAULT);
    assert_eq!(label.as_deref(), Some("Clearing..."));
    // Only one at a time.
    settings.driver.click(&names::row_menu(&slug("work")));
    assert!(
        settings
            .driver
            .find(&names::row_act("clear", &slug("work")))
            .is_none()
    );
    settings.cleared(1, true);
    assert_eq!(
        settings.label(&TOAST).as_deref(),
        Some("Browser data cleared")
    );
    let label = settings.label(&names::CLEAR_DEFAULT);
    assert_eq!(label.as_deref(), Some("Clear data"));

    settings.act("clear", "work");
    let asked = settings.label(&QUESTION);
    assert!(asked.unwrap().contains("Clear data for Work?"));
    settings.answer(&YES);
    assert_eq!(settings.program.asked.take(), clear(2, Some("work")));
    assert!(
        settings
            .driver
            .find(&names::row_spinner(&slug("work")))
            .is_some()
    );
    settings.cleared(2, false);
    assert!(
        settings
            .driver
            .find(&names::row_spinner(&slug("work")))
            .is_none()
    );
}

#[test]
fn nobody_waits_for_a_program_that_is_gone() {
    let mut settings = Settings::with(TWO, &[]);
    settings.act("clear", "work");
    settings.answer(&YES);
    settings.program.tells.take();
    settings.settle();
    let told = settings.label(&TOAST);
    assert_eq!(told.as_deref(), Some("Unable to clear browser data"));
    // It does not start again by itself, and the rest still works.
    settings.act("remove", "work");
    settings.answer(&YES);
    assert_eq!(settings.names(), [pair("home", "Home")]);
}

#[test]
fn a_profile_goes_with_its_tabs() {
    let mut settings = Settings::with(TWO, &["default", "work", "work"]);
    let gone = Rc::new(RefCell::new(vec![]));
    let (heard, tabs) = (gone.clone(), settings.tabs.clone());
    settings.driver.update(|_, cx| {
        cx.subscribe(&tabs, move |_, event: &BrowserEvent, _| {
            if let BrowserEvent::Gone(tabs) = event {
                heard.borrow_mut().extend(tabs.clone());
            }
        })
        .detach();
    });
    settings.act("remove", "work");
    let asked = settings.label(&QUESTION).unwrap();
    assert!(asked.contains("Remove profile Work?"), "{asked}");
    settings.answer(&YES);
    assert_eq!(gone.take(), ["1", "2"].map(|id| BrowserId(id.into())));
    let remove = Ask::Remove {
        id: ClearId(1),
        profile: "work".into(),
    };
    assert_eq!(settings.program.asked.take(), [remove]);
    assert_eq!(settings.names(), [pair("home", "Home")]);
    // As in Paseo, whatever is left of it.
    settings.cleared(1, false);
    assert_eq!(settings.label(&TOAST).as_deref(), Some("Removed Work"));
    let (kept, tabs) = (BrowserId("0".into()), settings.tabs.clone());
    settings.driver.update(|_, cx| {
        let tabs = tabs.read(cx);
        assert!(tabs.get(&kept).is_some());
        assert!(tabs.get(&BrowserId("1".into())).is_none());
    });

    // Chromium has not let go of its place yet.
    settings.driver.click(&names::ADD_PROFILE);
    settings.settle();
    settings.driver.click(&names::SHEET_NAME);
    settings.driver.type_text("Work");
    settings.driver.click(&names::SHEET_SAVE);
    settings.settle();
    assert_eq!(
        settings.names(),
        [pair("home", "Home"), pair("work-2", "Work")]
    );
}

#[test]
fn a_profile_gets_another_name_and_color() {
    let mut settings = Settings::with(TWO, &[]);
    settings.act("rename", "work");
    let value = settings
        .driver
        .heard(&names::SHEET_NAME)
        .and_then(|name| name.value);
    assert_eq!(value.as_deref(), Some("Work"));
    // There is nothing to save yet.
    settings.driver.click(&names::SHEET_SAVE);
    settings.settle();
    assert!(settings.driver.find(&names::SHEET_NAME).is_some());

    settings.driver.click(&names::SHEET_NAME);
    settings.driver.press(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    settings.driver.type_text("home");
    settings.driver.press("enter");
    settings.settle();
    assert!(settings.driver.find(&names::SHEET_PROBLEM).is_some());
    settings.driver.type_text("s");
    assert!(settings.driver.find(&names::SHEET_PROBLEM).is_none());
    settings.driver.click(&identity::swatch_name(Identity::Red));
    settings.driver.click(&names::SHEET_SAVE);
    settings.settle();
    assert!(settings.driver.find(&names::SHEET_NAME).is_none());
    assert_eq!(
        settings.names(),
        [pair("work", "homes"), pair("home", "Home")]
    );
    assert!(settings.kept().contains(r#""name":"homes","color":"red""#));
    assert!(settings.says("homes"));
}

#[test]
fn a_new_profile_has_a_free_color_and_a_short_name() {
    let mut settings = Settings::with(TWO, &[]);
    settings.driver.click(&names::ADD_PROFILE);
    settings.settle();
    settings.driver.click(&names::SHEET_NAME);
    settings.driver.type_text(&"x".repeat(81));
    settings.driver.press("enter");
    settings.settle();
    assert_eq!(settings.names()[2].1, "x".repeat(80));
    assert!(settings.kept().ends_with(r#""color":"sky"}]}"#));
    // What is given up is not kept.
    settings.driver.click(&names::ADD_PROFILE);
    settings.settle();
    settings.driver.click(&names::SHEET_NAME);
    settings.driver.type_text("Play");
    settings.driver.click(&names::SHEET_CANCEL);
    settings.settle();
    assert_eq!(settings.names().len(), 3);
}
