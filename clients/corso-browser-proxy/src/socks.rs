//! SOCKS5, the way in which a browser asks a proxy for a connection. Only what a browser needs of it.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::num::NonZeroU16;

use corso_tunnel_frames::Reason;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const VERSION: u8 = 5;
const WITHOUT_PASSWORD: u8 = 0;
const NO_WAY_IN: u8 = 0xff;
const CONNECT: u8 = 1;
const IPV4: u8 = 1;
const NAME: u8 = 3;
const IPV6: u8 = 4;

/// Where the browser wants to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub host: String,
    pub port: NonZeroU16,
}

/// What the browser hears about its wish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reply {
    Granted = 0,
    Failed = 1,
    Forbidden = 2,
    NoNetwork = 3,
    NoHost = 4,
    Refused = 5,
    NoSuchCommand = 7,
    NoSuchAddress = 8,
}

impl From<Reason> for Reply {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::ConnectRefused => Self::Refused,
            Reason::PolicyDenied => Self::Forbidden,
            Reason::HostUnreachable => Self::NoNetwork,
            Reason::DnsFailed | Reason::Timeout => Self::NoHost,
            Reason::Normal
            | Reason::RemoteClosed
            | Reason::StreamLimitExceeded
            | Reason::FlowControlError
            | Reason::ProtocolError
            | Reason::InternalError
            | Reason::Reset => Self::Failed,
        }
    }
}

impl Reply {
    pub async fn send(self, to: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        // The address that follows is for other uses of SOCKS.
        let bytes = [VERSION, self as u8, 0, IPV4, 0, 0, 0, 0, 0, 0];
        to.write_all(&bytes).await
    }
}

/// Why somebody gets no connection.
#[derive(Debug)]
pub enum Turned {
    /// It does not speak SOCKS5, or it is gone.
    Away,
    /// It heard why.
    Down(Reply),
}

impl From<io::Error> for Turned {
    fn from(_: io::Error) -> Self {
        Self::Away
    }
}

/// Hears where the browser wants to go. It waits for a [`Reply`] afterwards.
pub async fn greet(
    browser: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Result<Destination, Turned> {
    let [version, ways] = read(browser).await?;
    if version != VERSION {
        return Err(Turned::Away);
    }
    let ways = read_many(browser, ways).await?;
    if !ways.contains(&WITHOUT_PASSWORD) {
        browser.write_all(&[VERSION, NO_WAY_IN]).await?;
        return Err(Turned::Away);
    }
    browser.write_all(&[VERSION, WITHOUT_PASSWORD]).await?;
    let [version, command, _, kind] = read(browser).await?;
    if version != VERSION {
        return Err(Turned::Away);
    }
    match wish(browser, command, kind).await {
        Err(Turned::Down(reply)) => {
            reply.send(browser).await?;
            Err(Turned::Down(reply))
        }
        other => other,
    }
}

async fn wish(
    browser: &mut (impl AsyncRead + Unpin),
    command: u8,
    kind: u8,
) -> Result<Destination, Turned> {
    if command != CONNECT {
        return Err(Turned::Down(Reply::NoSuchCommand));
    }
    let host = match kind {
        IPV4 => Ipv4Addr::from(read::<4>(browser).await?).to_string(),
        IPV6 => Ipv6Addr::from(read::<16>(browser).await?).to_string(),
        NAME => {
            let [length] = read(browser).await?;
            if length == 0 {
                return Err(Turned::Down(Reply::Failed));
            }
            let name = read_many(browser, length).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => return Err(Turned::Down(Reply::NoSuchAddress)),
    };
    let port = u16::from_be_bytes(read(browser).await?);
    let port = NonZeroU16::new(port).ok_or(Turned::Down(Reply::Failed))?;
    Ok(Destination { host, port })
}

async fn read<const COUNT: usize>(from: &mut (impl AsyncRead + Unpin)) -> io::Result<[u8; COUNT]> {
    let mut bytes = [0; COUNT];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn read_many(from: &mut (impl AsyncRead + Unpin), count: u8) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; usize::from(count)];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What comes of these bytes, and what the browser hears.
    async fn say(bytes: &[u8]) -> (Result<Destination, Turned>, Vec<u8>) {
        let (mut browser, mut proxy) = tokio::io::duplex(1024);
        browser.write_all(bytes).await.unwrap();
        browser.shutdown().await.unwrap();
        let result = greet(&mut proxy).await;
        drop(proxy);
        let mut heard = Vec::new();
        browser.read_to_end(&mut heard).await.unwrap();
        (result, heard)
    }

    fn asking(rest: &[u8]) -> Vec<u8> {
        [&[5, 1, 0, 5][..], rest].concat()
    }

    #[tokio::test]
    async fn a_browser_says_where_it_goes() {
        let mut six = vec![1, 0, 4];
        six.extend([0; 15]);
        six.extend([1, 1, 187]);
        let cases = [
            (vec![1, 0, 1, 127, 0, 0, 1, 0, 80], "127.0.0.1", 80),
            (
                [&[1, 0, 3, 9][..], b"localhost", &[0x1f, 0x90]].concat(),
                "localhost",
                8080,
            ),
            (six, "::1", 443),
        ];
        for (bytes, host, port) in cases {
            let (result, heard) = say(&asking(&bytes)).await;
            let (host, port) = (host.to_owned(), NonZeroU16::new(port).unwrap());
            assert_eq!(result.unwrap(), Destination { host, port });
            assert_eq!(heard, [5, 0]);
        }
    }

    #[tokio::test]
    async fn whoever_asks_for_something_else_hears_why() {
        let cases: [(&[u8], Reply); 5] = [
            (&[2, 0, 1, 127, 0, 0, 1, 0, 80], Reply::NoSuchCommand),
            (&[3, 0, 1, 127, 0, 0, 1, 0, 80], Reply::NoSuchCommand),
            (&[1, 0, 2, 127, 0, 0, 1, 0, 80], Reply::NoSuchAddress),
            (&[1, 0, 3, 0, 0, 80], Reply::Failed),
            (&[1, 0, 1, 127, 0, 0, 1, 0, 0], Reply::Failed),
        ];
        for (bytes, expected) in cases {
            let (result, heard) = say(&asking(bytes)).await;
            assert!(matches!(result, Err(Turned::Down(reply)) if reply == expected));
            let reply = [5, 0, 5, expected as u8, 0, 1, 0, 0, 0, 0, 0, 0];
            assert_eq!(heard, reply, "{bytes:?}");
        }
    }

    #[tokio::test]
    async fn whoever_speaks_something_else_hears_nothing() {
        let cases: [(&[u8], &[u8]); 5] = [
            (b"GET / HTTP/1.1\r\n\r\n", &[]),
            (&[4, 1, 0, 80, 127, 0, 0, 1, 0], &[]),
            // It wants to give a password.
            (&[5, 1, 2], &[5, 0xff]),
            (&[5, 1, 0, 4, 1, 0, 1], &[5, 0]),
            (&[5], &[]),
        ];
        for (bytes, expected) in cases {
            let (result, heard) = say(bytes).await;
            assert!(matches!(result, Err(Turned::Away)), "{bytes:?}");
            assert_eq!(heard, expected, "{bytes:?}");
        }
    }
}
