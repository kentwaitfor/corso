//! The addresses of daemons on other machines, in every form that Paseo takes.

use std::fmt;

use percent_encoding::percent_decode_str;
use thiserror::Error;
use url::Url;

/// Where an SSH address leads if it names no port for the daemon.
const USUAL_DAEMON_PORT: u16 = 6767;
/// Parameters of an address that are secret or say who has to answer. They never go to the other side as a part of
/// the address.
const PASSWORD: &str = "password";
const KEY: &str = "daemonKey";
const CODE: &str = "daemonCode";

/// An address that was read and can be used.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub place: Place,
    /// What people may see of the address.
    pub description: String,
    pub password: Option<String>,
    /// The key of the daemon there, if the address names it.
    pub key: Option<String>,
    /// Lets this daemon in once.
    pub code: Option<String>,
}

/// Without the secrets.
impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Target").field(&self.description).finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Place {
    /// A `ws` or `wss` address.
    Web(Url),
    /// A socket on this machine. The path can start with `~`.
    Socket(String),
    Ssh(SshPlace),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshPlace {
    /// With the name of the user in front, if there is one.
    pub host: String,
    pub port: Option<u16>,
    /// Where the daemon listens on that machine.
    pub daemon_port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TargetError {
    /// This never shows the address, because a password can be in it.
    #[error(
        "Invalid host connection. Use host:port, ws(s)://, tcp://, unix://, pipe://, ssh:// or a pairing URL."
    )]
    Invalid,
    #[error(
        "Hosts behind a relay are not supported yet. Use host:port, ws(s)://, tcp://, unix:// or ssh://."
    )]
    Relay,
}

impl Target {
    pub fn read(address: &str) -> Result<Self, TargetError> {
        let address = address.trim();
        if address.starts_with("relay://")
            || ["#connect=", "#offer="]
                .iter()
                .any(|mark| address.contains(mark))
        {
            return Err(TargetError::Relay);
        }
        read(address).ok_or(TargetError::Invalid)
    }

    /// Whether everything stays on this machine.
    pub fn is_near(&self) -> bool {
        match &self.place {
            Place::Socket(_) => true,
            Place::Ssh(_) => false,
            Place::Web(url) => match url.host() {
                Some(url::Host::Ipv4(address)) => address.is_loopback(),
                Some(url::Host::Ipv6(address)) => address.is_loopback(),
                Some(url::Host::Domain(name)) => {
                    name == "localhost" || name.ends_with(".localhost")
                }
                None => false,
            },
        }
    }
}

/// `None` if the address is wrong.
fn read(address: &str) -> Option<Target> {
    const PIPE: &str = r"\\.\pipe\";
    if address.is_empty() {
        return None;
    }
    if address.starts_with("ssh://") {
        return ssh(address);
    }
    if ["unix://", "pipe://", "/", "~", PIPE]
        .iter()
        .any(|start| address.starts_with(start))
    {
        let is_pipe = address.starts_with("pipe://") || address.starts_with(PIPE);
        let path = ["unix://", "pipe://"]
            .iter()
            .find_map(|scheme| address.strip_prefix(scheme));
        let path = path.unwrap_or(address);
        let scheme = if is_pipe { "pipe" } else { "unix" };
        return (!path.is_empty() && path != "~").then(|| Target {
            place: Place::Socket(path.into()),
            description: format!("{scheme}://{path}"),
            password: None,
            key: None,
            code: None,
        });
    }
    if address.starts_with("tcp://") {
        return tcp(address);
    }
    if address.starts_with("ws://") || address.starts_with("wss://") {
        return web(address);
    }
    let is_port = address.bytes().all(|byte| byte.is_ascii_digit());
    let endpoint = match is_port {
        true => endpoint(&format!("127.0.0.1:{address}"))?,
        false => endpoint(address)?,
    };
    Some(Target {
        place: Place::Web(Url::parse(&format!("ws://{endpoint}/ws")).ok()?),
        description: format!("tcp://{endpoint}"),
        password: None,
        key: None,
        code: None,
    })
}

