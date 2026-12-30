//! The daemons on other machines that may connect to this one, each with a key of its own.

use std::fmt;
use std::time::{Duration, Instant};

/// How long a code can be used.
pub const CODE_LASTS: Duration = Duration::from_secs(10 * 60);
/// The most machines that can be known.
const MOST: usize = 128;
/// Longer names are cut.
const LONGEST_NAME: usize = 128;

/// The public key of a daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineKey(pub String);

/// Names a machine for as long as it is known.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MachineId(pub String);

/// Tells one password from the next, without the password. `None` if there is none.
pub type Mark = Option<String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: MachineId,
    pub key: MachineKey,
    /// What the daemon there says it is called.
    pub name: String,
    pub added: String,
    pub last_seen: String,
}

/// Lets in the first daemon that shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(pub String);

/// Without the code.
impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Code").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
struct Invitation {
    code: Code,
    until: Instant,
}

/// Why a daemon is let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// It showed the code of an invitation.
    Code,
    /// It showed the password, or nobody needs one.
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{MOST} machines are known already")]
pub struct Full;

/// Who is known. All of it counts only for one password: with another one, everybody has to be added again.
#[derive(Debug, Clone, Default)]
pub struct Machines {
    known: Vec<Machine>,
    mark: Mark,
    invitation: Option<Invitation>,
}

impl Machines {
    pub fn new(known: Vec<Machine>, mark: Mark) -> Self {
        Self {
            known,
            mark,
            invitation: None,
        }
    }

    pub fn all(&self) -> &[Machine] {
        &self.known
    }

    pub fn mark(&self) -> &Mark {
        &self.mark
    }

    /// Forgets everybody if the password is another one now. Returns whether something changed.
    pub fn follow(&mut self, mark: &Mark) -> bool {
        if self.mark == *mark {
            return false;
        }
        *self = Self::new(vec![], mark.clone());
        true
    }

    /// The code takes the place of an earlier one.
    pub fn invite(&mut self, code: Code, now: Instant) {
        let until = now + CODE_LASTS;
        self.invitation = Some(Invitation { code, until });
    }

    /// Notes that a known daemon came again. `None` if it is not known.
    pub fn came(&mut self, key: &MachineKey, name: &str, now: &str) -> Option<MachineId> {
        let machine = self.known.iter_mut().find(|known| known.key == *key)?;
        machine.last_seen = now.into();
        machine.name = cut(name);
        Some(machine.id.clone())
    }

    /// Whether the code would let somebody in.
    pub fn takes(&self, code: &Code, now: Instant) -> bool {
        let open = self.invitation.as_ref();
        open.is_some_and(|open| now < open.until && is_same(&open.code.0, &code.0))
    }

    /// The same, and then the code lets nobody else in. For a daemon that is known already.
    pub fn use_up(&mut self, code: &Code, now: Instant) -> bool {
        let takes = self.takes(code, now);
        if takes {
            self.invitation = None;
        }
        takes
    }

    /// Adds a daemon that is not known yet. A code is used up by that.
    pub fn add(&mut self, new: Machine, by: Reason) -> Result<(), Full> {
        if self.known.len() >= MOST {
            return Err(Full);
        }
        if by == Reason::Code {
            self.invitation = None;
        }
        self.known.push(Machine {
            name: cut(&new.name),
            ..new
        });
        Ok(())
    }

    /// Returns whether it was known. An open invitation ends, because the daemon may have the code.
    pub fn remove(&mut self, id: &MachineId) -> bool {
        let before = self.known.len();
        self.known.retain(|known| known.id != *id);
        let was_known = self.known.len() < before;
        if was_known {
            self.invitation = None;
        }
        was_known
    }
}

/// Names come from the other side and get into terminals and logs.
fn cut(name: &str) -> String {
    let shown = name
        .chars()
        .filter(|letter| !letter.is_control() && !is_unseen(*letter));
    shown.take(LONGEST_NAME).collect()
}

/// Letters that only change how others look, such as their direction: Unicode's groups Cf, Zl and Zp.
fn is_unseen(letter: char) -> bool {
    matches!(letter,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}'
        | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}'
        | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e007f}')
}

