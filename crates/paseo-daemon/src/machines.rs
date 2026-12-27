//! Lets daemons on other machines in by their own keys, and keeps the list of them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use jiff::Timestamp;
use paseo_core::access::Refusal;
use paseo_core::machines::{Code, Machine, MachineId, MachineKey, Machines, Mark, Reason};
use paseo_relay::MachineKeys;
use thiserror::Error;
use tokio::sync::watch;
use uuid::Uuid;

use crate::adapters::machine_file::MachineFile;
use crate::passwords::Passwords;

/// What a daemon shows when it comes.
pub struct Shown {
    pub key: MachineKey,
    pub name: String,
    pub code: Option<Code>,
    pub password: Option<String>,
}

/// Why a daemon may not come in.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum NoEntry {
    #[error("it is not known, and showed neither a code that counts nor the password")]
    Unknown,
    #[error("the password is wrong")]
    WrongPassword,
    #[error("too many passwords are being checked")]
    Busy,
    #[error(transparent)]
    Full(#[from] paseo_core::machines::Full),
    #[error("the list of known machines cannot be read or saved")]
    Broken,
}

impl NoEntry {
    /// Whether the same daemon can have more luck soon.
    pub fn is_for_now(&self) -> bool {
        matches!(self, Self::Busy | Self::Broken)
    }
}

pub struct KnownMachines {
    pub keys: MachineKeys,
    file: MachineFile,
    /// `None` if the file cannot be read.
    known: Mutex<Option<Machines>>,
    /// Changes when the user takes one away.
    removals: watch::Sender<()>,
}

/// Tells a connection when its daemon may not be here any more.
pub struct Stay {
    machines: Arc<KnownMachines>,
    id: MachineId,
    removals: watch::Receiver<()>,
}

impl Stay {
    /// Returns when the user took the daemon away.
    pub async fn is_over(&mut self) {
        while self.removals.changed().await.is_ok() {
            if !self.machines.has(&self.id) {
                return;
            }
        }
        std::future::pending().await
    }
}

impl KnownMachines {
    pub fn new(keys: MachineKeys, file: MachineFile, known: Option<Machines>) -> Arc<Self> {
        Arc::new(Self {
            keys,
            file,
            known: Mutex::new(known),
            removals: watch::Sender::default(),
        })
    }

    /// Lets a daemon in that is known, or that shows a code or the password. From then on it is known. A `trusted` one
    /// came over the user's own socket.
    pub async fn admit(
        self: &Arc<Self>,
        shown: Shown,
        passwords: &Passwords,
        trusted: bool,
    ) -> Result<Stay, NoEntry> {
        // From before the check, so that no removal is missed.
        let removals = self.removals.subscribe();
        let mark = passwords.mark();
        let mut id = self.enter(&shown, trusted || mark.is_none(), passwords)?;
        if id.is_none() {
            let password = shown.password.clone().ok_or(NoEntry::Unknown)?;
            let checked = passwords.check(password).await;
            checked.map_err(|refusal| match refusal {
                Refusal::Throttled => NoEntry::Busy,
                _ => NoEntry::WrongPassword,
            })?;
            // It was right for the password of that time.
            if passwords.mark() != mark {
                return Err(NoEntry::WrongPassword);
            }
            id = self.enter(&shown, true, passwords)?;
        }
        Ok(Stay {
            machines: Arc::clone(self),
            id: id.ok_or(NoEntry::Unknown)?,
            removals,
        })
    }

    /// `None` if the daemon still has to show the password.
    fn enter(
        &self,
        shown: &Shown,
        is_proved: bool,
        passwords: &Passwords,
    ) -> Result<Option<MachineId>, NoEntry> {
        let mut known = self.known();
        let known = known.as_mut().ok_or(NoEntry::Broken)?;
        known.follow(&passwords.mark());
        let now = format!("{:.3}", Timestamp::now());
        if let Some(id) = known.came(&shown.key, &shown.name, &now) {
            if let Err(error) = self.file.save(known) {
                tracing::warn!("cannot save when a machine was here: {error:#}");
            }
            return Ok(Some(id));
        }
        let has_code = |code: &Code| known.takes(code, Instant::now());
        let by = match &shown.code {
            Some(code) if has_code(code) => Reason::Code,
            _ if is_proved => Reason::Password,
            _ => return Ok(None),
        };
        let id = MachineId(format!(
            "mch_{}",
            &Uuid::new_v4().simple().to_string()[..12]
        ));
        let mut next = known.clone();
        next.add(
            Machine {
                id: id.clone(),
                key: shown.key.clone(),
                name: shown.name.clone(),
                added: now.clone(),
                last_seen: now,
            },
            by,
        )?;
        self.file.save(&next).map_err(|error| {
            tracing::error!("cannot save the known machines: {error:#}");
            NoEntry::Broken
        })?;
        *known = next;
        Ok(Some(id))
    }

