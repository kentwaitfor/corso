//! Whose cookies and data a page uses.

use std::collections::BTreeSet;
use std::fmt;

use corso_browser_link::Partition;
use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
use serde::{Deserialize, Deserializer, Serialize};

/// What a profile is known by. It stays when the profile gets another name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ProfileSlug(String);

const DEFAULT: &str = "default";
const LONGEST_SLUG: usize = 48;

impl Default for ProfileSlug {
    fn default() -> Self {
        Self(DEFAULT.into())
    }
}

impl fmt::Display for ProfileSlug {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.write_str(&self.0)
    }
}

impl ProfileSlug {
    pub fn read(slug: &str) -> Option<Self> {
        let is_part = |part: &str| {
            let of_part = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            !part.is_empty() && part.bytes().all(of_part)
        };
        let is_one = slug.len() <= LONGEST_SLUG && slug.split('-').all(is_part);
        is_one.then(|| Self(slug.into()))
    }

    /// As [`Self::read`], but not the one that is always there.
    fn named(slug: &str) -> Option<Self> {
        Self::read(slug).filter(|slug| !slug.is_default())
    }

    pub fn is_default(&self) -> bool {
        self.0 == DEFAULT
    }

    /// How the program with the pages knows it. `None` is the one that is always there.
    pub fn of_program(&self) -> Option<String> {
        (!self.is_default()).then(|| self.0.clone())
    }

    /// Where its pages keep their things. `None` is the place for all that chose nothing.
    pub fn partition(&self) -> Option<Partition> {
        match self.is_default() {
            true => None,
            false => Partition::new(format!("profile-{self}")),
        }
    }

    /// One that Paseo would not take is the default one.
    pub(crate) fn kept<'de, D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let kept = serde_json::Value::deserialize(from)?;
        Ok(kept.as_str().and_then(Self::read).unwrap_or_default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileColor {
    Violet,
    Sky,
    Emerald,
    Orange,
    Pink,
    Indigo,
    Teal,
    Red,
    Amber,
    Blue,
}

impl ProfileColor {
    /// In the order in which new profiles get them.
    pub const ALL: [Self; 10] = [
        Self::Violet,
        Self::Sky,
        Self::Emerald,
        Self::Orange,
        Self::Pink,
        Self::Indigo,
        Self::Teal,
        Self::Red,
        Self::Amber,
        Self::Blue,
    ];
}

/// Without the space around it, and neither empty nor long.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ProfileName(String);

impl ProfileName {
    const LONGEST: usize = 80;

    pub fn new(typed: &str) -> Option<Self> {
        let name = trim(typed);
        // JavaScript counts like this.
        let length = name.encode_utf16().count();
        (1..=Self::LONGEST)
            .contains(&length)
            .then(|| Self(name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same for all names that are too much alike to be of two profiles.
    fn key(&self) -> String {
        let composed = ComposingNormalizer::new_nfc().normalize(&self.0);
        composed.to_lowercase()
    }

    /// Letters and digits of it that a slug can have, which may be none.
    fn folded(&self) -> String {
        let category = CodePointMapData::<GeneralCategory>::new();
        let is_mark = |letter: &char| GeneralCategoryGroup::Mark.contains(category.get(*letter));
        let plain = DecomposingNormalizer::new_nfkd().normalize(&self.0);
        let plain: String = plain.chars().filter(|letter| !is_mark(letter)).collect();
        let mut slug = String::new();
        for letter in plain.to_lowercase().chars() {
            if letter.is_ascii_alphanumeric() {
                slug.push(letter);
            } else if !slug.ends_with('-') {
                slug.push('-');
            }
        }
        slug.truncate(LONGEST_SLUG);
        slug.trim_matches('-').into()
    }
}

impl<'de> Deserialize<'de> for ProfileName {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let kept = String::deserialize(from)?;
        Self::new(&kept).ok_or_else(|| serde::de::Error::custom("not the name of a profile"))
    }
}

/// As JavaScript does it.
fn trim(text: &str) -> &str {
    let is_space =
        |letter: char| letter == '\u{feff}' || (letter.is_whitespace() && letter != '\u{85}');
    text.trim_matches(is_space)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(deserialize_with = "named")]
    slug: ProfileSlug,
    name: ProfileName,
    pub color: ProfileColor,
}

fn named<'de, D: Deserializer<'de>>(from: D) -> Result<ProfileSlug, D::Error> {
    let kept = String::deserialize(from)?;
    ProfileSlug::named(&kept).ok_or_else(|| serde::de::Error::custom("not the slug of a profile"))
}

impl Profile {
    pub fn slug(&self) -> &ProfileSlug {
        &self.slug
    }

    pub fn name(&self) -> &str {
        self.name.as_str()
    }
}

/// Why a profile was not made or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileProblem {
    Duplicate,
    Reserved,
    Invalid,
    /// Somebody has removed it.
    NotFound,
    /// What was kept cannot be read, and is not written over.
    Unreadable,
}

impl ProfileProblem {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Duplicate => "A profile with this name already exists",
            Self::Reserved => "This name is reserved",
            Self::Invalid => "Use up to 80 characters",
            Self::NotFound => "Profile not found",
            Self::Unreadable => "Unable to save profile",
        }
    }
}