fn tcp(address: &str) -> Option<Target> {
    let url = Url::parse(address).ok()?;
    let is_plain = matches!(url.path(), "" | "/")
        && url.fragment().is_none_or(str::is_empty)
        && url.username().is_empty()
        && url.password().is_none();
    let host = url.host_str().filter(|_| is_plain)?;
    let endpoint = endpoint(&format!("{host}:{}", url.port()?))?;
    let mut secrets = Secrets::default();
    let mut secure = None;
    for (name, value) in url.query_pairs() {
        if name == "ssl" {
            secure.get_or_insert(value == "true");
        } else {
            secrets.take(&name, &value);
        }
    }
    let scheme = if secure == Some(true) { "wss" } else { "ws" };
    let place = Place::Web(Url::parse(&format!("{scheme}://{endpoint}/ws")).ok()?);
    secrets.target(place, format!("tcp://{endpoint}"))
}

fn web(address: &str) -> Option<Target> {
    let mut url = Url::parse(address).ok()?;
    let is_plain = url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none_or(str::is_empty);
    url.host_str().filter(|_| is_plain)?;
    url.set_fragment(None);
    // Other parameters can be secrets of a proxy, so only the start of the address is shown.
    let description = url.origin().ascii_serialization();
    if url.path() == "/" {
        url.set_path("/ws");
    }
    let mut secrets = Secrets::default();
    let mut others = vec![];
    for (name, value) in url.query_pairs() {
        if !secrets.take(&name, &value) {
            others.push((name.into_owned(), value.into_owned()));
        }
    }
    match others.is_empty() {
        true => url.set_query(None),
        false => {
            url.query_pairs_mut().clear().extend_pairs(others);
        }
    }
    secrets.target(Place::Web(url), description)
}

fn ssh(address: &str) -> Option<Target> {
    let url = Url::parse(address).ok()?;
    let is_plain = matches!(url.path(), "" | "/")
        && url.fragment().is_none_or(str::is_empty)
        && url.password().is_none();
    let shown = url.host_str().filter(|_| is_plain)?;
    let bare = shown.trim_start_matches('[').trim_end_matches(']');
    let user = decoded(url.username())?;
    let host = match user.is_empty() {
        true => ssh_host(bare)?,
        false => ssh_host(&format!("{user}@{}", ssh_host(bare)?))?,
    };
    let port = match url.port() {
        Some(0) => return None,
        port => port,
    };
    let mut secrets = Secrets::default();
    let mut seen = vec![];
    let mut daemon_port = USUAL_DAEMON_PORT;
    for (name, value) in url.query_pairs() {
        if seen.contains(&name) {
            return None;
        }
        if name == "daemonPort" {
            daemon_port = value.parse().ok().filter(|port| *port > 0)?;
        } else if !secrets.take(&name, &value) {
            return None;
        }
        seen.push(name);
    }
    let at = port.map(|port| format!(":{port}")).unwrap_or_default();
    let description = format!("ssh://{shown}{at} (daemon port {daemon_port})");
    let place = SshPlace {
        host,
        port,
        daemon_port,
    };
    secrets.target(Place::Ssh(place), description)
}

/// `ssh` would take a name with a dash in front for an option.
fn ssh_host(name: &str) -> Option<String> {
    let name = name.trim();
    let is_fine = !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_whitespace);
    is_fine.then(|| name.to_owned())
}

/// `None` if a percent sign has no two digits behind it, or if the result is no text.
fn decoded(text: &str) -> Option<String> {
    let mut parts = text.split('%').skip(1);
    let is_whole = parts.all(|part| {
        let digits = part.as_bytes().get(..2);
        digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    });
    let text = percent_decode_str(text).decode_utf8().ok();
    text.filter(|_| is_whole).map(Into::into)
}

