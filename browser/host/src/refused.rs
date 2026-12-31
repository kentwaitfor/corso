//! What pages may not do.
//!
//! Paseo allows the whole screen and copying, and nothing else that a page has to ask for. Chromium would ask, and it
//! allows some of it without a question, such as keeping the screen on.

use std::collections::BTreeMap;
use std::os::raw::c_int;

use cef::{
    BrowserHost, CefString, ContentSettingTypes as Setting, ContentSettingValues, ImplBrowserHost,
    ImplPreferenceManager, ImplRequestContext, ImplValue, RequestContext,
    preference_manager_get_global, value_create,
};
use serde_json::json;

const REFUSED: &[Setting] = &[
    Setting::BACKGROUND_SYNC,
    Setting::BLUETOOTH_GUARD,
    Setting::BLUETOOTH_SCANNING,
    Setting::CAMERA_PAN_TILT_ZOOM,
    Setting::CAPTURED_SURFACE_CONTROL,
    Setting::CLIPBOARD_READ_WRITE,
    Setting::GEOLOCATION,
    Setting::HID_GUARD,
    Setting::IDLE_DETECTION,
    Setting::KEYBOARD_LOCK,
    Setting::LOCAL_FONTS,
    Setting::LOCAL_NETWORK,
    Setting::LOCAL_NETWORK_ACCESS,
    Setting::LOOPBACK_NETWORK,
    Setting::MEDIASTREAM_CAMERA,
    Setting::MEDIASTREAM_MIC,
    Setting::MIDI_SYSEX,
    Setting::NOTIFICATIONS,
    Setting::PAYMENT_HANDLER,
    Setting::PERSISTENT_STORAGE,
    Setting::POINTER_LOCK,
    Setting::SENSORS,
    Setting::SERIAL_GUARD,
    Setting::SPEAKER_SELECTION,
    Setting::STORAGE_ACCESS,
    Setting::TOP_LEVEL_STORAGE_ACCESS,
    Setting::USB_GUARD,
    Setting::WEB_APP_INSTALLATION,
    Setting::WINDOW_MANAGEMENT,
];

/// The settings of the profile have no place for these, by their names in the tools for developers.
const WITHOUT_SETTING: &[&str] = &[
    "background-fetch",
    "display-capture",
    "keyboard-lock",
    "pointer-lock",
    "screen-wake-lock",
    "storage-access",
];

/// Pages have none of these functions of Chromium. They can still ask for files with a field, and save them as downloads.
///
/// With `FileSystemAccessLocal` a page picks files to change them later. Paseo refuses that later. Chromium wants to ask
/// then, but crashes, because there is no window of its own.
pub const MISSING: &str = "FileSystemAccessLocal";

/// The messages of [`refuse_rest`] have numbers from here on.
const NUMBER: c_int = 100;

pub fn refuse(profile: &RequestContext) {
    for setting in REFUSED {
        // Without an address, it is for all pages.
        profile.set_content_setting(None, None, *setting, ContentSettingValues::BLOCK);
    }
}

/// Refuses all pages in the profile with this folder what [`refuse`] cannot. The profile has to be open already. This is
/// so as long as the page of this host is open, so it has to be one that stays.
///
/// Chromium takes it to be about the profile that was used last, whichever page says it. It looks that up at once, so the
/// usual one can come back right after.
pub fn refuse_rest(host: &BrowserHost, folder: &str) {
    set_last_used(folder);
    for (id, name) in (NUMBER..).zip(WITHOUT_SETTING) {
        let message = json!({
            "id": id,
            "method": "Browser.setPermission",
            "params": { "permission": { "name": name }, "setting": "denied" },
        });
        if host.send_dev_tools_message(Some(message.to_string().as_bytes())) != 1 {
            eprintln!("Chromium does not refuse {name}.");
        }
    }
    set_last_used(USUAL);
}

/// The folder of the profile for pages that need no other one.
pub const USUAL: &str = "Default";

fn set_last_used(folder: &str) {
    let Some(settings) = preference_manager_get_global() else {
        eprintln!("Chromium has no settings for all profiles.");
        return;
    };
    let mut value = value_create();
    if let Some(value) = &value {
        value.set_string(Some(&folder.into()));
    }
    let mut error = CefString::from("");
    let name = "profile.last_used".into();
    if settings.set_preference(Some(&name), value.as_mut(), Some(&mut error)) != 1 {
        eprintln!("Chromium does not change the profile that was used last: {error}");
    }
}

/// What a page that asks is told of these, unless it is "denied".
const TOLD: &[(&str, &str)] = &[("storage-access", "prompt")];

/// The names that a page can ask about, without those that Paseo allows.
const ASKED: &[&str] = &[
    "accelerometer",
    "background-fetch",
    "background-sync",
    "camera",
    "captured-surface-control",
    "clipboard-read",
    "display-capture",
    "geolocation",
    "gyroscope",
    "idle-detection",
    "keyboard-lock",
    "local-fonts",
    "local-network",
    "local-network-access",
    "loopback-network",
    "magnetometer",
    "microphone",
    "midi",
    "notifications",
    "payment-handler",
    "periodic-background-sync",
    "persistent-storage",
    "pointer-lock",
    "push",
    "screen-wake-lock",
    "storage-access",
    "window-management",
];

/// Gives in a page with a safe address what it may do that it should not, and `null` if there is nothing.
///
/// Chromium can take all of the above and still allow it, such as when it opened another profile than it should.
pub fn question() -> String {
    let (asked, told) = (
        json!(ASKED),
        json!(BTreeMap::from_iter(TOLD.iter().copied())),
    );
    format!(
        "(async () => {{
            const [asked, told, wrong] = [{asked}, {told}, []];
            for (const name of asked) {{
                const {{ state }} = await navigator.permissions.query({{ name, userVisibleOnly: true }});
                if (state !== (told[name] ?? 'denied')) wrong.push(`${{name}}: ${{state}}`);
            }}
            return wrong.length === 0 ? null : wrong.join(', ');
        }})()"
    )
}