/// All profiles but the default one, in the order in which they were made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profiles(Option<Vec<Profile>>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    version: u64,
    profiles: Vec<Profile>,
}

const VERSION: u64 = 1;

impl Profiles {
    /// What Paseo calls it.
    pub const NAME: &str = "browser-profiles";

    /// `None` if nothing was kept yet.
    pub fn read(text: Option<&str>) -> Self {
        let Some(text) = text else {
            return Self(Some(Vec::new()));
        };
        let kept = serde_json::from_str::<Kept>(text).ok();
        let kept = kept.filter(|kept| kept.version == VERSION);
        Self(kept.map(|kept| kept.profiles))
    }

    /// `None` if it could not be read, and so should stay as it is.
    pub fn text(&self) -> Option<String> {
        let kept = Kept {
            version: VERSION,
            profiles: self.0.clone()?,
        };
        serde_json::to_string(&kept).ok()
    }

    pub fn is_readable(&self) -> bool {
        self.0.is_some()
    }

    pub fn all(&self) -> &[Profile] {
        self.0.as_deref().unwrap_or_default()
    }

    /// `None` for the default one, and for one that is not there any more.
    pub fn get(&self, slug: &ProfileSlug) -> Option<&Profile> {
        self.all().iter().find(|profile| profile.slug == *slug)
    }

    /// The first color that no profile has.
    pub fn next_color(&self) -> ProfileColor {
        let is_free = |color: &ProfileColor| self.all().iter().all(|other| other.color != *color);
        let all = ProfileColor::ALL;
        let free = all.into_iter().find(is_free);
        free.unwrap_or(all[self.all().len() % all.len()])
    }

    /// `random` is part of the slug if the name has nothing for one. None of the `retired` slugs comes again.
    pub fn create(
        &mut self,
        typed: &str,
        color: ProfileColor,
        random: &str,
        retired: &BTreeSet<ProfileSlug>,
    ) -> Result<ProfileSlug, ProfileProblem> {
        let name = ProfileName::new(typed).ok_or(ProfileProblem::Invalid)?;
        let key = name.key();
        if key == DEFAULT {
            return Err(ProfileProblem::Reserved);
        }
        let profiles = self.0.as_mut().ok_or(ProfileProblem::Unreadable)?;
        if profiles.iter().any(|other| other.name.key() == key) {
            return Err(ProfileProblem::Duplicate);
        }
        let folded = match name.folded() {
            folded if folded.is_empty() => format!("profile-{random}"),
            folded => folded,
        };
        let base = ProfileSlug::named(&folded).ok_or(ProfileProblem::Reserved)?;
        let is_free = |slug: &ProfileSlug| {
            !retired.contains(slug) && profiles.iter().all(|other| other.slug != *slug)
        };
        let slug = if is_free(&base) {
            base
        } else {
            let mut others = (2_u32..).map(|number| base.numbered(number));
            others.find(is_free).ok_or(ProfileProblem::Reserved)?
        };
        profiles.push(Profile {
            slug: slug.clone(),
            name,
            color,
        });
        Ok(slug)
    }

