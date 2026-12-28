//! The frames of the tunnel, in Paseo's form: 16 bytes in front, and then what belongs to the kind of frame.
//!
//! In front are the version, the kind, two bytes of flags, the number of the connection, the length of the rest and
//! four empty bytes. All numbers begin with their largest byte.

use std::num::{NonZeroU16, NonZeroU32};

const VERSION: u8 = 1;
const HEADER: usize = 16;
/// The most that one frame carries of a connection.
pub const LARGEST: usize = 64 * 1024;
const LONGEST_HOST: usize = 1024;
const LONGEST_MESSAGE: usize = 1024;
const LONGEST_PING: usize = 64;

const OPEN: u8 = 1;
const OPENED: u8 = 2;
const DATA: u8 = 3;
const CREDIT: u8 = 4;
const HALF_CLOSE: u8 = 5;
const CLOSE: u8 = 6;
const PING: u8 = 7;
const PONG: u8 = 8;

/// The number that the client gave a connection. 0 stands for the tunnel itself, so none has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StreamId(pub NonZeroU32);

impl std::fmt::Display for StreamId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Why a connection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Reason {
    Normal,
    RemoteClosed,
    ConnectRefused,
    HostUnreachable,
    DnsFailed,
    PolicyDenied,
    Timeout,
    StreamLimitExceeded,
    FlowControlError,
    ProtocolError,
    InternalError,
    Reset,
}

const LAST_REASON: u16 = Reason::Reset as u16;

/// What a client says.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame<'a> {
    Open {
        stream: StreamId,
        host: &'a str,
        port: NonZeroU16,
    },
    Data {
        stream: StreamId,
        data: &'a [u8],
    },
    /// The client takes so many bytes more, of one connection or of all together.
    Credit {
        stream: Option<StreamId>,
        bytes: NonZeroU32,
    },
    /// It sends nothing more, but still listens.
    HalfClose(StreamId),
    Close(StreamId),
    Ping(&'a [u8]),
    Pong,
    /// Only the daemon may say this.
    Opened,
}

/// What the daemon says.
#[derive(Debug, PartialEq, Eq)]
pub enum Told<'a> {
    Opened {
        stream: StreamId,
        window: u32,
    },
    /// At most [`LARGEST`] bytes.
    Data {
        stream: StreamId,
        data: &'a [u8],
    },
    Credit {
        stream: Option<StreamId>,
        bytes: u32,
    },
    HalfClose(StreamId),
    Close {
        stream: StreamId,
        reason: Reason,
        message: Option<&'a str>,
    },
    Pong(&'a [u8]),
}

