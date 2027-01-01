//! Keeps Chromium from contacting anybody by itself. Only pages may do that.
//!
//! The usual switches for this are not enough: Chromium still asked Google for the time, for updates and for one more
//! address. What cannot be switched off gets an address where nobody answers.

use cef::{ImplPreferenceManager, ImplValue, RequestContext};

/// Nobody listens there.
const NOBODY: &str = "http://127.0.0.1:9/";

pub const SWITCHES: &[&str] = &[
    // A page that failed stays so until somebody loads it again.
    "disable-auto-reload",
    "disable-background-networking",
    "disable-client-side-phishing-detection",
    "disable-component-update",
    "disable-default-apps",
    "disable-domain-reliability",
    "disable-extensions",
    "disable-sync",
    "no-first-run",
    "no-pings",
];

pub fn values() -> [(&'static str, String); 3] {
    let features = [
        // These two write down where pages were.
        "RecordMediaEngagementScores",
        "SegmentationPlatformFeature",
        "AimEnabled",
        "AimServerEligibilityEnabled",
        "AutofillServerCommunication",
        // For these, a Mac starts one more program that is not confined. Pages get no notifications.
        "NativeNotifications",
        "NetworkTimeServiceQuerying",
        "SystemNotifications",
    ];
    [
        ("disable-features", features.join(",")),
        ("google-base-url", NOBODY.into()),
        ("component-updater", format!("url-source={NOBODY}")),
    ]
}

/// Settings of the profile that are on or off.
const OFF: &[&str] = &[
    "alternate_error_pages.enabled",
    "safebrowsing.enabled",
    "search.suggest_enabled",
];

/// Settings of the profile that are on.
const ON: &[&str] = &[
    // Paseo's Chromium has no history at all.
    "history.saving_disabled",
];

/// Where Chromium writes down which sites somebody uses, and nothing switches that off.
const USED_SITES: &str = "profile.content_settings.exceptions.site_engagement";

/// Settings of the profile that hold a number.
const NUMBERS: &[(&str, i32)] = &[
    // Never look up addresses before somebody goes there.
    ("net.network_prediction_options", 2),
    // As in Paseo, a page may open windows at any time, and not only after a press.
    ("profile.default_content_setting_values.popups", 1),
];

/// Gives whether Chromium took it. Without a value, it is as it was at first.
fn set(profile: &RequestContext, name: &str, mut value: Option<cef::Value>) -> bool {
    let mut error = cef::CefString::from("");
    let is_set = profile.set_preference(Some(&name.into()), value.as_mut(), Some(&mut error)) == 1;
    if !is_set {
        eprintln!("Chromium does not take the setting {name}: {error}");
    }
    is_set
}

pub fn forget_used_sites(profile: &RequestContext) -> bool {
    set(profile, USED_SITES, None)
}

pub fn set_profile(profile: &RequestContext) {
    let set = |name: &str, fill: &dyn Fn(&cef::Value)| {
        let value = cef::value_create();
        if let Some(value) = &value {
            fill(value);
        }
        set(profile, name, value);
    };
    for (names, is_on) in [(OFF, 0), (ON, 1)] {
        for name in names {
            set(name, &|value| {
                value.set_bool(is_on);
            });
        }
    }
    for (name, number) in NUMBERS {
        set(name, &|value| {
            value.set_int(*number);
        });
    }
}