/// A host and a port, and nothing else.
fn endpoint(text: &str) -> Option<String> {
    let (host, port) = text.rsplit_once(':')?;
    let is_number = matches!(port.len(), 1..=5) && port.bytes().all(|byte| byte.is_ascii_digit());
    let port: u16 = port.parse().ok().filter(|port| is_number && *port > 0)?;
    let is_name = |host: &str| {
        let letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        host.bytes().next().is_some_and(letter)
            && host
                .bytes()
                .all(|byte| letter(byte) || matches!(byte, b'.' | b'-'))
    };
    let inner = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'));
    let is_host = match inner {
        Some(inner) => {
            let fits = |byte: u8| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.');
            !inner.is_empty() && inner.bytes().all(fits)
        }
        None => is_name(host),
    };
    let endpoint = format!("{host}:{port}");
    let is_address = is_host && Url::parse(&format!("http://{endpoint}")).is_ok();
    is_address.then_some(endpoint)
}

#[derive(Default)]
struct Secrets {
    password: Option<String>,
    key: Option<String>,
    code: Option<String>,
}

impl Secrets {
    /// Whether the parameter belongs here. The first one of a name counts.
    fn take(&mut self, name: &str, value: &str) -> bool {
        let place = match name {
            PASSWORD => &mut self.password,
            KEY => &mut self.key,
            CODE => &mut self.code,
            _ => return false,
        };
        place.get_or_insert_with(|| value.into());
        true
    }

    /// `None` if the address does not say whose code it is, because then anybody could get it.
    fn target(self, place: Place, description: String) -> Option<Target> {
        let given = |value: Option<String>| value.filter(|value| !value.is_empty());
        let has_key = self.key.is_some();
        let key = given(self.key);
        if key.is_none() && (has_key || given(self.code.clone()).is_some()) {
            return None;
        }
        Some(Target {
            place,
            description,
            password: given(self.password),
            key,
            code: given(self.code),
        })
    }
}

/// The address as it was given, with what was read from it.
#[derive(Clone)]
pub struct Connection {
    text: String,
    target: Target,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.target.fmt(f)
    }
}

impl Connection {
    pub fn read(text: String) -> Result<Self, TargetError> {
        let target = Target::read(&text)?;
        Ok(Self { text, target })
    }

