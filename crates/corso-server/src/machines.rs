//! Lets daemons on other machines in by their own keys, and keeps the list of them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use corso_config::passwords::Passwords;
use corso_core::access::Refusal;
use corso_core::machines::{Code, Machine, MachineId, MachineKey, Machines, Mark, Reason};
use corso_relay::MachineKeys;
use corso_system::machine_file::MachineFile;
use jiff::Timestamp;
use thiserror::Error;
use tokio::sync::watch;
use uuid::Uuid;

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
    Full(#[from] corso_core::machines::Full),
    #[error("the password changed meanwhile")]
    Changed,
    #[error("the list of known machines cannot be read or saved")]
    Broken,
}

impl NoEntry {
    /// Whether the same daemon can have more luck soon.
    pub fn is_for_now(&self) -> bool {
        // There is room again once the user takes one away.
        matches!(
            self,
            Self::Busy | Self::Broken | Self::Changed | Self::Full(_)
        )
    }
}

pub struct KnownMachines {
    pub keys: MachineKeys,
    file: MachineFile,
    /// `None` if the file cannot be read.
    known: Mutex<Option<Known>>,
    /// Changes when the user takes one away, or all of them with another password.
    removals: watch::Sender<()>,
}

struct Known {
    machines: Machines,
    /// Everybody was forgotten, but the file still has them.
    is_ahead: bool,
}

/// Tells a connection when its daemon may not be here any more.
#[derive(Clone)]
pub struct Stay {
    machines: Arc<KnownMachines>,
    id: MachineId,
    removals: watch::Receiver<()>,
}

