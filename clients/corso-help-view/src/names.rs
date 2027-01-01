//! What tests and screen readers find these elements by.

use corso_ui::names::Name;

pub const HELP_MENU: Name = Name::new("sidebar-help-menu");
pub const SHORTCUTS: Name = Name::new("sidebar-help-shortcuts");
pub const WHATS_NEW: Name = Name::new("sidebar-help-changelog");
pub const RUN_DIAGNOSTICS: Name = Name::new("sidebar-help-diagnostics");
pub const DISCORD: Name = Name::new("sidebar-help-discord");
pub const ISSUE: Name = Name::new("sidebar-help-github");
pub const APP_VERSION: Name = Name::new("sidebar-help-version");

/// With what finds no room in the footer.
pub const REST_MENU: Name = Name::new("sidebar-footer-overflow-menu");

/// In that menu. Elsewhere the list of hosts has a button for it.
pub const MANAGE_HOSTS: Name = Name::new("sidebar-hosts-manage");

pub const MORE_MENU: Name = Name::new("sidebar-more-sheet");
pub const ARCHIVED: Name = Name::new("sidebar-more-archived");

pub const DIAGNOSTICS: Name = Name::new("app-diagnostic-sheet");
pub const REPORT: Name = Name::new("app-diagnostic-report");
pub const COPY: Name = Name::new("app-diagnostic-copy");
pub const REFRESH: Name = Name::new("app-diagnostic-refresh");

/// The sheet with the notes about each release.
pub const NEWS: Name = Name::new("changelog-sheet");
pub const NEWS_PAGE: Name = Name::new("changelog-open-website");
pub const NO_NEWS: Name = Name::new("changelog-error");
pub const RETRY_NEWS: Name = Name::new("changelog-retry");
pub const MORE_NEWS: Name = Name::new("changelog-show-more");
// Not in Paseo.
pub const NEWS_LOADING: Name = Name::new("changelog-loading");

pub fn release(version: &str) -> Name {
    Name::of("changelog-release", version)
}

/// The button that shows more than the highlights. It has no name in Paseo.
pub fn all_changes(version: &str) -> Name {
    Name::of("changelog-all-changes", version)
}

/// The version of a host's daemon in the menu.
pub fn host_version(id: &str) -> Name {
    Name::of("sidebar-help-host-version", id)
}

/// How far the report is with one part.
pub fn progress(part: &str) -> Name {
    Name::of("app-diagnostic-progress", part)
}

// Not in Paseo, where nothing of this screen has a name.
pub const FAILED_START: Name = Name::new("failed-start");
pub const START_TITLE: Name = Name::new("failed-start-title");
pub const START_PROBLEM: Name = Name::new("failed-start-problem");
pub const START_LOG: Name = Name::new("failed-start-log");
pub const START_COPY: Name = Name::new("failed-start-copy");
pub const START_ISSUE: Name = Name::new("failed-start-issue");
pub const START_GUIDE: Name = Name::new("failed-start-docs");
pub const START_RETRY: Name = Name::new("failed-start-retry");
