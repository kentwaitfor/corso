//! The cases of the original's `device-display.test.ts` and `scope-summary.test.ts`.

use corso_devices::{Connected, Rights, since};
use corso_protocol::{
    DaemonPermission as Right, DaemonSessionSummary, DaemonSessionTransport as Way, WSClientType,
};

const ALL: [Right; 9] = [
    Right::DaemonRead,
    Right::DaemonManage,
    Right::TunnelManage,
    Right::AccessManage,
    Right::WorkspaceRead,
    Right::WorkspaceWrite,
    Right::WorkspaceManage,
    Right::AutomationManage,
    Right::HubExecute,
];

fn session() -> DaemonSessionSummary {
    DaemonSessionSummary {
        session_id: "sess_1".into(),
        device_key: None,
        principal_id: "owner".into(),
        is_current_session: false,
        name: None,
        platform: None,
        client_type: WSClientType::Browser,
        app_kind: None,
        os_name: None,
        os_version: None,
        device_model: None,
        browser_name: None,
        app_version: Some("0.19.0".into()),
        transport: Way::Local,
        remote_ip: None,
        ip_source: None,
        auth_method: None,
        via_session_id: None,
        serves_host_link: None,
        permissions: vec![Right::DaemonRead, Right::WorkspaceRead],
        connected_at: "2026-12-01T10:00:00.000Z".into(),
        socket_count: 1,
    }
}

fn some(text: &str) -> Option<Option<String>> {
    Some(Some(text.into()))
}

fn one(session: DaemonSessionSummary) -> Connected {
    Connected::all(&[session]).remove(0)
}

#[test]
fn a_mac_on_this_machine() {
    let device = one(DaemonSessionSummary {
        is_current_session: true,
        name: Some("MacBook Pro".into()),
        app_kind: some("desktop"),
        platform: Some("macos".into()),
        os_name: some("macOS"),
        os_version: some("15.3.1"),
        remote_ip: some("127.0.0.1"),
        auth_method: some("local_credential"),
        ..session()
    });
    assert_eq!(device.title(), "MacBook Pro");
    assert_eq!(device.hint(), "This device · Local · macOS 15.3");
    assert_eq!(device.device().unwrap(), "MacBook Pro · macOS 15.3.1");
    assert_eq!(device.app(), "Desktop 0.19.0");
    assert_eq!(device.proof(), Some("Local machine"));
    assert_eq!(device.address(), Some("127.0.0.1"));
}

#[test]
fn a_phone_and_a_browser() {
    let phone = one(DaemonSessionSummary {
        name: Some("Pixel 9 Pro".into()),
        client_type: WSClientType::Mobile,
        app_kind: some("mobile"),
        platform: Some("android".into()),
        os_name: some("Android"),
        os_version: some("15"),
        device_model: some("Pixel 9 Pro"),
        transport: Way::Tailscale,
        remote_ip: some("100.84.12.9"),
        ..session()
    });
    assert_eq!(phone.hint(), "Tailscale · 100.84.12.9 · Android 15");
    assert_eq!(phone.device().unwrap(), "Pixel 9 Pro · Android 15");
    assert_eq!(phone.app(), "Mobile 0.19.0");

    let browser = one(DaemonSessionSummary {
        is_current_session: true,
        name: Some("Chrome on macOS".into()),
        app_kind: some("web"),
        platform: Some("web".into()),
        browser_name: some("Chrome"),
        os_name: some("macOS"),
        transport: Way::Relay,
        remote_ip: Some(None),
        ..session()
    });
    assert_eq!(browser.hint(), "This device · Relay");
    assert_eq!(browser.device().unwrap(), "Chrome · macOS");
    assert_eq!(browser.app(), "Web 0.19.0");
}

