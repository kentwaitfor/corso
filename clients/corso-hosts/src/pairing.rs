use crate::javascript::trim;
use crate::{DaemonKey, NotAnOffer, Offer, Password, ServerId, Target, is_pairing_link};

/// What the form for a pairing link holds.
#[derive(Clone, Default)]
pub struct Pairing {
    link: String,
    password: String,
    /// The daemon wants one.
    wants_password: bool,
    /// Of the last text that was a link.
    daemon: Option<Daemon>,
}

/// Which daemon a link leads to.
#[derive(Clone, PartialEq, Eq)]
struct Daemon {
    id: ServerId,
    key: DaemonKey,
}

/// Why nothing can be done with the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoLink {
    #[error("Paste a pairing link (.../#offer=...)")]
    Missing,
    #[error("Link must include #offer=...")]
    Other,
    #[error("Offer payload is empty")]
    Empty,
    #[error(transparent)]
    Broken(#[from] NotAnOffer),
}

/// Whoever has the link can pair, so it stays out of logs.
impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pairing").finish_non_exhaustive()
    }
}

impl Pairing {
    /// True if this leads to another daemon than before. That one doesn't get the password. A text
    /// that is no link changes nothing, because the user may still be typing.
    pub fn edit(&mut self, link: impl Into<String>) -> bool {
        self.link = link.into();
        let Ok(offer) = self.link.parse::<Offer>() else {
            return false;
        };
        let daemon = Daemon {
            id: offer.server_id,
            key: offer.key,
        };
        let before = self.daemon.replace(daemon);
        let is_other = before.is_some() && before != self.daemon;
        if is_other {
            self.password.clear();
            self.wants_password = false;
        }
        is_other
    }

    /// The daemon refused, and says whether another password would help. One that was typed goes
    /// along with the next try in any case.
    pub const fn ask_for_password(&mut self, wants_password: bool) {
        self.wants_password = wants_password;
    }

    pub const fn wants_password(&self) -> bool {
        self.wants_password
    }

    pub fn answer(&mut self, password: impl Into<String>) {
        self.password = password.into();
    }

    /// What to call the daemon while its name is not known.
    pub fn host(&self) -> String {
        let offer = self.link.parse::<Offer>();
        offer.map_or_else(
            |_| "host".into(),
            |offer| offer.server_id.as_str().to_owned(),
        )
    }

    pub fn target(&self) -> Result<Target, NoLink> {
        let link = trim(&self.link);
        if link.is_empty() {
            return Err(NoLink::Missing);
        }
        if !is_pairing_link(link) {
            return Err(NoLink::Other);
        }
        let encoded = link.split_once("#offer=").map(|(_, encoded)| encoded);
        if encoded.is_some_and(|encoded| trim(encoded).is_empty()) {
            return Err(NoLink::Empty);
        }
        link.parse::<Offer>()?;
        Ok(Target::Relay {
            link: link.to_owned(),
            password: Password::new(self.password.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "relay://relay.example:443/srv_a?key=AAAA&ssl=true";
    const SECOND: &str = "relay://relay.example:443/srv_b?key=BBBB&ssl=true";
    /// For `srv_b` with the key `BBBB`.
    const OFFER: &str = "https://app.paseo.sh/#offer=eyJ2IjoyLCJzZXJ2ZXJJZCI6InNydl9iIiwiZGFlbW9uUHVibGljS2V5QjY0IjoiQkJCQiIsInJlbGF5Ijp7ImVuZHBvaW50IjoicmVsYXkuZXhhbXBsZTo0NDMifX0";

    fn asked(link: &str) -> Pairing {
        let mut pairing = Pairing::default();
        assert!(!pairing.edit(link));
        pairing.ask_for_password(true);
        pairing.answer("made up");
        pairing
    }

    fn password(pairing: &Pairing) -> Option<String> {
        let Ok(Target::Relay { password, .. }) = pairing.target() else {
            panic!("no link");
        };
        password.map(|password| password.reveal().to_owned())
    }

    #[test]
    fn another_daemon_does_not_get_the_password() {
        let mut pairing = asked(FIRST);
        assert!(!pairing.edit("relay://relay.example:443/"));
        assert!(pairing.wants_password());
        assert!(pairing.edit(SECOND));
        assert!(!pairing.wants_password());
        assert!(!pairing.edit(SECOND));
        assert_eq!(password(&pairing), None);
    }

    #[test]
    fn the_same_daemon_keeps_the_password() {
        let mut pairing = asked(FIRST);
        assert!(!pairing.edit(format!("{FIRST} ")));
        assert_eq!(password(&pairing).as_deref(), Some("made up"));
        assert_eq!(pairing.host(), "srv_a");
    }

    #[test]
    fn a_link_with_an_offer_is_for_another_daemon_too() {
        let mut pairing = asked(FIRST);
        assert!(!pairing.edit("https://app.paseo.sh/#offer="));
        assert!(pairing.wants_password());
        assert!(pairing.edit(OFFER));
        assert_eq!(pairing.host(), "srv_b");
    }

    #[test]
    fn it_says_what_is_wrong_with_the_text() {
        let why = |text: &str| {
            let mut pairing = Pairing::default();
            pairing.edit(text);
            pairing.target().err()
        };
        assert_eq!(why(" "), Some(NoLink::Missing));
        assert_eq!(why("https://app.paseo.sh"), Some(NoLink::Other));
        assert_eq!(why("https://app.paseo.sh/#offer= "), Some(NoLink::Empty));
        assert_eq!(
            why("https://app.paseo.sh/#offer=e"),
            Some(NotAnOffer::Offer.into())
        );
        assert_eq!(
            why("relay://relay.example/srv_a"),
            Some(NotAnOffer::Uri.into())
        );
        assert_eq!(why(FIRST), None);
        assert_eq!(why(OFFER), None);
    }

    #[test]
    fn a_broken_link_gets_the_words_of_the_original() {
        let (host, srv) = (
            "relay://relay.example:443",
            "relay://relay.example:443/srv_a",
        );
        let uri = "Invalid relay connection URI";
        let no_daemon = "Relay connection URI requires a server id and key";
        for (link, words) in [
            ("https://app/#connect=%".into(), "URI malformed"),
            ("https://app/#connect=tcp%3A%2F%2Fbox%3A1".into(), uri),
            ("relay://relay.example/srv_a?key=AAAA".into(), uri),
            ("relay://me@relay.example:443/srv_a?key=AAAA".into(), uri),
            (format!("{host}/%?key=AAAA"), "URI malformed"),
            (format!("{host}/?key=AAAA"), no_daemon),
            (format!("{host}/a%2Fb?key=AAAA"), no_daemon),
            (format!("{srv}?security=none"), no_daemon),
            (
                "relay://relay.example:0/srv_a?key=AAAA".into(),
                "Invalid host:port: port must be between 1 and 65535",
            ),
            (
                format!("{srv}?key=AAAA&security=none&route=a&route=b"),
                "Relay connection URI has an unsupported security mode",
            ),
            (
                format!("{srv}?key=AAAA&route=a&route=b"),
                "Relay connection URI has duplicate route parameters",
            ),
            (
                format!("{srv}?key=AAAA&route=a"),
                "Relay connection URI has an invalid route",
            ),
        ] {
            let mut pairing = Pairing::default();
            pairing.edit(link.as_str());
            let why = pairing.target().expect_err("it is broken");
            assert_eq!(why.to_string(), words, "{link}");
        }
    }
}
