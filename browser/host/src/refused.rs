//! What pages may not do.
//!
//! Paseo allows the whole screen and copying, and nothing else that a page has to ask for. Chromium would ask, and it
//! allows some of it without a question, such as keeping the screen on.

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

/// Refuses all pages what [`refuse`] cannot. This is so as long as the page of this host is open, so it has to be one
/// that stays.
pub fn refuse_rest(host: &BrowserHost) {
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
}

/// The setting with the folder of the profile that was used last.
const LAST_USED: &str = "profile.last_used";

/// As [`refuse_rest`], for the profile in this folder, which has to be open already.
///
/// What [`refuse_rest`] says is always about the profile that was used last, whichever page says it. Chromium looks that
/// up at once, so the one from before can come back right after.
pub fn refuse_rest_in(host: &BrowserHost, folder: &str) {
    let Some(settings) = preference_manager_get_global() else {
        eprintln!("Chromium has no settings for all profiles.");
        return;
    };
    let last_used = |folder: Option<&CefString>| {
        let mut value = value_create();
        if let Some(value) = &value {
            value.set_string(folder);
        }
        let mut error = CefString::from("");
        if settings.set_preference(Some(&LAST_USED.into()), value.as_mut(), Some(&mut error)) != 1 {
            eprintln!("Chromium does not change the profile that was used last: {error}");
        }
    };
    let before = settings.preference(Some(&LAST_USED.into()));
    let before = before.map(|value| CefString::from(&value.string()));
    last_used(Some(&folder.into()));
    refuse_rest(host);
    last_used(before.as_ref());
}
