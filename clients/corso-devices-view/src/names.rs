//! The names of what is on the page and its sheets, as Paseo has them.

use corso_devices::{Field, Step};
use corso_ui::names::Name;

pub const PAIR: Name = Name::new("devices-pair-button");
pub const PAIR_SHEET: Name = Name::new("devices-pair-sheet");
pub const RELAY: Name = Name::new("devices-relay");
pub const RELAY_STEP: Name = Name::new("devices-relay-pairing");
pub const PASSWORD_STEP: Name = Name::new("devices-pair-password-step");
pub const PAIRING: Name = Name::new("pair-device-content");
pub const PROTECTED: Name = Name::new("pairing-password-protected-alert");
pub const UNPROTECTED: Name = Name::new("pairing-no-password-alert");
pub const SET_PASSWORD: Name = Name::new("pairing-set-password-button");
pub const ACCESS_CARD: Name = Name::new("devices-access-card");
pub const PASSWORD: Name = Name::new("devices-password-row");
pub const PASSWORD_SHEET: Name = Name::new("daemon-password-sheet");
pub const PASSWORD_INFO: Name = Name::new("daemon-password-info");
pub const REMOVE_WARNING: Name = Name::new("daemon-password-remove-warning");
pub const PASSWORD_PROBLEM: Name = Name::new("daemon-password-submit-error");
pub const PASSWORD_CANCEL: Name = Name::new("daemon-password-cancel-button");
pub const PASSWORD_SUBMIT: Name = Name::new("daemon-password-submit-button");
pub const PASSWORD_REMOVE: Name = Name::new("daemon-password-remove-trigger");
pub const DEVICES_CARD: Name = Name::new("devices-connected-clients-card");

// Paseo has no names for these.
pub const WAYS_DOCS: Name = Name::new("devices-docs");
pub const UPDATE_DOCS: Name = Name::new("devices-update-docs");
pub const RELAY_DOCS: Name = Name::new("pairing-relay-docs");
pub const DIRECT_DOCS: Name = Name::new("pairing-tailscale-docs");
pub const PROBLEM: Name = Name::new("pairing-problem");
pub const RETRY: Name = Name::new("pairing-retry");
pub const NEEDS_UPDATE: Name = Name::new("pairing-needs-update");
pub const NOT_NOW: Name = Name::new("pairing-not-now");
pub const ENABLE_RELAY: Name = Name::new("pairing-enable-relay");
pub const CODE: Name = Name::new("pairing-code");
pub const LINK: Name = Name::new("pairing-link");
pub const COPY: Name = Name::new("pairing-copy-link");

pub fn device(id: &str) -> Name {
    Name::of("devices-client", id)
}

/// Shows and hides what is known of it.
pub fn device_toggle(id: &str) -> Name {
    Name::of(device(id).as_str(), "toggle")
}

pub fn password_form(step: Step) -> Name {
    Name::new(match step {
        Step::Set => "daemon-password-form-set",
        Step::Change => "daemon-password-form-change",
        Step::Remove => "daemon-password-form-remove",
    })
}

pub fn password_field(field: Field) -> Name {
    Name::new(match field {
        Field::Current => "daemon-password-current-input",
        Field::New => "daemon-password-new-input",
        Field::Again => "daemon-password-confirm-input",
    })
}

/// The eye of a field.
pub fn password_eye(field: Field) -> Name {
    Name::of(password_field(field).as_str(), "toggle")
}

/// What is wrong with a field.
pub fn password_field_problem(field: Field) -> Name {
    Name::of(password_field(field).as_str(), "error")
}

pub use corso_ui::card::text_name as text;
