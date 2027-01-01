//! The original's own cases.

use corso_changelog::{Release, Section, read};
use serde_json::Value;

const HEAD: &str = "## 1.0.0 - 2026-01-01\n\n";

fn section(title: &str, body: &str) -> Section {
    Section {
        title: title.into(),
        body: body.into(),
    }
}

/// The only release of a changelog.
fn only(changelog: &str) -> Release {
    let mut releases = read(changelog);
    assert_eq!(releases.len(), 1, "{changelog}");
    releases.remove(0)
}

#[test]
fn highlights_and_sections_are_apart() {
    let changelog = "# Changelog\n\nAll changes.\n\n## 0.8.0-beta.1 - 2026-09-08\n\n\
        - **Plugin providers:** Plugins can add providers.\n- **Faster diffs:** Diffs load sooner.\n\n\
        ### Plugins\n\n- Added provider contributions ([#4314](https://example.com/4314))\n\n\
        ### Fixed\n\n- Fixed the mobile terminal keyboard closing\n\n\
        ## 0.7.2 - 2026-09-02\n\n### Fixed\n\n- Fixed a thing\n";
    let releases = [
        Release {
            version: "0.8.0-beta.1".into(),
            date: "2026-09-08".into(),
            highlights: "- **Plugin providers:** Plugins can add providers.\n\
                - **Faster diffs:** Diffs load sooner."
                .into(),
            sections: vec![
                section(
                    "Plugins",
                    "- Added provider contributions ([#4314](https://example.com/4314))",
                ),
                section("Fixed", "- Fixed the mobile terminal keyboard closing"),
            ],
        },
        Release {
            version: "0.7.2".into(),
            date: "2026-09-02".into(),
            highlights: String::new(),
            sections: vec![section("Fixed", "- Fixed a thing")],
        },
    ];
    assert_eq!(read(changelog), releases);
    assert_eq!(read(&changelog.replace('\n', "\r\n")), releases);
    for nothing in ["", "# Changelog\n\nNothing yet.\n"] {
        assert_eq!(read(nothing), []);
    }
}

#[test]
fn a_heading_can_be_written_in_many_ways() {
    for (heading, version, date) in [
        ("## 1.2.3 - 2026-01-01", "1.2.3", "2026-01-01"),
        ("## 1.2.3", "1.2.3", ""),
        ("## [1.2.3] - 2026-01-01", "1.2.3", "2026-01-01"),
        ("## v1.2.3 - 2026-01-01", "1.2.3", "2026-01-01"),
        ("## 1.2.3 — 2026-01-01", "1.2.3", "2026-01-01"),
        ("## 1.2.3 – 2026-01-01", "1.2.3", "2026-01-01"),
        ("## 1.2.3 (2026-01-01)", "1.2.3", "2026-01-01"),
        ("## 1.2.3 - January 1, 2026", "1.2.3", "January 1, 2026"),
        (
            "## [1.2.3](https://example.com/v1.2.3) - 2026-01-01",
            "1.2.3",
            "2026-01-01",
        ),
        ("## Unreleased", "Unreleased", ""),
        ("## [Unreleased]", "Unreleased", ""),
        ("##   1.2.3   -   2026-01-01   ", "1.2.3", "2026-01-01"),
        ("## 1.2.3 - 2026-01-01 ##", "1.2.3", "2026-01-01"),
        ("   ## 1.2.3 - 2026-01-01", "1.2.3", "2026-01-01"),
        ("## 0.8.0-beta.1 - 2026-09-08", "0.8.0-beta.1", "2026-09-08"),
    ] {
        let release = only(&format!("{heading}\n\n- Entry\n"));
        assert_eq!(
            (&*release.version, &*release.date),
            (version, date),
            "{heading}"
        );
    }
}

#[test]
fn only_these_two_headings_count() {
    for text in ["#### Deep\n\n- One", "##notaheading", "Just a note."] {
        let release = only(&format!("{HEAD}{text}\n"));
        assert_eq!((&*release.highlights, release.sections.len()), (text, 0));
    }
    let release = only(&format!(
        "{HEAD}### Fixed\n\n### Added ###\n\n- One\n\n###\n\n- Two"
    ));
    let sections = [
        section("Fixed", ""),
        section("Added", "- One"),
        section("", "- Two"),
    ];
    assert_eq!(release.sections, sections);
    let twice = read("## 1.0.0 - 2026-01-02\n\n- Two\n\n## 1.0.0 - 2026-01-01\n\n- One\n");
    let dates: Vec<_> = twice.iter().map(|release| &*release.date).collect();
    assert_eq!(dates, ["2026-01-02", "2026-01-01"]);
}

#[test]
fn a_heading_in_code_is_none() {
    let code = "```md\n## 9.9.9 - 2099-01-01\n### Fake section\n```\n\n- Real entry";
    let release = only(&format!("{HEAD}### Added\n\n{code}"));
    assert_eq!(release.sections, [section("Added", code)]);
    only(&format!("{HEAD}~~~~\n## 9.9.9\n```\n~~~~\n\n- Real entry"));
    only(&format!(
        "{HEAD}- Entry with a sample\n\n  ```\n  ## 9.9.9\n  ```"
    ));
}

#[test]
fn all_else_stays_as_it_was_written() {
    let body = "> [!WARNING]\n> This release drops macOS 12.\n\n| Platform | Status |\n| --- | --- |\n\
        | macOS | Shipped |\n\n<details><summary>More</summary>Hidden</details>";
    let release = only(&format!("{HEAD}### Notes\n\n{body}"));
    assert_eq!(release.sections, [section("Notes", body)]);
}

#[test]
fn a_date_is_written_out() {
    for (written, day) in [
        ("2026-09-08", "September 8, 2026"),
        ("September 8, 2026", "September 8, 2026"),
        ("2026-19-08", "2026-19-08"),
        ("", ""),
    ] {
        assert_eq!(only(&format!("## 1.0.0 - {written}")).day(), day);
    }
}

/// The app, the website and the release scripts of the original read these the same.
#[test]
fn it_is_split_as_the_original_does() {
    let cases: Value = serde_json::from_str(include_str!("original-structure.json")).unwrap();
    let texts = |value: &Value| -> Vec<String> {
        let texts = value.as_array().expect("a list").iter();
        texts
            .map(|text| text.as_str().expect("a text").to_owned())
            .collect()
    };
    let is_text = |line: &String| !line.trim().is_empty();
    for end in ["\n", "\r\n"] {
        let releases = read(&texts(&cases["document"]).join(end));
        let wanted = cases["releases"].as_array().expect("releases");
        assert_eq!(releases.len(), wanted.len());
        for (release, wanted) in releases.iter().zip(wanted) {
            assert_eq!(wanted["version"], release.version);
            assert_eq!(wanted["date"], release.date);
            let lines = release.highlights.split('\n').map(str::to_owned);
            let lines: Vec<_> = lines.filter(is_text).collect();
            let highlights = texts(&wanted["highlights"]);
            let highlights: Vec<_> = highlights.into_iter().filter(is_text).collect();
            assert_eq!(lines, highlights, "{}", release.version);
            let titles: Vec<_> = release
                .sections
                .iter()
                .map(|own| own.title.clone())
                .collect();
            assert_eq!(titles, texts(&wanted["sectionTitles"]));
        }
    }
}
