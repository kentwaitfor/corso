use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::lock::{Instance, Lock, Pid};
use crate::machine::{Machine, NotLeft, Unreadable};

/// Another program can be writing the file at the same moment.
const READS: usize = 10;
const READ_PAUSE: Duration = Duration::from_millis(50);
const EXIT_PAUSE: Duration = Duration::from_millis(100);
/// How long a daemon gets for closing its terminals and ending.
const TIME_TO_END: Duration = Duration::from_secs(15);

/// The daemon that this start of the app started, if there is one.
/// Every clone knows the same one, so that the app can stop it while it is still starting.
#[derive(Debug, Clone, Default)]
pub struct OwnDaemon {
    started: Arc<Mutex<Option<Instance>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// It got the signal and ended.
    Ended,
    /// It had ended before.
    WasNotRunning,
    /// The daemon there belongs to somebody else, and goes on.
    NotOurs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotStopped {
    /// The user confirmed one daemon, and now there is another one or none.
    Changed,
    /// Another daemon took the folder while the one before was ending.
    Replaced(Pid),
    StillRunning(Pid),
    NoDaemon(Pid),
    Unreadable,
    Refused(String),
    /// The daemon is gone, but some of its terminals may go on.
    Terminals(String),
}

impl fmt::Display for NotStopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str(
                "Daemon changed since confirmation; inspect its current home and PID before \
                 stopping it.",
            ),
            Self::Replaced(pid) => write!(
                f,
                "Supervisor changed; stop of PID {} was not confirmed.",
                pid.number()
            ),
            Self::StillRunning(pid) => write!(
                f,
                "Timed out waiting for supervisor PID {} to exit.",
                pid.number()
            ),
            Self::NoDaemon(_) => f.write_str("Refusing to stop invalid supervisor PID"),
            Self::Unreadable => Unreadable.fmt(f),
            Self::Refused(why) | Self::Terminals(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for NotStopped {}

impl From<Unreadable> for NotStopped {
    fn from(_: Unreadable) -> Self {
        Self::Unreadable
    }
}

/// The daemon that uses the folder now, whoever started it. It can wait half a second.
pub fn running(machine: &mut impl Machine) -> Result<Option<Lock>, Unreadable> {
    Ok(read(machine)?.filter(|lock| is_running(lock, machine)))
}

impl OwnDaemon {
    fn instance(&self) -> MutexGuard<'_, Option<Instance>> {
        // Nothing can fail between two changes of it.
        self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call it with the lock file that the started process wrote. A file with another number is of
    /// a daemon that was faster, and that one isn't the app's.
    pub fn started(&self, child: Pid, lock: &Lock) -> bool {
        let is_own = lock.instance.pid == child;
        if is_own {
            *self.instance() = Some(lock.instance.clone());
        }
        is_own
    }

    pub fn owns(&self, lock: &Lock) -> bool {
        self.instance().as_ref() == Some(&lock.instance)
    }

    /// For the moment when the app quits. Never touches a daemon of somebody else.
    pub fn stop(&self, machine: &mut impl Machine) -> Result<Stopped, NotStopped> {
        match running(machine)? {
            None => Ok(self.forget()),
            Some(lock) if self.owns(&lock) => self.end(&lock, machine),
            Some(_) => Ok(Stopped::NotOurs),
        }
    }

    /// Stops the daemon that the user saw and agreed to stop, whoever started it.
    pub fn stop_confirmed(
        &self,
        confirmed: &Instance,
        machine: &mut impl Machine,
    ) -> Result<Stopped, NotStopped> {
        match running(machine)? {
            Some(lock) if lock.instance == *confirmed => self.end(&lock, machine),
            _ => Err(NotStopped::Changed),
        }
    }

    /// Makes room for a daemon of another version, and keeps the terminals for it if that is
    /// possible. As in Paseo, this is for every daemon that an app started, also an earlier one.
    pub fn replace(
        &self,
        seen: &Instance,
        machine: &mut impl Machine,
    ) -> Result<Stopped, NotStopped> {
        let lock = match running(machine)? {
            Some(lock) if lock.instance == *seen && lock.desktop_managed => lock,
            Some(_) => return Ok(Stopped::NotOurs),
            None => return Ok(self.forget()),
        };
        match machine.leave_terminals() {
            Ok(()) => {
                if self.owns(&lock) {
                    self.forget();
                }
                Ok(Stopped::Ended)
            }
            Err(NotLeft::CannotKeep) => self.end(&lock, machine),
            Err(NotLeft::Failed(why)) => Err(NotStopped::Refused(why)),
        }
    }

    fn forget(&self) -> Stopped {
        *self.instance() = None;
        Stopped::WasNotRunning
    }

    fn end(&self, lock: &Lock, machine: &mut impl Machine) -> Result<Stopped, NotStopped> {
        let pid = lock.instance.pid;
        if pid.is_first() || pid == machine.own_pid() {
            return Err(NotStopped::NoDaemon(pid));
        }
        // The daemon can have been replaced while the app looked at it.
        match read(machine)? {
            Some(now) if now.instance != lock.instance => return Err(NotStopped::Replaced(pid)),
            Some(now) if is_running(&now, machine) => {}
            _ => {
                machine.remove_lock(&lock.instance);
                self.forget();
                end_terminals(machine)?;
                return Ok(Stopped::WasNotRunning);
            }
        }
        let deadline = machine.uptime() + TIME_TO_END;
        machine.ask_to_end(pid).map_err(NotStopped::Refused)?;
        while is_running(lock, machine) {
            if read(machine)?.is_some_and(|now| now.instance != lock.instance) {
                return Err(NotStopped::Replaced(pid));
            }
            if machine.uptime() >= deadline {
                return Err(NotStopped::StillRunning(pid));
            }
            machine.wait(EXIT_PAUSE);
        }
        machine.remove_lock(&lock.instance);
        if self.owns(lock) {
            *self.instance() = None;
        }
        // It did that itself, unless it was killed.
        end_terminals(machine)?;
        Ok(Stopped::Ended)
    }
}

fn end_terminals(machine: &mut impl Machine) -> Result<(), NotStopped> {
    // Those of another daemon that was started right away are its own.
    if running(machine)?.is_some() {
        return Ok(());
    }
    machine.end_terminals().map_err(NotStopped::Terminals)
}

fn is_running(lock: &Lock, machine: &impl Machine) -> bool {
    lock.is_of_this_boot(machine.boot_id().as_deref(), machine.booted_at())
        && machine.exists(lock.instance.pid)
}

fn read(machine: &mut impl Machine) -> Result<Option<Lock>, Unreadable> {
    let mut is_empty = false;
    for _ in 0..READS {
        match machine.read_lock() {
            Ok(None) => return Ok(None),
            Ok(Some(text)) => {
                if let Some(lock) = Lock::parse(&text) {
                    return Ok(Some(lock));
                }
                is_empty = text.is_empty();
            }
            Err(Unreadable) => is_empty = false,
        }
        machine.wait(READ_PAUSE);
    }
    // A daemon writes right after it makes the file, so this one stopped in between.
    if is_empty { Ok(None) } else { Err(Unreadable) }
}
