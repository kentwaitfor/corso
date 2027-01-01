//! What the list says about a device.

use corso_protocol::{
    DaemonPermission, DaemonSessionSummary, DaemonSessionTransport as Way, WSClientType,
};
use jiff::Timestamp;

use crate::Rights;

const THIS: &str = "This device";
const BETWEEN: &str = " · ";

/// A device with an open connection, or one that was there a moment ago.
#[derive(Debug, Clone, PartialEq)]
pub struct Connected {
    session: DaemonSessionSummary,
    /// The name of the daemon that brings it here.
    via: Option<String>,
}

impl Connected {
    /// The devices among all sessions of a daemon. The others are daemons that bring devices of
    /// their own.
    pub fn all(sessions: &[DaemonSessionSummary]) -> Vec<Self> {
        let is_daemon = |session: &&DaemonSessionSummary| session.serves_host_link == Some(true);
        let name_of = |id: &String| {
            let mut daemons = sessions.iter().filter(is_daemon);
            daemons.find(|it| it.session_id == *id)?.name.clone()
        };
        let devices = sessions.iter().filter(|session| !is_daemon(session));
        let devices = devices.map(|session| Self {
            via: session.via_session_id.as_ref().and_then(name_of),
            session: session.clone(),
        });
        devices.collect()
    }

    pub fn id(&self) -> &str {
        &self.session.session_id
    }

    pub fn title(&self) -> String {
        match &self.session.name {
            Some(name) if !name.is_empty() => name.clone(),
            _ if self.session.is_current_session => THIS.into(),
            _ => self.kind().into(),
        }
    }

    /// The line below the title.
    pub fn hint(&self) -> String {
        let session = &self.session;
        let title = self.title();
        let mut parts = vec![];
        if session.is_current_session && title != THIS {
            parts.push(THIS.to_owned());
        }
        parts.push(self.connection());
        if matches!(session.transport, Way::Tailscale | Way::Direct | Way::Relay) {
            parts.extend(self.address().map(str::to_owned));
        }
        let has_name = session.name.as_ref().is_some_and(|name| !name.is_empty());
        let is_hub = session.transport == Way::Hub || session.client_type == WSClientType::Hub;
        match self.system(true) {
            Some(system) => {
                if !title.to_lowercase().contains(&system.to_lowercase()) {
                    parts.push(system);
                }
            }
            None if !has_name && !is_hub && self.version().is_some() => {
                let app = self.app();
                if app != title {
                    parts.push(app);
                }
            }
            None => {}
        }
        parts.join(BETWEEN)
    }

    /// The machine, as far as it is known.
    pub fn device(&self) -> Option<String> {
        let session = &self.session;
        let system = self.system(false);
        let is_desktop = known(&session.app_kind).map(String::as_str) == Some("desktop");
        let own = session.name.as_ref().filter(|_| is_desktop);
        let machine = known(&session.device_model)
            .or(known(&session.browser_name))
            .or(own)
            .filter(|machine| !machine.is_empty())
            .cloned();
        match (machine, system) {
            (Some(machine), Some(system)) if machine.to_lowercase() != system.to_lowercase() => {
                Some(format!("{machine}{BETWEEN}{system}"))
            }
            (Some(machine), _) => Some(machine),
            (None, system) => system,
        }
    }

    pub fn app(&self) -> String {
        match self.version() {
            Some(version) => format!("{} {version}", self.kind()),
            None => self.kind().into(),
        }
    }

    pub fn connection(&self) -> String {
        match (self.session.transport, &self.via) {
            (Way::LocalIpc | Way::Local, _) => "Local".into(),
            (Way::Tailscale, _) => "Tailscale".into(),
            (Way::Relay, _) => "Relay".into(),
            (Way::Hub, _) => "Hub".into(),
            (Way::Via, Some(name)) if !name.is_empty() => format!("Via {name}"),
            (Way::Via, _) => "Via host".into(),
            (Way::Direct, _) => "Direct".into(),
        }
    }

    pub fn address(&self) -> Option<&str> {
        known(&self.session.remote_ip)
            .map(String::as_str)
            .filter(|address| !address.is_empty())
    }