impl std::fmt::Debug for Stay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Stay").field(&self.id).finish()
    }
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
            known: Mutex::new(known.map(|machines| Known {
                machines,
                is_ahead: false,
            })),
            removals: watch::Sender::default(),
        })
    }

    /// Forgets everybody if the password is another one now, also in the file. Has to be called after each change.
    pub fn follow(&self, passwords: &Passwords) {
        // An error is in the log, and until the list is saved nobody comes in.
        let _ = self.with(passwords, |_| Ok(()));
    }

    /// Works with the list for the password that counts now.
    fn with<T>(
        &self,
        passwords: &Passwords,
        work: impl FnOnce(&mut Machines) -> Result<T, NoEntry>,
    ) -> Result<T, NoEntry> {
        let mut known = self.known();
        let known = known.as_mut().ok_or(NoEntry::Broken)?;
        if known.machines.follow(&passwords.mark()) {
            // Without a file there is nobody to forget.
            known.is_ahead = self.file.exists();
            self.removals.send_replace(());
        }
        if known.is_ahead {
            // Otherwise they would be known again with the earlier password, after a restart.
            self.save(&known.machines)?;
            known.is_ahead = false;
        }
        work(&mut known.machines)
    }

    fn save(&self, machines: &Machines) -> Result<(), NoEntry> {
        self.file.save(machines).map_err(|error| {
            tracing::error!("cannot save the known machines: {error:#}");
            NoEntry::Broken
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
        let is_free = trusted || mark.is_none();
        let mut id = self.enter(&shown, is_free, &mark, passwords)?;
        if id.is_none() {
            let password = shown.password.clone().ok_or(NoEntry::Unknown)?;
            let checked = passwords.check(password).await;
            checked.map_err(|refusal| match refusal {
                Refusal::Throttled => NoEntry::Busy,
                _ => NoEntry::WrongPassword,
            })?;
            id = self.enter(&shown, true, &mark, passwords)?;
        }
        Ok(Stay {
            machines: Arc::clone(self),
            id: id.ok_or(NoEntry::Unknown)?,
            removals,
        })
    }

    /// `None` if the daemon still has to show the password. Whether it `is_proved` was found out for the password with
    /// the `mark`, and does not count for another one.
    fn enter(
        &self,
        shown: &Shown,
        is_proved: bool,
        mark: &Mark,
        passwords: &Passwords,
    ) -> Result<Option<MachineId>, NoEntry> {
        self.with(passwords, |known| match known.mark() == mark {
            true => self.enter_list(known, shown, is_proved),
            false => Err(NoEntry::Changed),
        })
    }

    fn enter_list(
        &self,
        known: &mut Machines,
        shown: &Shown,
        is_proved: bool,
    ) -> Result<Option<MachineId>, NoEntry> {
        let now = format!("{:.3}", Timestamp::now());
        if let Some(id) = known.came(&shown.key, &shown.name, &now) {
            if let Some(code) = &shown.code {
                known.use_up(code, Instant::now());
            }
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
        self.save(&next)?;
        *known = next;
        Ok(Some(id))
    }

    /// A new code, which replaces the one before.
    pub fn invite(&self, passwords: &Passwords) -> Result<Code, NoEntry> {
        let code = Code(BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 18]>()));
        self.with(passwords, |known| {
            known.invite(code.clone(), Instant::now());
            Ok(code)
        })
    }

    pub fn all(&self, passwords: &Passwords) -> Result<Vec<Machine>, NoEntry> {
        self.with(passwords, |known| Ok(known.all().to_vec()))
    }

    /// Ends the connection of the daemon as well. Returns whether it was known.
    pub fn remove(&self, id: &MachineId, passwords: &Passwords) -> Result<bool, NoEntry> {
        self.with(passwords, |known| {
            let mut next = known.clone();
            if !next.remove(id) {
                return Ok(false);
            }
            self.save(&next)?;
            *known = next;
            self.removals.send_replace(());
            Ok(true)
        })
    }

    fn has(&self, id: &MachineId) -> bool {
        let known = self.known();
        let mut all = known.iter().flat_map(|known| known.machines.all());
        all.any(|machine| machine.id == *id)
    }

    fn known(&self) -> MutexGuard<'_, Option<Known>> {
        // The list is replaced in single steps, so it is whole after a panic.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use corso_config::Password;
    use corso_system::files::TestFolder;

    use super::*;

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

        let code = machines.invite(&passwords).unwrap();
        let with_code = |name| Shown {
            code: Some(code.clone()),
            ..shown(name)
        };
        assert_eq!(admit(with_code("b")).await, Ok(()));
        assert_eq!(admit(with_code("c")).await, Err(NoEntry::Unknown));
        assert_eq!(admit(with_code("b")).await, Ok(()));

        // Both are still known after a restart.
        let again = super::tests::machines(&folder);
        let names = again.all(&passwords).unwrap();
        let names: Vec<_> = names.into_iter().map(|machine| machine.name).collect();
        assert_eq!(names, ["a", "b"]);
        // And nobody is with another password.
        let open = Passwords::new(Password::None).unwrap();
        assert!(again.all(&open).unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_a_password_everybody_becomes_known() {
        let folder = TestFolder::new();
        let machines = machines(&folder);
        let open = Passwords::new(Password::None).unwrap();
        assert!(machines.admit(shown("a"), &open, false).await.is_ok());
        assert_eq!(machines.all(&open).unwrap().len(), 1);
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
        let id = machines.all(&open).unwrap()[0].id.clone();
        assert_eq!(machines.remove(&id, &open), Ok(true));
        assert_eq!(machines.remove(&id, &open), Ok(false));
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

    fn with_code(name: &str, code: &Code) -> Shown {
        Shown {
            code: Some(code.clone()),
            ..shown(name)
        }
    }

    #[tokio::test]
    async fn a_code_counts_once_also_for_a_known_daemon() {
        let folder = TestFolder::new();
        let (machines, passwords) = (machines(&folder), passwords("p"));
        let admit = async |shown| machines.admit(shown, &passwords, false).await.map(drop);
        let first = machines.invite(&passwords).unwrap();
        admit(with_code("a", &first)).await.unwrap();
        let second = machines.invite(&passwords).unwrap();
        admit(with_code("a", &second)).await.unwrap();
        assert_eq!(admit(with_code("c", &second)).await, Err(NoEntry::Unknown));

        let third = machines.invite(&passwords).unwrap();
        let id = machines.all(&passwords).unwrap()[0].id.clone();
        assert_eq!(machines.remove(&id, &passwords), Ok(true));
        assert_eq!(admit(with_code("a", &third)).await, Err(NoEntry::Unknown));
    }

    #[tokio::test]
    async fn an_earlier_password_brings_nobody_back() {
        let folder = TestFolder::new();
        let (one, two) = (passwords("one"), passwords("two"));
        let first = machines(&folder);
        let mut stay = first.admit(shown("a"), &one, true).await.unwrap();
        first.follow(&one);
        assert_eq!(first.all(&one).unwrap().len(), 1);
        first.follow(&two);
        stay.is_over().await;
        assert!(machines(&folder).all(&one).unwrap().is_empty());

        // The same if the password changed while the daemon was stopped.
        let second = machines(&folder);
        second.follow(&one);
        second.admit(shown("a"), &one, true).await.unwrap();
        machines(&folder).follow(&two);
        assert!(machines(&folder).all(&one).unwrap().is_empty());
    }

    #[tokio::test]
    async fn nobody_comes_in_until_the_list_of_the_new_password_is_saved() {
        let folder = TestFolder::new();
        let (one, two) = (passwords("one"), passwords("two"));
        let machines = machines(&folder);
        machines.admit(shown("a"), &one, true).await.unwrap();
        let (path, away) = (folder.0.join("machines.json"), folder.0.join("away"));
        std::fs::rename(&path, &away).unwrap();
        // A folder in its place cannot be replaced.
        std::fs::create_dir_all(path.join("full")).unwrap();
        machines.follow(&two);
        for passwords in [&one, &two] {
            let entry = machines.admit(shown("a"), passwords, true).await;
            assert_eq!(entry.map(drop), Err(NoEntry::Broken));
        }
        std::fs::remove_dir_all(&path).unwrap();
        assert!(machines.all(&two).unwrap().is_empty());
        assert!(path.is_file());
    }

    #[test]
    fn what_was_proved_for_another_password_does_not_count() {
        let folder = TestFolder::new();
        let machines = machines(&folder);
        let new = passwords("new");
        for before in [None, passwords("old").mark()] {
            let entry = machines.enter(&shown("a"), true, &before, &new);
            assert_eq!(entry, Err(NoEntry::Changed));
        }
        assert!(machines.all(&new).unwrap().is_empty());
        let entry = machines.enter(&shown("a"), true, &new.mark(), &new);
        assert!(matches!(entry, Ok(Some(_))));
    }

    #[test]
    fn a_full_list_can_have_room_again() {
        assert!(NoEntry::from(corso_core::machines::Full).is_for_now());
        assert!(!NoEntry::Unknown.is_for_now() && !NoEntry::WrongPassword.is_for_now());
    }
}