    /// With the password, if there is one. Only the file with the hosts may have this.
    pub fn secret_text(&self) -> &str {
        &self.text
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The same place without what lets this daemon in and without the key there, which is known by then.
    pub fn without_secrets(&self) -> Self {
        let secrets = [PASSWORD, KEY, CODE];
        let Some((start, query)) = self.text.split_once('?') else {
            return self.clone();
        };
        if matches!(self.target.place, Place::Socket(_)) {
            return self.clone();
        }
        let kept: Vec<_> = query
            .split('&')
            .filter(|pair| {
                let name = url::form_urlencoded::parse(pair.as_bytes()).next();
                name.is_none_or(|(name, _)| !secrets.contains(&&*name))
            })
            .collect();
        let text = match kept.is_empty() {
            true => start.to_owned(),
            false => format!("{start}?{}", kept.join("&")),
        };
        let mut target = self.target.clone();
        (target.password, target.key, target.code) = (None, None, None);
        Self { text, target }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(address: &str) -> Option<(String, String)> {
        let target = Target::read(address).ok()?;
        let place = match target.place {
            Place::Web(url) => url.into(),
            Place::Socket(path) => path,
            Place::Ssh(place) => format!("{place:?}"),
        };
        Some((place, target.description))
    }

    #[test]
    fn reads_every_form_of_an_address() {
        for (address, place, description) in [
            ("6767", "ws://127.0.0.1:6767/ws", "tcp://127.0.0.1:6767"),
            (" build:80 ", "ws://build/ws", "tcp://build:80"),
            ("[::1]:9", "ws://[::1]:9/ws", "tcp://[::1]:9"),
            ("tcp://b:9?ssl=true", "wss://b:9/ws", "tcp://b:9"),
            ("ws://b:9", "ws://b:9/ws", "ws://b:9"),
            (
                "wss://b/deep?token=t&password=p",
                "wss://b/deep?token=t",
                "wss://b",
            ),
            ("unix:///run/p.sock", "/run/p.sock", "unix:///run/p.sock"),
            ("~/p.sock", "~/p.sock", "unix://~/p.sock"),
            ("pipe://p", "p", "pipe://p"),
        ] {
            let expected = Some((place.to_owned(), description.to_owned()));
            assert_eq!(seen(address), expected, "{address}");
        }
        let target = Target::read("ssh://me%40x@b:22?daemonPort=9&password=p").unwrap();
        assert_eq!(target.description, "ssh://b:22 (daemon port 9)");
        assert_eq!(target.password.as_deref(), Some("p"));
        let place = SshPlace {
            host: "me@x@b".into(),
            port: Some(22),
            daemon_port: 9,
        };
        assert!(target.place == Place::Ssh(place));
        let target = Target::read("ssh://b").unwrap();
        assert_eq!(target.description, "ssh://b (daemon port 6767)");
    }

    #[test]
    fn a_wrong_address_is_not_shown_again() {
        for address in [
            "",
            "alice:secret@localhost:6767",
            "not-a-scheme://localhost:6767",
            "localhost/path:6767",
            "localhost",
            "localhost:0",
            "localhost:99999",
            "-b:1",
            "tcp://b",
            "tcp://b:1/path",
            "tcp://me@b:1",
            "tcp://b:1#x",
            "ws://me:secret@b:1",
            "ws://b:1/#x",
            "unix://",
            "~",
            "ssh://-bad",
            "ssh://me:secret@b",
            "ssh://b?other=1",
            "ssh://b?daemonPort=1&daemonPort=2",
            "ssh://b?password=1&password=2",
            "ssh://b?daemonPort=0",
            "ssh://%zz@b",
        ] {
            let read = Target::read(address);
            assert_eq!(read.unwrap_err(), TargetError::Invalid, "{address}");
        }
        for address in ["relay://r:1/s?key=k", "https://x/#offer=e30"] {
            assert_eq!(Target::read(address).unwrap_err(), TargetError::Relay);
        }
    }

    #[test]
    fn a_code_is_only_for_the_daemon_with_the_key() {
        for start in ["tcp://b:1?", "ws://b/x?a=1&", "ssh://b?"] {
            for wrong in ["daemonCode=c", "daemonCode=c&daemonKey=", "daemonKey="] {
                let address = format!("{start}{wrong}");
                assert_eq!(
                    Target::read(&address),
                    Err(TargetError::Invalid),
                    "{address}"
                );
            }
            assert!(Target::read(&format!("{start}daemonKey=k&daemonCode=c")).is_ok());
            assert!(Target::read(&format!("{start}daemonCode=")).is_ok());
        }
    }

    #[test]
    fn secrets_are_kept_apart() {
        for (address, bare) in [
            ("tcp://b:1?password=p&ssl=true", "tcp://b:1?ssl=true"),
            ("ws://b/x?a=1&pass%77ord=p&daemonKey=k", "ws://b/x?a=1"),
            (
                "ssh://b?daemonPort=2&daemonKey=k&daemonCode=c",
                "ssh://b?daemonPort=2",
            ),
            ("tcp://b:1?password=p", "tcp://b:1"),
            ("b:1", "b:1"),
        ] {
            let connection = Connection::read(address.into()).unwrap();
            assert_eq!(connection.secret_text(), address);
            assert!(!format!("{connection:?}").contains("=p"));
            let without = connection.without_secrets();
            assert_eq!(without.secret_text(), bare);
            assert!(*without.target() == *Connection::read(bare.into()).unwrap().target());
        }
        let target = Target::read("tcp://b:1?daemonKey=k&daemonCode=c&password=").unwrap();
        assert_eq!(
            (
                target.password,
                target.key.as_deref(),
                target.code.as_deref()
            ),
            (None, Some("k"), Some("c"))
        );
    }

    #[test]
    fn knows_what_stays_on_this_machine() {
        for near in ["1", "localhost:1", "[::1]:1", "ws://a.localhost", "/p"] {
            assert!(Target::read(near).unwrap().is_near(), "{near}");
        }
        for far in ["b:1", "192.168.0.1:1", "ssh://localhost"] {
            assert!(!Target::read(far).unwrap().is_near(), "{far}");
        }
    }
}