#[test]
fn a_linux_says_its_kind_only_when_opened() {
    let device = one(DaemonSessionSummary {
        name: Some("workstation".into()),
        app_kind: some("desktop"),
        platform: Some("linux".into()),
        os_name: some("Linux"),
        os_version: some("Ubuntu 24.04.1 LTS"),
        transport: Way::Direct,
        remote_ip: some("192.168.1.42"),
        ..session()
    });
    assert_eq!(device.hint(), "Direct · 192.168.1.42 · Linux");
    assert_eq!(device.device().unwrap(), "workstation · Ubuntu 24.04.1 LTS");
}

#[test]
fn one_without_a_name_and_the_hub() {
    let old = one(DaemonSessionSummary {
        is_current_session: true,
        client_type: WSClientType::Mobile,
        app_version: Some("0.18.2".into()),
        transport: Way::Relay,
        ..session()
    });
    assert_eq!(old.title(), "This device");
    assert_eq!(old.hint(), "Relay · Mobile 0.18.2");
    assert_eq!(old.device(), None);

    let hub = one(DaemonSessionSummary {
        name: Some("Paseo Hub".into()),
        client_type: WSClientType::Hub,
        app_kind: some("hub"),
        app_version: None,
        transport: Way::Hub,
        auth_method: some("hub"),
        ..session()
    });
    assert_eq!(hub.title(), "Paseo Hub");
    assert_eq!(hub.hint(), "Hub");
    assert_eq!(hub.device(), None);
    assert_eq!(hub.app(), "Hub");
    assert_eq!(hub.proof(), Some("Hub"));
}

#[test]
fn each_way_to_prove_oneself_has_a_name() {
    let proof = |method: &str| {
        let auth_method = some(method);
        one(DaemonSessionSummary {
            auth_method,
            ..session()
        })
        .proof()
    };
    assert_eq!(proof("password"), Some("Password"));
    assert_eq!(proof("header_bearer"), Some("Password"));
    assert_eq!(proof("unprotected"), Some("Open access"));
    assert_eq!(proof("plugin"), Some("Plugin"));
    assert_eq!(proof("something else"), None);
    assert_eq!(one(session()).proof(), None);
}

#[test]
fn a_daemon_is_no_device_and_names_those_it_brings() {
    let daemon = DaemonSessionSummary {
        session_id: "daemon".into(),
        name: Some("Box".into()),
        serves_host_link: Some(true),
        ..session()
    };
    let brought = DaemonSessionSummary {
        transport: Way::Via,
        via_session_id: Some("daemon".into()),
        ..session()
    };
    let devices = Connected::all(&[brought.clone(), daemon]);
    let connections: Vec<_> = devices.iter().map(Connected::connection).collect();
    assert_eq!(connections, ["Via Box"]);
    assert_eq!(one(brought).connection(), "Via host");
}

#[test]
fn rights_in_a_few_words() {
    assert_eq!(Rights::of(&ALL), Rights::Full);
    let read = [Right::DaemonRead, Right::WorkspaceRead];
    assert_eq!(Rights::of(&read), Rights::ReadOnly);
    assert_eq!(Rights::of(&read[1..]), Rights::ReadOnly);
    let two = [Right::HubExecute, Right::WorkspaceRead];
    assert_eq!(Rights::of(&two), Rights::Some(2));
    assert_eq!(Rights::of(&[]), Rights::Some(0));
    assert_eq!(Rights::Some(1).label(), "1 scope");
    assert_eq!(Rights::Some(0).label(), "0 scopes");
}

#[test]
fn how_long_ago() {
    let now = "2026-11-28T15:00:00.000Z".parse().unwrap();
    let since = |at| since(at, now);
    assert_eq!(since("2026-11-28T14:59:30.000Z").unwrap(), "Just now");
    assert_eq!(since("2026-11-28T14:46:00.000Z").unwrap(), "14m ago");
    assert_eq!(since("2026-11-28T13:00:00.000Z").unwrap(), "2h ago");
    assert_eq!(since("2026-11-25T15:00:00.000Z").unwrap(), "3d ago");
    // The clocks of two machines differ.
    assert_eq!(since("2026-11-28T15:09:00.000Z").unwrap(), "Just now");
    assert_eq!(since("not-a-date"), None);
}
