//! The way of pages of another host. All they send goes to a port of this computer, where the app takes it further.

use std::num::NonZeroU16;

use cef::*;

/// Chromium would never ask a proxy for addresses of this computer. But here they are those of the other one.
const NO_EXCEPTION: &str = "<-loopback>";

/// A page finds out the addresses of this computer otherwise, and goes past the proxy.
const ONLY_THROUGH_IT: &str = "disable_non_proxied_udp";

wrap_completion_callback! {
    // Chromium crashes if nobody wants to hear that it is done.
    struct Closed {}

    impl CompletionCallback {
        fn on_complete(&self) {}
    }
}

/// Sends all that pages with this profile ask for to the proxy, and ends what is open. No page may work with the
/// profile if this gives `false`.
pub fn set(profile: &RequestContext, port: NonZeroU16) -> bool {
    let way = dictionary_value_create().and_then(|mut way| {
        let server = format!("socks5://127.0.0.1:{port}");
        let parts = [
            ("mode", "fixed_servers"),
            ("server", &server),
            ("bypass_list", NO_EXCEPTION),
        ];
        let is_filled = parts
            .iter()
            .all(|(name, part)| way.set_string(Some(&(*name).into()), Some(&(*part).into())) == 1);
        let value = value_create().filter(|_| is_filled)?;
        (value.set_dictionary(Some(&mut way)) == 1).then_some(value)
    });
    let only = value_create().filter(|value| value.set_string(Some(&ONLY_THROUGH_IT.into())) == 1);
    let is_set = put(profile, "proxy", way) && put(profile, "webrtc.ip_handling_policy", only);
    if is_set {
        profile.close_all_connections(Some(&mut Closed::new()));
    }
    is_set
}

fn put(profile: &RequestContext, name: &str, value: Option<Value>) -> bool {
    let Some(mut value) = value else { return false };
    let mut error = CefString::from("");
    let is_set =
        profile.set_preference(Some(&name.into()), Some(&mut value), Some(&mut error)) == 1;
    if !is_set {
        eprintln!("Chromium does not take the setting {name}: {error}");
    }
    is_set
}