/// Bytes that are no frame. The texts are Paseo's, because the client gets them.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Malformed {
    #[error("Expected at least {HEADER} bytes, got {0}")]
    Short(usize),
    #[error("Unsupported network tunnel protocol version: {0}")]
    Version(u8),
    #[error("Unknown network tunnel frame type: {0}")]
    Kind(u8),
    #[error("Reserved header bits must be 0")]
    Reserved,
    #[error("Header payloadLength {said} does not match buffer payload length {real}")]
    Length { said: u32, real: usize },
    #[error("{0} requires streamId >= 1")]
    NoStream(&'static str),
    #[error("{0} requires streamId === 0")]
    Stream(&'static str),
    #[error("Data payload {0} exceeds max {LARGEST}")]
    Large(usize),
    #[error("Close message exceeds max {LONGEST_MESSAGE} bytes")]
    LongMessage,
    #[error("{0} payload exceeds max {LONGEST_PING} bytes")]
    LongPing(&'static str),
    #[error("Unknown close reason: {0}")]
    Reason(u16),
    #[error("Invalid Open port: 0")]
    Port,
    #[error("Invalid Open host length: {0}")]
    HostLength(u16),
    #[error("Open payload length {all} does not match host length {host}")]
    OpenLength { all: usize, host: u16 },
    #[error("Invalid UTF-8 in {0}")]
    Text(&'static str),
    #[error("{0}")]
    Payload(&'static str),
}

fn short(bytes: &[u8]) -> Option<(u16, &[u8])> {
    let (number, rest) = bytes.split_first_chunk()?;
    Some((u16::from_be_bytes(*number), rest))
}

fn text<'a>(bytes: &'a [u8], of: &'static str) -> Result<&'a str, Malformed> {
    str::from_utf8(bytes).map_err(|_| Malformed::Text(of))
}

impl<'a> Frame<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self, Malformed> {
        let short_one = || Malformed::Short(bytes.len());
        let (header, rest) = bytes.split_first_chunk::<HEADER>().ok_or_else(short_one)?;
        let [version, kind, _, _, header @ ..] = header;
        if *version != VERSION {
            return Err(Malformed::Version(*version));
        }
        let number = |at: usize| u32::from_be_bytes(std::array::from_fn(|byte| header[at + byte]));
        let (stream, said) = (NonZeroU32::new(number(0)).map(StreamId), number(4));
        if number(8) != 0 {
            return Err(Malformed::Reserved);
        }
        if usize::try_from(said) != Ok(rest.len()) {
            let real = rest.len();
            return Err(Malformed::Length { said, real });
        }
        let named = |name| stream.ok_or(Malformed::NoStream(name));
        Ok(match *kind {
            OPEN => Self::open(named("Open")?, rest)?,
            OPENED => {
                named("Opened")?;
                if rest.len() != 4 {
                    return Err(Malformed::Payload("Opened payload must be 4 bytes"));
                }
                Self::Opened
            }
            DATA => {
                let stream = named("Data")?;
                if rest.len() > LARGEST {
                    return Err(Malformed::Large(rest.len()));
                }
                Self::Data { stream, data: rest }
            }
            CREDIT => {
                let bytes = <[u8; 4]>::try_from(rest);
                let bytes = bytes
                    .map_err(|_| Malformed::Payload("WindowUpdate payload must be 4 bytes"))?;
                let bytes = NonZeroU32::new(u32::from_be_bytes(bytes));
                let none = Malformed::Payload("WindowUpdate creditBytes must be > 0");
                Self::Credit {
                    stream,
                    bytes: bytes.ok_or(none)?,
                }
            }
            HALF_CLOSE => {
                let stream = named("HalfClose")?;
                if !rest.is_empty() {
                    return Err(Malformed::Payload("HalfClose payload must be empty"));
                }
                Self::HalfClose(stream)
            }
            CLOSE => {
                let stream = named("Close")?;
                let too_short = Malformed::Payload("Close payload too short");
                let (reason, message) = short(rest).ok_or(too_short)?;
                if message.len() > LONGEST_MESSAGE {
                    return Err(Malformed::LongMessage);
                }
                if reason > LAST_REASON {
                    return Err(Malformed::Reason(reason));
                }
                text(message, "Close message")?;
                Self::Close(stream)
            }
            PING => Self::Ping(echoed("ping", stream, rest)?),
            PONG => {
                echoed("pong", stream, rest)?;
                Self::Pong
            }
            kind => return Err(Malformed::Kind(kind)),
        })
    }

    fn open(stream: StreamId, rest: &'a [u8]) -> Result<Self, Malformed> {
        let parts = short(rest).and_then(|(port, rest)| Some((port, short(rest)?)));
        let too_short = Malformed::Payload("Open payload too short");
        let (port, (length, host)) = parts.ok_or(too_short)?;
        let port = NonZeroU16::new(port).ok_or(Malformed::Port)?;
        if length == 0 || usize::from(length) > LONGEST_HOST {
            return Err(Malformed::HostLength(length));
        }
        if host.len() != usize::from(length) {
            return Err(Malformed::OpenLength {
                all: rest.len(),
                host: length,
            });
        }
        let host = text(host, "Open host")?;
        Ok(Self::Open { stream, host, port })
    }
}

fn echoed<'a>(
    name: &'static str,
    stream: Option<StreamId>,
    bytes: &'a [u8],
) -> Result<&'a [u8], Malformed> {
    if stream.is_some() {
        return Err(Malformed::Stream(name));
    }
    if bytes.len() > LONGEST_PING {
        return Err(Malformed::LongPing(name));
    }
    Ok(bytes)
}

/// The start of a text that a frame can carry.
fn fitting(text: &str) -> &str {
    &text[..text.floor_char_boundary(LONGEST_MESSAGE)]
}

impl Told<'_> {
    pub fn write(&self) -> Vec<u8> {
        match *self {
            Self::Opened { stream, window } => {
                frame(OPENED, Some(stream), &[&window.to_be_bytes()])
            }
            Self::Data { stream, data } => frame(DATA, Some(stream), &[data]),
            Self::Credit { stream, bytes } => frame(CREDIT, stream, &[&bytes.to_be_bytes()]),
            Self::HalfClose(stream) => frame(HALF_CLOSE, Some(stream), &[]),
            Self::Close {
                stream,
                reason,
                message,
            } => {
                let message = message.map_or("", fitting);
                let reason = (reason as u16).to_be_bytes();
                frame(CLOSE, Some(stream), &[&reason, message.as_bytes()])
            }
            Self::Pong(bytes) => frame(PONG, None, &[bytes]),
        }
    }
}

fn frame(kind: u8, stream: Option<StreamId>, rest: &[&[u8]]) -> Vec<u8> {
    let length: usize = rest.iter().map(|part| part.len()).sum();
    let mut bytes = Vec::with_capacity(HEADER + length);
    bytes.extend([VERSION, kind, 0, 0]);
    bytes.extend(stream.map_or(0, |stream| stream.0.get()).to_be_bytes());
    // Nothing that the daemon sends comes near the limit.
    bytes.extend(u32::try_from(length).unwrap_or(u32::MAX).to_be_bytes());
    bytes.extend([0; 4]);
    for part in rest {
        bytes.extend_from_slice(part);
    }
    bytes
}

/// What a client sends and hears.
#[cfg(test)]
pub mod of_client {
    use super::*;

    pub fn id(number: u32) -> StreamId {
        StreamId(NonZeroU32::new(number).unwrap())
    }