    /// Its pages keep what they have.
    pub fn rename(
        &mut self,
        slug: &ProfileSlug,
        typed: &str,
        color: ProfileColor,
    ) -> Result<(), ProfileProblem> {
        let name = ProfileName::new(typed).ok_or(ProfileProblem::Invalid)?;
        let key = name.key();
        if slug.is_default() || key == DEFAULT {
            return Err(ProfileProblem::Reserved);
        }
        let profiles = self.0.as_mut().ok_or(ProfileProblem::Unreadable)?;
        let (own, others): (Vec<_>, Vec<_>) =
            profiles.iter_mut().partition(|other| other.slug == *slug);
        let own = own.into_iter().next().ok_or(ProfileProblem::NotFound)?;
        if others.iter().any(|other| other.name.key() == key) {
            return Err(ProfileProblem::Duplicate);
        }
        (own.name, own.color) = (name, color);
        Ok(())
    }

    pub fn remove(&mut self, slug: &ProfileSlug) -> Result<(), ProfileProblem> {
        if slug.is_default() {
            return Err(ProfileProblem::Reserved);
        }
        let profiles = self.0.as_mut().ok_or(ProfileProblem::Unreadable)?;
        let is_own = |other: &Profile| other.slug == *slug;
        let at = profiles.iter().position(is_own);
        profiles.remove(at.ok_or(ProfileProblem::NotFound)?);
        Ok(())
    }
}