    /// How it proved that it may be here.
    pub fn proof(&self) -> Option<&'static str> {
        Some(match known(&self.session.auth_method)?.as_str() {
            "local_credential" => "Local machine",
            "password" | "header_bearer" => "Password",
            "unprotected" => "Open access",
            "hub" => "Hub",
            "plugin" => "Plugin",
            _ => return None,
        })
    }

    pub fn rights(&self) -> Rights {
        Rights::of(&self.session.permissions)
    }

    /// Each right by its name in the protocol.
    pub fn right_names(&self) -> impl Iterator<Item = &'static str> {
        self.session.permissions.iter().map(|right| match right {
            DaemonPermission::DaemonRead => "daemon.read",
            DaemonPermission::DaemonManage => "daemon.manage",
            DaemonPermission::TunnelManage => "tunnel.manage",
            DaemonPermission::AccessManage => "access.manage",
            DaemonPermission::WorkspaceRead => "workspace.read",
            DaemonPermission::WorkspaceWrite => "workspace.write",
            DaemonPermission::WorkspaceManage => "workspace.manage",
            DaemonPermission::AutomationManage => "automation.manage",
            DaemonPermission::HubExecute => "hub.execute",
        })
    }

    /// Its connection is gone, and the daemon still waits for it.
    pub const fn is_away(&self) -> bool {
        self.session.socket_count == 0
    }

    pub fn since(&self, now: Timestamp) -> Option<String> {
        since(&self.session.connected_at, now)
    }

    fn version(&self) -> Option<&String> {
        let version = self.session.app_version.as_ref();
        version.filter(|version| !version.is_empty())
    }

    fn kind(&self) -> &'static str {
        let session = &self.session;
        match known(&session.app_kind).map(String::as_str) {
            Some("desktop") => return "Desktop",
            Some("mobile") => return "Mobile",
            Some("web") => return "Web",
            Some("hub") => return "Hub",
            Some("cli") => return "CLI",
            Some("mcp") => return "MCP",
            Some("plugin") => return "Plugin",
            Some("daemon") => return "Host",
            _ => {}
        }
        match (session.platform.as_deref(), session.client_type) {
            (Some("macos" | "linux" | "windows"), _) => "Desktop",
            (Some("ios" | "android"), _) => "Mobile",
            (Some("web"), _) | (_, WSClientType::Browser) => "Web",
            (_, WSClientType::Mobile) => "Mobile",
            (_, WSClientType::Hub) => "Hub",
            (_, WSClientType::Cli) => "CLI",
            (_, WSClientType::Mcp) => "MCP",
        }
    }

    fn system(&self, in_short: bool) -> Option<String> {
        let session = &self.session;
        let named = session.platform.as_deref().and_then(|name| match name {
            "macos" => Some("macOS"),
            "linux" => Some("Linux"),
            "windows" => Some("Windows"),
            "ios" => Some("iOS"),
            "android" => Some("Android"),
            _ => None,
        });
        let name = known(&session.os_name).map(String::as_str).or(named);
        let name = name.filter(|name| !name.is_empty());
        let version = known(&session.os_version).filter(|version| !version.is_empty());
        let Some(name) = name else {
            return version.cloned();
        };
        let Some(version) = version else {
            return Some(name.into());
        };
        let has_number = version.starts_with(|first: char| first.is_ascii_digit());
        let is_numbered = matches!(name, "macOS" | "iOS" | "iPadOS" | "Android");
        Some(match (in_short, has_number) {
            (true, true) if is_numbered => format!("{name} {}", shortened(version)),
            (true, _) => name.into(),
            // It names the kind of Linux.
            (false, false) if name == "Linux" => version.clone(),
            (false, _) => format!("{name} {version}"),
        })
    }
}

fn known<T>(value: &Option<Option<T>>) -> Option<&T> {
    value.as_ref()?.as_ref()
}

/// The first two numbers of a version that begins with one.
fn shortened(version: &str) -> &str {
    let digits = |from: usize| {
        let rest = &version[from..];
        from + rest.bytes().take_while(u8::is_ascii_digit).count()
    };
    let first = digits(0);
    if version[first..].starts_with('.') {
        let second = digits(first + 1);
        if second > first + 1 {
            return &version[..second];
        }
    }
    &version[..first]
}

/// How long ago something was. `None` if `at` is no time.
pub fn since(at: &str, now: Timestamp) -> Option<String> {
    let at: Timestamp = at.parse().ok()?;
    let minutes = (now.as_millisecond() - at.as_millisecond()).max(0) / 60_000;
    let hours = minutes / 60;
    Some(match (minutes, hours) {
        (0, _) => "Just now".into(),
        (minutes, 0) => format!("{minutes}m ago"),
        (_, 1..24) => format!("{hours}h ago"),
        _ => format!("{}d ago", hours / 24),
    })
}
