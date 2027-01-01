//! How an app presents itself to a daemon, for the list of devices.

use corso_protocol::{HelloClientInfo, HelloClientPlatform};

/// The desktop app on a machine with this name and system.
pub fn desktop(
    platform: HelloClientPlatform,
    name: &str,
    version: Option<&str>,
) -> HelloClientInfo {
    let system = match platform {
        HelloClientPlatform::Macos => Some("macOS"),
        HelloClientPlatform::Linux => Some("Linux"),
        HelloClientPlatform::Windows => Some("Windows"),
        _ => None,
    };
    HelloClientInfo {
        name: cut(name, 128),
        os_name: system.map(str::to_owned),
        os_version: version.and_then(|version| cut(version, 48)),
        ..of("desktop", platform)
    }
}

/// How the desktop app calls a machine by its name in the network.
pub fn machine(network_name: &str) -> String {
    let end = network_name.len().checked_sub(".local".len());
    let end = end.filter(|end| {
        let end = network_name.get(*end..);
        end.is_some_and(|end| end.eq_ignore_ascii_case(".local"))
    });
    let name = &network_name[..end.unwrap_or(network_name.len())];
    cut(name, 120).unwrap_or_else(|| "Desktop".into())
}

/// The name of a Linux from the text of its `/etc/os-release`.
pub fn linux(release: &str) -> Option<String> {
    let mut lines = release.lines();
    let name = lines.find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
    let quoted = |quote| name.strip_prefix(quote)?.strip_suffix(quote);
    cut(quoted('"').or(quoted('\'')).unwrap_or(name), 48)
}

/// The app on an iPhone or an iPad.
pub fn apple(system: &str, version: &str, is_pad: bool, name: Option<&str>) -> HelloClientInfo {
    let (model, usual) = if is_pad {
        ("iPad", "iPadOS")
    } else {
        ("iPhone", "iOS")
    };
    HelloClientInfo {
        name: name
            .and_then(|name| cut(name, 128))
            .or_else(|| Some(model.into())),
        os_name: cut(system, 48).or_else(|| Some(usual.into())),
        os_version: cut(version, 48),
        device_model: Some(model.into()),
        ..of("mobile", HelloClientPlatform::Ios)
    }
}

/// What a browser says of itself besides its long text.
#[derive(Debug, Clone, Default)]
pub struct Hints {
    pub platform: Option<String>,
    pub brands: Vec<String>,
}

/// The app in a browser that sends this text with each request.
pub fn browser(agent: &str, hints: &Hints) -> HelloClientInfo {
    let browser = brand(&hints.brands).or_else(|| browser_of(agent));
    let hinted = hints.platform.as_deref().and_then(system_hinted);
    let system = hinted.or_else(|| system_of(agent));
    HelloClientInfo {
        name: browser.map(|browser| match system {
            Some(system) => format!("{browser} on {system}"),
            None => browser.into(),
        }),
        browser_name: browser.map(str::to_owned),
        os_name: system.map(str::to_owned),
        ..of("web", HelloClientPlatform::Web)
    }
}

fn of(kind: &str, platform: HelloClientPlatform) -> HelloClientInfo {
    HelloClientInfo {
        name: None,
        platform: Some(platform),
        app_kind: Some(kind.into()),
        os_name: None,
        os_version: None,
        device_model: None,
        browser_name: None,
    }
}

/// The daemon takes no longer texts. It counts as JavaScript does.
fn cut(text: &str, most: usize) -> Option<String> {
    let mut left = most;
    let fits = |letter: &char| {
        let fits = letter.len_utf16() <= left;
        left = if fits { left - letter.len_utf16() } else { 0 };
        fits
    };
    let text: String = text.trim().chars().take_while(fits).collect();
    (!text.is_empty()).then_some(text)
}

fn brand(brands: &[String]) -> Option<&'static str> {
    const KNOWN: [(&str, &str); 5] = [
        ("microsoft edge", "Edge"),
        ("opera", "Opera"),
        ("brave", "Brave"),
        ("google chrome", "Chrome"),
        ("chromium", "Chrome"),
    ];
    let brands: Vec<_> = brands.iter().map(|brand| brand.to_lowercase()).collect();
    let is_there = |name: &str| brands.iter().any(|brand| brand.contains(name));
    let known = KNOWN.iter().find(|(name, _)| is_there(name));
    known.map(|(_, label)| *label)
}

fn browser_of(agent: &str) -> Option<&'static str> {
    let has = |names: &[&str]| names.iter().any(|name| agent.contains(name));
    let is_chrome = has(&["Chrome/", "CriOS/"]);
    if has(&["Edg/", "EdgA/", "EdgiOS/"]) {
        Some("Edge")
    } else if has(&["OPR/"]) {
        Some("Opera")
    } else if has(&["Firefox/", "FxiOS/"]) {
        Some("Firefox")
    } else if is_chrome {
        Some("Chrome")
    } else if has(&["Safari/"]) {
        Some("Safari")
    } else {
        None
    }
}

fn system_hinted(platform: &str) -> Option<&'static str> {
    Some(match platform.trim().to_lowercase().as_str() {
        "macos" | "mac os" | "macintel" => "macOS",
        "windows" | "win32" => "Windows",
        "linux" => "Linux",
        "android" => "Android",
        "ios" => "iOS",
        "chrome os" | "chromeos" => "ChromeOS",
        _ => return None,
    })
}

fn system_of(agent: &str) -> Option<&'static str> {
    const KNOWN: [(&[&str], &str); 6] = [
        (&["iPhone", "iPad", "iPod"], "iOS"),
        (&["Android"], "Android"),
        (&["CrOS"], "ChromeOS"),
        (&["Windows NT", "Win64", "WOW64"], "Windows"),
        (&["Macintosh", "Mac OS X"], "macOS"),
        (&["Linux", "X11"], "Linux"),
    ];
    let known = KNOWN
        .iter()
        .find(|(names, _)| names.iter().any(|name| agent.contains(name)));
    known.map(|(_, label)| *label)
}
