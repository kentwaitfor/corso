//! What goes over the line between two daemons: messages of clients, each with the name of the route it belongs to.

use axum::body::Bytes;
use axum::extract::ws::Message;

use crate::connections::wire;

/// Bytes for a route begin with this.
pub const MARK: u8 = 0x30;
const HEADER: usize = 3;
const LONGEST_NAME: usize = 256;

/// One message of a client or for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Passed {
    Text(String),
    Bytes(Bytes),
}

/// Bytes with the name of their route in front.
pub fn write(route: &str, bytes: &[u8]) -> Option<Message> {
    let length = u16::try_from(route.len()).ok()?;
    if !(1..=LONGEST_NAME).contains(&route.len()) {
        return None;
    }
    let mut frame = Vec::with_capacity(HEADER + route.len() + bytes.len());
    frame.push(MARK);
    frame.extend(length.to_be_bytes());
    frame.extend(route.as_bytes());
    frame.extend(bytes);
    Some(Message::Binary(frame.into()))
}

/// The route and its bytes. `None` if there is something wrong with them.
pub fn read(frame: &Bytes) -> Option<(&str, Bytes)> {
    let (&[MARK, high, low], rest) = frame.split_first_chunk::<HEADER>()? else {
        return None;
    };
    let length = usize::from(u16::from_be_bytes([high, low]));
    if !(1..=LONGEST_NAME).contains(&length) {
        return None;
    }
    let (route, _) = rest.split_at_checked(length)?;
    let route = std::str::from_utf8(route).ok()?;
    Some((route, frame.slice(HEADER + length..)))
}

/// Whether what the bytes bring is compressed already.
pub fn is_compressed(frame: &Bytes) -> bool {
    read(frame).is_some_and(|(_, bytes)| wire::is_compressed(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_find_their_route() {
        let Some(Message::Binary(frame)) = write("r1", b"ab") else {
            panic!("no bytes");
        };
        assert_eq!(&frame[..], b"\x30\x00\x02r1ab");
        assert_eq!(read(&frame), Some(("r1", Bytes::from_static(b"ab"))));
        assert!(write("", b"").is_none() && write(&"r".repeat(257), b"").is_none());
        for wrong in [
            &b""[..],
            b"\x30\x00",
            b"\x30\x00\x00a",
            b"\x30\x00\x03a",
            b"\x30\x01\x01a",
            b"\x31\x00\x01a",
            b"\x30\x00\x01\xff",
        ] {
            assert_eq!(read(&Bytes::copy_from_slice(wrong)), None);
        }
    }
}