    /// A new code, which replaces the one before.
    pub fn invite(&self, mark: &Mark) -> Result<Code, NoEntry> {
        let code = Code(BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 18]>()));
        let mut known = self.known();
        let known = known.as_mut().ok_or(NoEntry::Broken)?;
        known.follow(mark);
        known.invite(code.clone(), Instant::now());
        Ok(code)
    }

    pub fn all(&self, mark: &Mark) -> Result<Vec<Machine>, NoEntry> {
        let mut known = self.known();
        let known = known.as_mut().ok_or(NoEntry::Broken)?;
        known.follow(mark);
        Ok(known.all().to_vec())
    }

    /// Ends the connection of the daemon as well. Returns whether it was known.
    pub fn remove(&self, id: &MachineId, mark: &Mark) -> Result<bool, NoEntry> {
        {
            let mut known = self.known();
            let known = known.as_mut().ok_or(NoEntry::Broken)?;
            let mut next = known.clone();
            next.follow(mark);
            if !next.remove(id) {
                return Ok(false);
            }
            self.file.save(&next).map_err(|error| {
                tracing::error!("cannot save the known machines: {error:#}");
                NoEntry::Broken
            })?;
            *known = next;
        }
        self.removals.send_replace(());
        Ok(true)
    }

    fn has(&self, id: &MachineId) -> bool {
        let known = self.known();
        let mut all = known.iter().flat_map(Machines::all);
        all.any(|machine| machine.id == *id)
    }

    fn known(&self) -> MutexGuard<'_, Option<Machines>> {
        // The list is replaced in single steps, so it is whole after a panic.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::files::TestFolder;
    use crate::config::Password;

    fn shown(name: &str) -> Shown {
        Shown {
            key: MachineKey(format!("key of {name}")),
            name: name.into(),
            code: None,
            password: None,
        }
    }

    fn passwords(password: &str) -> Passwords {
        let hash = bcrypt::hash(password, 4).unwrap();
        Passwords::new(Password::Saved(hash)).unwrap()
    }

    fn machines(folder: &TestFolder) -> Arc<KnownMachines> {
        let file = MachineFile::new(&folder.0);
        let known = file.load().unwrap();
        KnownMachines::new(MachineKeys::make(rand::fill), file, Some(known))
    }

    #[tokio::test]
    async fn a_daemon_shows_a_code_or_the_password_once() {
        let folder = TestFolder::new();
        let (machines, passwords) = (machines(&folder), passwords("right"));
        let admit = async |shown| machines.admit(shown, &passwords, false).await.map(drop);
        assert_eq!(admit(shown("a")).await, Err(NoEntry::Unknown));
        let with = |name, password: &str| Shown {
            password: Some(password.into()),
            ..shown(name)
        };
        assert_eq!(admit(with("a", "wrong")).await, Err(NoEntry::WrongPassword));
        assert_eq!(admit(with("a", "right")).await, Ok(()));
        assert_eq!(admit(shown("a")).await, Ok(()));

        let code = machines.invite(&passwords.mark()).unwrap();
        let with_code = |name| Shown {
            code: Some(code.clone()),
            ..shown(name)
        };
        assert_eq!(admit(with_code("b")).await, Ok(()));
        assert_eq!(admit(with_code("c")).await, Err(NoEntry::Unknown));
        assert_eq!(admit(with_code("b")).await, Ok(()));

        // Both are still known after a restart.
        let again = super::tests::machines(&folder);
        let names = again.all(&passwords.mark()).unwrap();
        let names: Vec<_> = names.into_iter().map(|machine| machine.name).collect();
        assert_eq!(names, ["a", "b"]);
        // And nobody is with another password.
        assert!(again.all(&None).unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_a_password_everybody_becomes_known() {
        let folder = TestFolder::new();
        let machines = machines(&folder);
        let open = Passwords::new(Password::None).unwrap();
        assert!(machines.admit(shown("a"), &open, false).await.is_ok());
        assert_eq!(machines.all(&None).unwrap().len(), 1);
        let closed = passwords("p");
        assert!(machines.admit(shown("a"), &closed, false).await.is_err());
        assert!(machines.admit(shown("a"), &closed, true).await.is_ok());
    }

    #[tokio::test]
    async fn a_removed_daemon_has_to_go() {
        let folder = TestFolder::new();
        let machines = machines(&folder);
        let open = Passwords::new(Password::None).unwrap();
        let mut a = machines.admit(shown("a"), &open, false).await.unwrap();
        let mut b = machines.admit(shown("b"), &open, false).await.unwrap();
        let id = machines.all(&None).unwrap()[0].id.clone();
        assert_eq!(machines.remove(&id, &None), Ok(true));
        assert_eq!(machines.remove(&id, &None), Ok(false));
        a.is_over().await;
        let moment = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(moment, b.is_over()).await.is_err());
    }

    #[tokio::test]
    async fn a_list_that_cannot_be_read_lets_nobody_in() {
        let folder = TestFolder::new();
        let file = MachineFile::new(&folder.0);
        let machines = KnownMachines::new(MachineKeys::make(rand::fill), file, None);
        let open = Passwords::new(Password::None).unwrap();
        let entry = machines.admit(shown("a"), &open, false).await;
        assert_eq!(entry.map(drop), Err(NoEntry::Broken));
        assert!(!folder.0.join("machines.json").exists());
    }
}
