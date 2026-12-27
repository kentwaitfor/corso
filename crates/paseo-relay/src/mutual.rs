//! The same encryption between two daemons that know each other by lasting keys, without a relay:
//! `Noise_XX_25519_ChaChaPoly_SHA256`. The one that connects sees the key of the other one before it says anything
//! about itself, and gives nothing away to a daemon with another key than the expected one.

use std::fmt;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use snow::HandshakeState;

use crate::channel::Channel;
use crate::keys::{DaemonKeys, PublicKey, WrongKey};
use crate::noise::{LONGEST, Role, TAG, mutual};
use crate::{Random, Refused};

/// What two public keys and their authentication add to a message.
const MOST_AROUND: usize = 2 * 32 + 2 * TAG;

/// The lasting key by which daemons know a daemon. It is another one than that for the relay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MachineKey(PublicKey);

impl MachineKey {
    pub fn read(text: &str) -> Result<Self, WrongKey> {
        let bytes = BASE64_URL_SAFE_NO_PAD.decode(text).map_err(|_| WrongKey)?;
        let bytes = bytes.try_into().map_err(|_| WrongKey)?;
        Ok(Self(PublicKey(bytes)))
    }

    /// In a form that fits into an address.
    pub fn write(&self) -> String {
        BASE64_URL_SAFE_NO_PAD.encode(self.0.0)
    }

    fn of(noise: &HandshakeState) -> Result<Self, Refused> {
        let key = noise.get_remote_static().ok_or(Refused::Noise)?;
        let key = key.try_into().map_err(|_| Refused::NoiseKey)?;
        Ok(Self(PublicKey(key)))
    }
}

/// Both halves of such a key.
#[derive(Clone)]
pub struct MachineKeys(DaemonKeys);

/// Without the secret.
impl fmt::Debug for MachineKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MachineKeys").finish_non_exhaustive()
    }
}

impl MachineKeys {
    pub fn make(random: Random) -> Self {
        let mut secret = [0; 32];
        random(&mut secret);
        Self(DaemonKeys::new(secret))
    }

    pub fn read(secret: &str) -> Result<Self, WrongKey> {
        DaemonKeys::read(secret).map(Self)
    }

    /// Only for the file with the keys.
    pub fn write_secret(&self) -> String {
        base64::prelude::BASE64_STANDARD.encode(self.0.secret)
    }

    pub fn public(&self) -> MachineKey {
        MachineKey(*self.0.public())
    }
}

/// Why a daemon does not go on with the one that it reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unmet {
    #[error("the daemon has another key")]
    Stranger,
    #[error(transparent)]
    Broken(#[from] Refused),
}

impl From<snow::Error> for Unmet {
    fn from(error: snow::Error) -> Self {
        Self::Broken(error.into())
    }
}

/// The side that connects, before it heard anything.
pub struct Calling(HandshakeState);

/// The side that connects, once it knows who answered. Only now it can show something.
pub struct Met {
    noise: HandshakeState,
    pub key: MachineKey,
}

impl Calling {
    /// Returns the first message as well.
    pub fn new(own: &MachineKeys, random: Random) -> Result<(Self, Vec<u8>), Refused> {
        let mut noise = mutual(&own.0, Role::Calls, random)?;
        let first = write(&mut noise, &[])?;
        Ok((Self(noise), first))
    }

    /// Takes the answer. If the key is known already, no other one will do.
    pub fn meet(self, answer: &[u8], known: Option<&MachineKey>) -> Result<Met, Unmet> {
        let Self(mut noise) = self;
        read(&mut noise, answer)?;
        let key = MachineKey::of(&noise)?;
        match known {
            Some(known) if *known != key => Err(Unmet::Stranger),
            _ => Ok(Met { noise, key }),
        }
    }
}

impl Met {
    /// Shows the own key, and `shown` only to the daemon with the key that was met. Returns the last message.
    pub fn show(self, shown: &[u8]) -> Result<(Vec<u8>, Channel), Refused> {
        let Self { mut noise, .. } = self;
        let last = write(&mut noise, shown)?;
        Ok((last, channel(noise)?))
    }
}

/// The side that was reached.
pub struct Answering(HandshakeState);

/// Who came, and what they showed.
pub struct Arrived {
    pub key: MachineKey,
    pub shown: Vec<u8>,
    pub channel: Channel,
}

