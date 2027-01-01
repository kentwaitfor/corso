//! What a device may do with a daemon.

use std::collections::HashSet;

use corso_protocol::DaemonPermission;

/// How many rights there are.
const ALL: usize = 9;

/// The rights of a device in a few words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    Full,
    ReadOnly,
    Some(usize),
}

impl Rights {
    pub fn of(rights: &[DaemonPermission]) -> Self {
        let own: HashSet<_> = rights.iter().collect();
        let is_read = |right: &&DaemonPermission| {
            matches!(
                right,
                DaemonPermission::DaemonRead | DaemonPermission::WorkspaceRead
            )
        };
        if own.len() >= ALL {
            Self::Full
        } else if !own.is_empty() && own.iter().all(is_read) {
            Self::ReadOnly
        } else {
            Self::Some(own.len())
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Full => "Full access".into(),
            Self::ReadOnly => "Read-only".into(),
            Self::Some(1) => "1 scope".into(),
            Self::Some(count) => format!("{count} scopes"),
        }
    }
}

/// Whether a daemon asks for a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PasswordState {
    #[default]
    NotSet,
    Set,
    /// By the environment of the daemon, so nobody changes it from here.
    ByEnvironment,
}

/// What this app may see and change about who gets to a daemon. Without a connection it is what the
/// default says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Access {
    /// The daemon can list the devices.
    pub lists_devices: bool,
    pub may_see_devices: bool,
    /// The daemon can change its password, and this app may do it.
    pub may_set_password: bool,
    pub password: PasswordState,
    /// The daemon knows this app by a file of the same machine, so it asks for no password.
    pub is_local: bool,
    /// The daemon can tell how another device gets to it.
    pub offers_pairing: bool,
    /// The daemon can turn its relay on.
    pub can_enable_relay: bool,
}

impl Access {
    /// Whether to offer a password where a pairing link has none to go with it.
    pub fn may_offer_password(self) -> bool {
        self.may_set_password && self.password != PasswordState::ByEnvironment
    }
}