/// Looks at everything, so that the time does not tell where the first difference is.
fn is_same(one: &str, other: &str) -> bool {
    let pairs = one.bytes().zip(other.bytes());
    let difference = pairs.fold(0, |all, (a, b)| all | (a ^ b));
    one.len() == other.len() && std::hint::black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(name: &str) -> Machine {
        Machine {
            id: MachineId(name.into()),
            key: MachineKey(format!("key of {name}")),
            name: name.into(),
            added: "1".into(),
            last_seen: "1".into(),
        }
    }

    fn code(text: &str) -> Code {
        Code(text.into())
    }

    #[test]
    fn a_code_lets_one_daemon_in_and_only_for_a_while() {
        let start = Instant::now();
        let mut machines = Machines::default();
        assert!(!machines.takes(&code(""), start));
        machines.invite(code("one"), start);
        machines.invite(code("two"), start);
        assert!(!machines.takes(&code("one"), start));
        assert!(!machines.takes(&code("tw"), start));
        assert!(machines.takes(&code("two"), start + CODE_LASTS - Duration::from_secs(1)));
        assert!(!machines.takes(&code("two"), start + CODE_LASTS));
        // Somebody who came with the password leaves the code to the next one.
        machines.add(machine("a"), Reason::Password).unwrap();
        assert!(machines.takes(&code("two"), start));
        machines.add(machine("b"), Reason::Code).unwrap();
        assert!(!machines.takes(&code("two"), start));
    }

    #[test]
    fn a_known_daemon_uses_a_code_up_as_well() {
        let start = Instant::now();
        let mut machines = Machines::default();
        machines.add(machine("a"), Reason::Password).unwrap();
        machines.invite(code("one"), start);
        assert!(!machines.use_up(&code("two"), start));
        assert!(machines.use_up(&code("one"), start));
        assert!(!machines.takes(&code("one"), start));
        // Somebody who is removed may still have a code.
        machines.invite(code("three"), start);
        assert!(!machines.remove(&machine("b").id));
        assert!(machines.takes(&code("three"), start));
        assert!(machines.remove(&machine("a").id));
        assert!(!machines.takes(&code("three"), start));
    }

    #[test]
    fn names_have_only_letters_that_can_be_seen() {
        let name = "a\u{202e}b\u{200b}\u{2066}\u{2028}\u{e0041}\u{feff}\u{7}ü 机\u{e9}";
        assert_eq!(cut(name), "abü 机é");
        assert_eq!(cut(&"\u{202e}".repeat(LONGEST_NAME)), "");
    }

    #[test]
    fn known_daemons_come_again_until_they_are_removed() {
        let mut machines = Machines::default();
        machines.add(machine("a"), Reason::Password).unwrap();
        let key = machine("a").key;
        assert_eq!(
            machines.came(&key, "new\u{1b}[1m", "2"),
            Some(machine("a").id)
        );
        let seen = &machines.all()[0];
        assert_eq!(
            (&*seen.name, &*seen.last_seen, &*seen.added),
            ("new[1m", "2", "1")
        );
        assert_eq!(machines.came(&machine("b").key, "b", "2"), None);
        assert!(machines.remove(&machine("a").id));
        assert!(!machines.remove(&machine("a").id));
        assert_eq!(machines.came(&key, "a", "3"), None);
    }

    #[test]
    fn another_password_ends_everything() {
        let start = Instant::now();
        let mark = |text: &str| Some(text.to_owned());
        let mut machines = Machines::new(vec![machine("a")], mark("p"));
        machines.invite(code("c"), start);
        assert!(!machines.follow(&mark("p")));
        assert_eq!(machines.all().len(), 1);
        for next in [mark("q"), None] {
            assert!(machines.follow(&next));
            assert!(machines.all().is_empty() && !machines.takes(&code("c"), start));
            assert_eq!(*machines.mark(), next);
            machines.add(machine("a"), Reason::Password).unwrap();
            machines.invite(code("c"), start);
        }
    }

    #[test]
    fn there_is_a_limit() {
        let mut machines = Machines::default();
        for number in 0..MOST {
            machines
                .add(machine(&number.to_string()), Reason::Password)
                .unwrap();
        }
        machines.invite(code("c"), Instant::now());
        let full = machines.add(machine("x"), Reason::Code);
        assert_eq!(full, Err(Full));
        assert!(machines.takes(&code("c"), Instant::now()));
    }
}