impl Answering {
    /// Takes the first message and returns the answer to it.
    pub fn new(
        own: &MachineKeys,
        first: &[u8],
        random: Random,
    ) -> Result<(Self, Vec<u8>), Refused> {
        let mut noise = mutual(&own.0, Role::Answers, random)?;
        read(&mut noise, first)?;
        let answer = write(&mut noise, &[])?;
        Ok((Self(noise), answer))
    }

    /// Takes the last message.
    pub fn arrive(self, last: &[u8]) -> Result<Arrived, Refused> {
        let Self(mut noise) = self;
        let shown = read(&mut noise, last)?;
        Ok(Arrived {
            key: MachineKey::of(&noise)?,
            shown,
            channel: channel(noise)?,
        })
    }
}

fn channel(noise: HandshakeState) -> Result<Channel, Refused> {
    Ok(Channel::new(noise.into_transport_mode()?, true, None))
}

fn write(noise: &mut HandshakeState, open: &[u8]) -> Result<Vec<u8>, Refused> {
    let mut message = vec![0; open.len() + MOST_AROUND];
    let length = noise.write_message(open, &mut message)?;
    message.truncate(length);
    Ok(message)
}

fn read(noise: &mut HandshakeState, message: &[u8]) -> Result<Vec<u8>, Refused> {
    let mut open = vec![0; message.len().min(LONGEST)];
    let length = noise.read_message(message, &mut open)?;
    open.truncate(length);
    Ok(open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, Received};

    fn keys(number: u8) -> MachineKeys {
        MachineKeys(DaemonKeys::new([number; 32]))
    }

    fn random(bytes: &mut [u8]) {
        bytes.fill(7);
    }

    /// Whether some bytes can be read in a message.
    fn is_in(open: &[u8], message: &[u8]) -> bool {
        message.windows(open.len()).any(|part| part == open)
    }

    #[test]
    fn both_sides_learn_who_the_other_one_is() {
        let (a, b) = (keys(1), keys(2));
        let (calling, first) = Calling::new(&a, random).unwrap();
        let (answering, answer) = Answering::new(&b, &first, random).unwrap();
        let met = calling.meet(&answer, Some(&b.public())).unwrap();
        assert_eq!(met.key, b.public());
        let (last, mut from_a) = met.show(b"code").unwrap();
        assert!(!is_in(b"code", &last) && !is_in(&a.public().0.0, &last));
        let arrived = answering.arrive(&last).unwrap();
        assert_eq!((arrived.key, &*arrived.shown), (a.public(), &b"code"[..]));

        let mut from_b = arrived.channel;
        let hello = Frame::Text("hello".into());
        let sealed = from_a.seal(&hello).unwrap();
        assert_eq!(from_b.open(&sealed), Ok(Received::Message(hello.clone())));
        let sealed = from_b.seal(&hello).unwrap();
        assert_eq!(from_a.open(&sealed), Ok(Received::Message(hello)));
    }

    #[test]
    fn a_daemon_with_another_key_gets_nothing() {
        let (calling, first) = Calling::new(&keys(1), random).unwrap();
        let (_, answer) = Answering::new(&keys(3), &first, random).unwrap();
        let met = calling.meet(&answer, Some(&keys(2).public()));
        assert_eq!(met.err(), Some(Unmet::Stranger));
    }

    #[test]
    fn a_changed_message_is_refused() {
        let (calling, first) = Calling::new(&keys(1), random).unwrap();
        let (_, mut answer) = Answering::new(&keys(2), &first, random).unwrap();
        // The key of the other side is in here, encrypted.
        answer[40] ^= 1;
        let met = calling.meet(&answer, None);
        assert_eq!(met.err(), Some(Unmet::Broken(Refused::Noise)));

        let (calling, first) = Calling::new(&keys(1), random).unwrap();
        let (answering, answer) = Answering::new(&keys(2), &first, random).unwrap();
        let (mut last, _) = calling.meet(&answer, None).unwrap().show(b"code").unwrap();
        *last.last_mut().unwrap() ^= 1;
        assert_eq!(answering.arrive(&last).err(), Some(Refused::Noise));
        assert!(Answering::new(&keys(2), b"short", random).is_err());
    }

    #[test]
    fn keys_can_be_written_and_read_again() {
        let keys = MachineKeys::make(random);
        let again = MachineKeys::read(&keys.write_secret()).unwrap();
        assert_eq!(again.public(), keys.public());
        let text = keys.public().write();
        assert!(
            text.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        );
        assert_eq!(MachineKey::read(&text), Ok(keys.public()));
        assert_eq!(MachineKey::read("short"), Err(WrongKey));
        assert_eq!(format!("{keys:?}"), "MachineKeys { .. }");
    }
}
