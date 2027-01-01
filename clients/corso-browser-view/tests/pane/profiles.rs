//! Whose cookies and data a page uses.

use corso_browser::{ProfileSlug, Profiles};
use corso_ui::identity::{self, Identity};
use corso_ui::names::Name;

use super::*;

impl Person {
    fn partition(&self) -> Vec<Option<String>> {
        let of = |ask| match ask {
            Ask::Open { partition, .. } => {
                Some(partition.map(|partition| partition.name().as_str().to_owned()))
            }
            _ => None,
        };
        self.asked().into_iter().filter_map(of).collect()
    }

    fn hears(&mut self, name: &Name) -> String {
        let heard = self.driver.heard(name).expect("it is there");
        heard.label.unwrap_or_default()
    }

    fn keeps(&mut self) -> Option<String> {
        self.driver.update(|_, cx| storage(cx).read(Profiles::NAME))
    }

    fn makes(&mut self, name: &str) {
        self.driver.click(&names::PROFILES);
        self.driver.click(&names::NEW_PROFILE);
        self.driver.type_text(name);
    }
}

const WORK: &str = r#"{"version":1,"profiles":[{"slug":"work","name":"Work","color":"teal"}]}"#;

#[test]
fn a_new_profile_opens_the_page_anew() {
    let mut person = Person::at(Some("localhost:3000"));
    assert_eq!(person.partition(), [None]);
    assert_eq!(person.hears(&names::PROFILES), "Browser profile: Default");
    person.makes("Work");
    person.driver.click(&identity::swatch_name(Identity::Teal));
    person.driver.click(&names::CREATE_PROFILE);
    person.settle();
    assert_eq!(person.partition(), [Some("profile-work".into())]);
    assert_eq!(person.hears(&names::PROFILES), "Browser profile: Work");
    assert_eq!(person.keeps().as_deref(), Some(WORK));
    assert_eq!(person.driver.find(&names::PROFILE_NAME), None);

    person.driver.click(&names::PROFILES);
    person
        .driver
        .click(&names::profile(&ProfileSlug::default()));
    person.settle();
    assert_eq!(person.partition(), [None]);
    // The one that it has already.
    person.driver.click(&names::PROFILES);
    person
        .driver
        .click(&names::profile(&ProfileSlug::default()));
    person.settle();
    assert_eq!(
        person
            .asked()
            .iter()
            .filter(|ask| matches!(ask, Ask::Open { .. }))
            .count(),
        0
    );
}

#[test]
fn a_name_that_is_taken_is_told() {
    let mut person = Person::at(None);
    person.makes("  ");
    person.driver.press("enter");
    assert_eq!(person.keeps(), None);
    person.driver.press("escape");
    for (name, right) in [
        ("default", "This name is reserved"),
        ("Work", ""),
        ("work", "A profile with this name already exists"),
    ] {
        person.makes(name);
        person.driver.press("enter");
        person.settle();
        match right {
            "" => assert_eq!(person.driver.find(&names::PROFILE_PROBLEM), None),
            right => {
                assert_eq!(person.hears(&names::PROFILE_PROBLEM), right);
                // It goes when the name changes.
                person.driver.type_text("!");
                assert_eq!(person.driver.find(&names::PROFILE_PROBLEM), None);
                person.driver.press("escape");
            }
        }
    }
}

#[test]
fn a_page_that_a_page_asked_for_shares_its_profile() {
    let mut person = Person::at(None);
    let (tabs, from) = (person.tabs.clone(), person.id.clone());
    let new = BrowserId("new".into());
    let profile = person.driver.update(|_, cx| {
        storage(cx).write(Profiles::NAME, WORK);
        tabs.update(cx, |tabs, cx| {
            tabs.open_from(&from, new.clone(), None, 6, cx);
            tabs.get(&new).map(|browser| browser.profile().clone())
        })
    });
    assert_eq!(profile, Some(ProfileSlug::default()));
    person.driver.click(&names::PROFILES);
    person.settle();
    let work = ProfileSlug::read("work").unwrap();
    // Read when the menu opened.
    person.driver.click(&names::profile(&work));
    person.settle();
    let tabs = person.tabs.clone();
    let profile = person.driver.update(|_, cx| {
        tabs.update(cx, |tabs, cx| {
            tabs.open_from(&from, new.clone(), None, 6, cx);
            tabs.get(&new).map(|browser| browser.profile().clone())
        })
    });
    assert_eq!(profile, Some(work));
}

#[test]
fn profiles_that_cannot_be_read_are_told() {
    let mut person = Person::at(None);
    person
        .driver
        .update(|_, cx| storage(cx).write(Profiles::NAME, "{"));
    person.makes("Work");
    person.driver.press("enter");
    person.settle();
    assert_eq!(
        person.hears(&names::PROFILE_PROBLEM),
        "Unable to save profile"
    );
    assert_eq!(person.keeps().as_deref(), Some("{"));
    person.driver.press("escape");
    assert_eq!(
        person.hears(&names::ERROR),
        "Unable to open browser profile"
    );
    person
        .driver
        .update(|_, cx| storage(cx).write(Profiles::NAME, WORK));
    person.driver.click(&names::RETRY);
    person.settle();
    assert_eq!(person.driver.find(&names::ERROR), None);
}
