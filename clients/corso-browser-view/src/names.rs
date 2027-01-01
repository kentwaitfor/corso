//! The names of what is drawn here. Paseo has only one for the page, and labels for the rest.

use corso_browser::{BrowserId, ProfileSlug};
use corso_ui::names::Name;

pub const BACK: Name = Name::new("browser-back");
pub const FORWARD: Name = Name::new("browser-forward");
pub const REFRESH: Name = Name::new("browser-refresh");
pub const ADDRESS: Name = Name::new("browser-url");
pub const DEVICES: Name = Name::new("browser-device-size");
pub const DEVICE_MENU: Name = Name::new("browser-device-size-menu");
pub const PROFILES: Name = Name::new("browser-profile-picker");
pub const PROFILE_MENU: Name = Name::new("browser-profile-menu");
pub const NEW_PROFILE: Name = Name::new("browser-profile-create-trigger");
pub const PROFILE_NAME: Name = Name::new("browser-create-profile-input");
pub const PROFILE_COLORS: Name = Name::new("browser-create-profile-colors");
pub const CREATE_PROFILE: Name = Name::new("browser-create-profile-submit");
pub const PROFILE_PROBLEM: Name = Name::new("browser-create-profile-error");
/// Reads the profiles again.
pub const RETRY: Name = Name::new("browser-profiles-retry");
/// Whether the page comes through the computer of its workspace.
pub const ROUTING: Name = Name::new("browser-routing-pill");
/// Why no page can come through it.
pub const NO_ROUTE: Name = Name::new("browser-proxy-status");
pub const ROUTE_SPINNER: Name = Name::new("browser-proxy-spinner");
pub const BROWSE_LOCALLY: Name = Name::new("browser-proxy-browse-locally");
pub const TRY_ROUTE_AGAIN: Name = Name::new("browser-proxy-retry");
pub const TOOLS: Name = Name::new("browser-dev-tools");
/// Paseo calls these two "Annotate element" and "Screenshot element".
pub const PICK: Name = Name::new("browser-annotate-element");
pub const PICTURE: Name = Name::new("browser-screenshot-element");
/// Where the person says something about an element.
pub const CARD: Name = Name::new("browser-element-card");
pub const CLOSE_CARD: Name = Name::new("browser-element-close");
/// What the element is.
pub const ELEMENT: Name = Name::new("browser-element-label");
pub const COMMENT: Name = Name::new("browser-element-comment");
pub const COMMENT_FRAME: Name = Name::new("browser-element-comment-frame");
pub const CANCEL_CARD: Name = Name::new("browser-element-cancel");
pub const ATTACH: Name = Name::new("browser-element-attach");
/// The one that opens in the page.
pub const PAGE_MENU: Name = Name::new("browser-page-menu");
pub const ERROR: Name = Name::new("browser-error");
pub const TROUBLE: Name = Name::new("browser-unavailable");
pub const START_AGAIN: Name = Name::new("browser-start-again");
/// These are about the download of the program. Not in Paseo.
pub const DOWNLOAD: Name = Name::new("browser-download");
pub const CANCEL_DOWNLOAD: Name = Name::new("browser-download-cancel");
pub const PROGRESS: Name = Name::new("browser-download-progress");
pub const NEWER: Name = Name::new("browser-newer");
pub const RENEW: Name = Name::new("browser-renew");

/// The profiles in the settings.
pub const PROFILES_CARD: Name = Name::new("settings-browser-profiles-card");
/// What the title says of itself. Not in Paseo.
pub const PROFILES_INFO: Name = Name::new("settings-browser-profiles-info");
pub const CLEAR_DEFAULT: Name = Name::new("settings-browser-profile-clear-default");
pub const ADD_PROFILE: Name = Name::new("settings-browser-profile-add");
pub const ROW_MENU: Name = Name::new("settings-browser-profile-menu-content");
/// The sheet with the name and the color of one.
pub const PROFILE_SHEET: Name = Name::new("settings-browser-profile-modal");
pub const SHEET_NAME: Name = Name::new("settings-browser-profile-name-input");
pub const SHEET_NAME_FRAME: Name = Name::new("settings-browser-profile-name-frame");
pub const SHEET_PROBLEM: Name = Name::new("settings-browser-profile-name-field-error");
pub const SHEET_COLORS: Name = Name::new("settings-browser-profile-color-swatches");
pub const SHEET_CANCEL: Name = Name::new("settings-browser-profile-modal-cancel");
pub const SHEET_SAVE: Name = Name::new("settings-browser-profile-modal-submit");

pub fn row(slug: &ProfileSlug) -> Name {
    Name::of("settings-browser-profile-row", slug)
}

pub fn row_spinner(slug: &ProfileSlug) -> Name {
    Name::of("settings-browser-profile-spinner", slug)
}

/// The button that opens the menu of a profile.
pub fn row_menu(slug: &ProfileSlug) -> Name {
    Name::of("settings-browser-profile-menu", slug)
}

/// `act` is "rename", "clear" or "remove".
pub fn row_act(act: &str, slug: &ProfileSlug) -> Name {
    Name::of(&format!("settings-browser-profile-{act}"), slug)
}

pub fn page(id: &BrowserId) -> Name {
    Name::of("browser-webview-clip", id)
}

/// `index` is its place in the menu.
pub fn page_menu_item(index: usize) -> Name {
    Name::of("browser-page-menu", index)
}

pub fn profile(slug: &ProfileSlug) -> Name {
    Name::of("browser-profile-option", slug)
}

/// `index` is its place among [`corso_browser::DEVICES`].
pub fn device(index: usize) -> Name {
    Name::of("browser-device-size", index)
}
