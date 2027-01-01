//! What a daemon is told of this device, for its list of the connected ones.

use corso_devices::identity;
use corso_protocol::HelloClientInfo;

#[cfg(target_os = "macos")]
pub(crate) fn of_this_device() -> HelloClientInfo {
    let version = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    let mut told = format!("{}.{}", version.majorVersion, version.minorVersion);
    if version.patchVersion > 0 {
        told = format!("{told}.{}", version.patchVersion);
    }
    let platform = corso_protocol::HelloClientPlatform::Macos;
    identity::desktop(platform, &network_name(), Some(&told))
}

#[cfg(target_os = "linux")]
pub(crate) fn of_this_device() -> HelloClientInfo {
    let release = std::fs::read_to_string("/etc/os-release").ok();
    let version = release.and_then(|release| identity::linux(&release));
    let version = version.unwrap_or_else(|| {
        let system = rustix::system::uname();
        system.release().to_string_lossy().into_owned()
    });
    let platform = corso_protocol::HelloClientPlatform::Linux;
    identity::desktop(platform, &network_name(), Some(&version))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn network_name() -> String {
    let system = rustix::system::uname();
    identity::machine(&system.nodename().to_string_lossy())
}

#[cfg(target_os = "ios")]
pub(crate) fn of_this_device() -> HelloClientInfo {
    use objc2_ui_kit::{UIDevice, UIUserInterfaceIdiom};
    let on_main = objc2::MainThreadMarker::new().expect("GPUI runs on the main thread");
    let device = UIDevice::currentDevice(on_main);
    identity::apple(
        &device.systemName().to_string(),
        &device.systemVersion().to_string(),
        device.userInterfaceIdiom() == UIUserInterfaceIdiom::Pad,
        Some(&device.name().to_string()),
    )
}

#[cfg(target_family = "wasm")]
pub(crate) fn of_this_device() -> HelloClientInfo {
    let navigator = web_sys::window().map(|window| window.navigator());
    let agent = navigator.as_ref().and_then(|own| own.user_agent().ok());
    let hints = navigator.map(|own| hints(&own)).unwrap_or_default();
    identity::browser(&agent.unwrap_or_default(), &hints)
}

/// Only some browsers have them.
#[cfg(target_family = "wasm")]
fn hints(navigator: &web_sys::Navigator) -> identity::Hints {
    use web_sys::js_sys::{Array, Reflect};
    use web_sys::wasm_bindgen::JsValue;
    let get = |of: &JsValue, name: &str| Reflect::get(of, &name.into()).unwrap_or_default();
    let told = get(navigator, "userAgentData");
    if !told.is_object() {
        return identity::Hints::default();
    }
    let brands = get(&told, "brands");
    let brands = Array::is_array(&brands).then(|| Array::from(&brands));
    let brands = brands.iter().flat_map(Array::iter);
    identity::Hints {
        platform: get(&told, "platform").as_string(),
        brands: brands
            .filter_map(|own| get(&own, "brand").as_string())
            .collect(),
    }
}