    pub fn open(stream: u32, host: &str, port: u16) -> Vec<u8> {
        let length = u16::try_from(host.len()).unwrap().to_be_bytes();
        let rest: [&[u8]; 3] = [&port.to_be_bytes(), &length, host.as_bytes()];
        frame(OPEN, Some(id(stream)), &rest)
    }

    pub fn ping(bytes: &[u8]) -> Vec<u8> {
        frame(PING, None, &[bytes])
    }

    pub fn data(stream: u32, data: &[u8]) -> Vec<u8> {
        let stream = id(stream);
        Told::Data { stream, data }.write()
    }

    pub fn credit(stream: u32, bytes: u32) -> Vec<u8> {
        let stream = NonZeroU32::new(stream).map(StreamId);
        Told::Credit { stream, bytes }.write()
    }

    pub fn half_close(stream: u32) -> Vec<u8> {
        Told::HalfClose(id(stream)).write()
    }

    pub fn close(stream: u32) -> Vec<u8> {
        let (stream, reason) = (id(stream), Reason::Normal);
        Told::Close {
            stream,
            reason,
            message: None,
        }
        .write()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(kind: u8, stream: u32, rest: &[u8]) -> Vec<u8> {
        frame(kind, NonZeroU32::new(stream).map(StreamId), &[rest])
    }

    #[test]
    fn frames_look_as_in_paseo() {
        let stream = of_client::id(0x0102_0304);
        let front = |kind, length| [1, kind, 0, 0, 1, 2, 3, 4, 0, 0, 0, length, 0, 0, 0, 0];
        let told = Told::Opened { stream, window: 5 };
        assert_eq!(told.write(), [&front(2, 4)[..], &[0, 0, 0, 5]].concat());
        let (reason, message) = (Reason::PolicyDenied, Some("no"));
        let told = Told::Close {
            stream,
            reason,
            message,
        };
        assert_eq!(told.write(), [&front(6, 4)[..], &[0, 5], b"no"].concat());
        let open = of_client::open(0x0102_0304, "a.b", 80);
        assert_eq!(open, [&front(1, 7)[..], &[0, 80, 0, 3], b"a.b"].concat());
        let read = Frame::read(&open).unwrap();
        let port = NonZeroU16::new(80).unwrap();
        let expected = Frame::Open {
            stream,
            host: "a.b",
            port,
        };
        assert_eq!(read, expected);
        assert_eq!(Reason::Reset as u16, 11);
    }

    #[test]
    fn a_long_message_is_cut_between_letters() {
        let long = format!("a{}", "é".repeat(600));
        let told = Told::Close {
            stream: of_client::id(1),
            reason: Reason::DnsFailed,
            message: Some(&long),
        };
        let bytes = told.write();
        assert_eq!(bytes.len(), HEADER + 2 + 1023);
        assert_eq!(Frame::read(&bytes), Ok(Frame::Close(of_client::id(1))));
    }

    #[test]
    fn everything_else_is_refused_in_the_words_of_paseo() {
        let mut version = raw(PING, 0, b"");
        version[0] = 2;
        let mut reserved = raw(PING, 0, b"");
        reserved[15] = 1;
        let mut length = raw(PING, 0, b"abc");
        length[11] = 4;
        let cases = [
            (vec![1; 15], "Expected at least 16 bytes, got 15"),
            (version, "Unsupported network tunnel protocol version: 2"),
            (reserved, "Reserved header bits must be 0"),
            (
                length,
                "Header payloadLength 4 does not match buffer payload length 3",
            ),
            (raw(9, 1, b""), "Unknown network tunnel frame type: 9"),
            (raw(OPEN, 0, b""), "Open requires streamId >= 1"),
            (raw(OPEN, 1, b"abc"), "Open payload too short"),
            (raw(OPEN, 1, &[0, 0, 0, 1, 65]), "Invalid Open port: 0"),
            (raw(OPEN, 1, &[0, 1, 0, 0]), "Invalid Open host length: 0"),
            (
                raw(OPEN, 1, &[0, 1, 0, 2, 65]),
                "Open payload length 5 does not match host length 2",
            ),
            (
                raw(OPEN, 1, &[0, 1, 0, 1, 255]),
                "Invalid UTF-8 in Open host",
            ),
            (
                raw(DATA, 1, &vec![0; LARGEST + 1]),
                "Data payload 65537 exceeds max 65536",
            ),
            (
                raw(CREDIT, 0, &[0; 4]),
                "WindowUpdate creditBytes must be > 0",
            ),
            (raw(CREDIT, 0, b""), "WindowUpdate payload must be 4 bytes"),
            (raw(HALF_CLOSE, 1, b"a"), "HalfClose payload must be empty"),
            (raw(CLOSE, 1, &[0]), "Close payload too short"),
            (raw(CLOSE, 1, &[0, 12]), "Unknown close reason: 12"),
            (raw(PING, 1, b""), "ping requires streamId === 0"),
            (raw(PONG, 0, &[0; 65]), "pong payload exceeds max 64 bytes"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(Frame::read(&bytes).unwrap_err().to_string(), expected);
        }
    }
}
