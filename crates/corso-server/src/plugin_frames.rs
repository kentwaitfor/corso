//! Values of plugins that are bytes. They go beside the messages, each with the name of its request or subscription.

use serde::Deserialize;

const EVENT: u8 = 0x20;
const OUTPUT: u8 = 0x21;
const INPUT: u8 = 0x22;

/// Why there is no frame, in Paseo's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadName {
    #[error("Plugin frame ID is required")]
    Empty,
    #[error("Plugin frame ID is too long")]
    TooLong,
}

pub fn event(subscription: &str, bytes: &[u8]) -> Result<Vec<u8>, BadName> {
    frame(EVENT, subscription, bytes)
}

pub fn output(request: &str, bytes: &[u8]) -> Result<Vec<u8>, BadName> {
    frame(OUTPUT, request, bytes)
}

fn frame(kind: u8, name: &str, bytes: &[u8]) -> Result<Vec<u8>, BadName> {
    let length = u8::try_from(name.len()).map_err(|_| BadName::TooLong)?;
    match length {
        0 => Err(BadName::Empty),
        _ => Ok([&[kind, length], name.as_bytes(), bytes].concat()),
    }
}

/// A call of a plugin with bytes as its input.
#[derive(Debug, PartialEq, Eq)]
pub struct Call<'a> {
    pub request: String,
    pub plugin: String,
    pub method: String,
    pub input: &'a [u8],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    plugin_id: String,
    method: String,
}

/// `None` if this is something else.
pub fn call(frame: &[u8]) -> Option<Call<'_>> {
    let (&[INPUT, length], rest) = frame.split_first_chunk()? else {
        return None;
    };
    let (request, body) = rest.split_at_checked(length.into())?;
    let (length, body) = body.split_first_chunk()?;
    let (header, input) = body.split_at_checked(u16::from_be_bytes(*length).into())?;
    let header: Header = serde_json::from_slice(header).ok()?;
    let is_whole = !request.is_empty() && !header.plugin_id.is_empty() && !header.method.is_empty();
    is_whole.then(|| Call {
        request: String::from_utf8_lossy(request).into_owned(),
        plugin: header.plugin_id,
        method: header.method,
        input,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_names_what_it_belongs_to() {
        assert_eq!(event("s1", &[7, 8]).unwrap(), b"\x20\x02s1\x07\x08");
        assert_eq!(output("r1", &[]).unwrap(), b"\x21\x02r1");
        assert_eq!(output("", &[1]), Err(BadName::Empty));
        assert_eq!(output(&"r".repeat(256), &[1]), Err(BadName::TooLong));
    }

    #[test]
    fn a_call_names_the_plugin() {
        let header = br#"{"pluginId":"p","method":"m"}"#;
        let frame = [&b"\x22\x02r1\x00\x1d"[..], header, &[1, 2]].concat();
        let expected = Call {
            request: "r1".into(),
            plugin: "p".into(),
            method: "m".into(),
            input: &[1, 2],
        };
        assert_eq!(call(&frame), Some(expected));
        let nameless = [
            &b"\x22\x02r1\x00\x1c"[..],
            br#"{"pluginId":"","method":"m"}"#,
        ]
        .concat();
        for bad in [
            &b""[..],
            b"\x22",
            b"\x21\x02r1",
            b"\x22\x02r1",
            b"\x22\x09r1",
            b"\x22\x02r1\x00\x09{}",
            b"\x22\x02r1\x00\x02{}",
            &nameless,
            &[&b"\x22\x00\x00\x1d"[..], header].concat(),
        ] {
            assert_eq!(call(bad), None, "{bad:?}");
        }
    }
}