impl ProfileSlug {
    fn numbered(&self, number: u32) -> Self {
        let end = format!("-{number}");
        let most = self.0.len().min(LONGEST_SLUG - end.len());
        Self(format!("{}{end}", self.0[..most].trim_end_matches('-')))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(profiles: &mut Profiles, name: &str) -> Result<String, ProfileProblem> {
        let color = profiles.next_color();
        let slug = profiles.create(name, color, "1a2b3c4d", &BTreeSet::new())?;
        Ok(slug.to_string())
    }

    #[test]
    fn slugs_are_short_and_different() {
        let mut profiles = Profiles::read(None);
        let (at_most, longer) = ("x".repeat(48), "x".repeat(49));
        let names = [" Café ", "Cafe", &at_most, &longer, "公司", "Éa / b"];
        let slugs = names.map(|name| create(&mut profiles, name).unwrap());
        let shortened = format!("{}-2", "x".repeat(46));
        let right = [
            "cafe",
            "cafe-2",
            &at_most,
            &shortened,
            "profile-1a2b3c4d",
            "ea-b",
        ];
        assert_eq!(slugs, right);
        assert_eq!(profiles.all()[0].name(), "Café");
        let colors: Vec<_> = profiles.all().iter().map(|profile| profile.color).collect();
        assert_eq!(colors, ProfileColor::ALL[..6]);
        assert_eq!(Profiles::read(profiles.text().as_deref()), profiles);
    }

    #[test]
    fn colors_start_again_after_the_last() {
        let mut profiles = Profiles::read(None);
        for name in 0..11 {
            create(&mut profiles, &name.to_string()).unwrap();
        }
        assert_eq!(profiles.all()[10].color, ProfileColor::Violet);
        assert_eq!(profiles.next_color(), ProfileColor::Sky);
    }

    #[test]
    fn some_names_are_not_taken() {
        let mut profiles = Profiles::read(None);
        create(&mut profiles, "Work").unwrap();
        create(&mut profiles, "Cafe\u{301} 1").unwrap();
        create(&mut profiles, &"é".repeat(80)).unwrap();
        for (name, right) in [
            ("  ", ProfileProblem::Invalid),
            (&"a".repeat(81), ProfileProblem::Invalid),
            ("Default", ProfileProblem::Reserved),
            ("  default  ", ProfileProblem::Reserved),
            ("Défault", ProfileProblem::Reserved),
            ("work", ProfileProblem::Duplicate),
            ("Caf\u{e9} 1", ProfileProblem::Duplicate),
        ] {
            assert_eq!(create(&mut profiles, name), Err(right), "{name}");
        }
        assert_eq!(profiles.all().len(), 3);
    }

    #[test]
    fn a_profile_gets_another_name_and_keeps_its_place() {
        let mut profiles = Profiles::read(None);
        for name in ["Work", "Home"] {
            create(&mut profiles, name).unwrap();
        }
        let work = ProfileSlug::read("work").unwrap();
        let mut rename = |slug: &ProfileSlug, name: &str| {
            let renamed = profiles.rename(slug, name, ProfileColor::Teal);
            let shown = |one: &Profile| format!("{}={}", one.slug(), one.name());
            let shown: Vec<_> = profiles.all().iter().map(shown).collect();
            (renamed, shown.join(" "))
        };
        let before = "work=Work home=Home".to_owned();
        for (slug, name, problem) in [
            (&work, " ", ProfileProblem::Invalid),
            (&work, "default", ProfileProblem::Reserved),
            (&ProfileSlug::default(), "Mine", ProfileProblem::Reserved),
            (&work, "HOME", ProfileProblem::Duplicate),
            (
                &ProfileSlug::read("gone").unwrap(),
                "Home",
                ProfileProblem::NotFound,
            ),
        ] {
            assert_eq!(rename(slug, name), (Err(problem), before.clone()), "{name}");
        }
        // Its own name is no other one's.
        assert_eq!(
            rename(&work, "WORK"),
            (Ok(()), "work=WORK home=Home".into())
        );
        assert_eq!(
            rename(&work, " Office "),
            (Ok(()), "work=Office home=Home".into())
        );
        assert_eq!(profiles.all()[0].color, ProfileColor::Teal);
    }

    #[test]
    fn one_that_was_removed_does_not_come_back() {
        let mut profiles = Profiles::read(None);
        create(&mut profiles, "Work").unwrap();
        let work = ProfileSlug::read("work").unwrap();
        assert_eq!(
            profiles.remove(&ProfileSlug::default()),
            Err(ProfileProblem::Reserved)
        );
        assert_eq!(profiles.remove(&work), Ok(()));
        assert_eq!(profiles.remove(&work), Err(ProfileProblem::NotFound));
        assert!(profiles.all().is_empty());
        let retired = BTreeSet::from([work]);
        let again = profiles.create("Work", ProfileColor::Sky, "1a2b3c4d", &retired);
        assert_eq!(again.unwrap().to_string(), "work-2");
    }

    #[test]
    fn what_cannot_be_read_stays() {
        let row = r#"{"slug":"work","name":"Work","color":"sky"}"#;
        let kept = |profiles: &str| format!(r#"{{"version":1,"profiles":[{profiles}]}}"#);
        assert!(Profiles::read(Some(&kept(row))).is_readable());
        for text in [
            "{".to_owned(),
            r#"{"version":2,"profiles":[]}"#.into(),
            r#"{"version":1,"profiles":[],"more":1}"#.into(),
            kept(&row.replace("sky", "neon")),
            kept(&row.replace("work", "default")),
            kept(&row.replace("work", "-work")),
            kept(&row.replace("Work", " ")),
            kept(&row.replace("}", r#","more":1}"#)),
        ] {
            let mut profiles = Profiles::read(Some(&text));
            assert!(!profiles.is_readable(), "{text}");
            assert_eq!(profiles.text(), None);
            assert_eq!(
                create(&mut profiles, "Next"),
                Err(ProfileProblem::Unreadable)
            );
            let work = ProfileSlug::read("work").unwrap();
            let renamed = profiles.rename(&work, "Next", ProfileColor::Sky);
            assert_eq!(renamed, Err(ProfileProblem::Unreadable));
            assert_eq!(profiles.remove(&work), Err(ProfileProblem::Unreadable));
        }
    }

    #[test]
    fn each_has_a_place_of_its_own() {
        assert_eq!(ProfileSlug::default().partition(), None);
        let slug = ProfileSlug::read("work-2").unwrap();
        let partition = slug.partition().unwrap();
        assert_eq!(partition.name().as_str(), "profile-work-2");
        assert_eq!(partition.name().profile(), Some("work-2"));
    }
}
