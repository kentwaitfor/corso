//! The cases of the original's `client-info.test.ts`, without those for Android.

use corso_devices::identity::{Hints, apple, browser, desktop, linux, machine};
use corso_protocol::{HelloClientInfo, HelloClientPlatform as Platform};

fn info(kind: &str, platform: Platform, name: &str, system: &str) -> HelloClientInfo {
    HelloClientInfo {
        name: Some(name.into()),
        platform: Some(platform),
        app_kind: Some(kind.into()),
        os_name: Some(system.into()),
        os_version: None,
        device_model: None,
        browser_name: None,
    }
}

#[test]
fn a_desktop_says_its_name_and_system() {
    let expected = HelloClientInfo {
        os_version: Some("15.3.1".into()),
        ..info("desktop", Platform::Macos, "MacBook Pro", "macOS")
    };
    let mac = desktop(Platform::Macos, "MacBook Pro", Some("15.3.1"));
    assert_eq!(mac, expected);
    let expected = HelloClientInfo {
        os_version: Some("Ubuntu 24.04.1 LTS".into()),
        ..info("desktop", Platform::Linux, "workstation", "Linux")
    };
    let version = Some("Ubuntu 24.04.1 LTS");
    assert_eq!(desktop(Platform::Linux, "workstation", version), expected);
}

#[test]
fn the_name_of_a_machine_has_no_ending() {
    assert_eq!(machine("Studio.local"), "Studio");
    assert_eq!(machine("studio.LOCAL"), "studio");
    assert_eq!(machine("box.example.com"), "box.example.com");
    assert_eq!(machine(" .local"), "Desktop");
    assert_eq!(machine("é"), "é");
    assert_eq!(machine(&"a".repeat(200)).len(), 120);
}

#[test]
fn a_linux_is_called_as_its_file_says() {
    let name = |line: &str| linux(&format!("ID=x\n{line}\nVERSION_ID=\"1\"\n"));
    let ubuntu = "Ubuntu 24.04.1 LTS";
    assert_eq!(name(&format!("PRETTY_NAME=\"{ubuntu}\"")).unwrap(), ubuntu);
    assert_eq!(name(&format!("PRETTY_NAME='{ubuntu}'")).unwrap(), ubuntu);
    assert_eq!(name("PRETTY_NAME=Arch").unwrap(), "Arch");
    assert_eq!(name("PRETTY_NAME=\"\""), None);
    assert_eq!(name("NAME=Arch"), None);
}

#[test]
fn a_browser_is_known_by_what_it_sends() {
    const MAC: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)";
    let is = |agent: &str, hints: &Hints, browser_is: &str, system: &str| {
        let expected = HelloClientInfo {
            browser_name: Some(browser_is.into()),
            ..info(
                "web",
                Platform::Web,
                &format!("{browser_is} on {system}"),
                system,
            )
        };
        assert_eq!(browser(agent, hints), expected);
    };
    let none = Hints::default();
    let chrome = "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
    is(&format!("{MAC} {chrome}"), &none, "Chrome", "macOS");
    let firefox =
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0";
    is(firefox, &none, "Firefox", "Windows");
    let safari = "AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.2 Safari/605.1.15";
    is(&format!("{MAC} {safari}"), &none, "Safari", "macOS");
    let hints = Hints {
        platform: Some("Linux".into()),
        brands: vec!["Microsoft Edge".into()],
    };
    let edge = format!("Mozilla/5.0 (X11; Linux x86_64) {chrome} Edg/131.0.0.0");
    is(&edge, &hints, "Edge", "Linux");
    assert_eq!(browser("curl/8", &none).name, None);
}

#[test]
fn an_iphone_and_an_ipad() {
    let expected = HelloClientInfo {
        os_version: Some("18.3".into()),
        device_model: Some("iPhone".into()),
        ..info("mobile", Platform::Ios, "iPhone", "iOS")
    };
    assert_eq!(apple("iOS", "18.3", false, Some("iPhone")), expected);
    let expected = HelloClientInfo {
        os_version: Some("18.3".into()),
        device_model: Some("iPad".into()),
        ..info("mobile", Platform::Ios, "iPad", "iPadOS")
    };
    assert_eq!(apple("iPadOS", "18.3", true, None), expected);
}
