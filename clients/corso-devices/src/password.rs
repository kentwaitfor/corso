//! The form that sets, changes and removes the password of a daemon.

use std::fmt;

const LEAST: usize = 8;
/// In bytes, because the daemon hashes no more.
const MOST: usize = 72;

/// What somebody wrote into a field for a password. It never shows in logs.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Typed(String);

impl Typed {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Typed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Typed(hidden)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Set,
    Change,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Current,
    New,
    Again,
}

/// What is wrong with a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    NoCurrent,
    WrongCurrent,
    TooShort,
    TooLong,
    NotTheSame,
    /// The daemon does not take it.
    Refused,
}

impl Problem {
    pub const fn text(self) -> &'static str {
        match self {
            Self::NoCurrent => "Enter the current password.",
            Self::WrongCurrent => "Current password is incorrect.",
            Self::TooShort => "Use at least 8 characters.",
            Self::TooLong | Self::Refused => "Password must be 72 bytes or fewer.",
            Self::NotTheSame => "Passwords do not match.",
        }
    }
}

/// What to ask the daemon for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// `None` to have no password any more.
    pub password: Option<Typed>,
    /// Only where the daemon wants to know it.
    pub current: Option<Typed>,
}

/// Why the daemon did not do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub code: Option<String>,
    /// Fit to show the user.
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct PasswordForm {
    step: Step,
    is_local: bool,
    typed: [Typed; 3],
    problems: [Option<Problem>; 3],
    is_asking: bool,
    failure: Option<String>,
}

impl PasswordForm {
    /// `is_set` tells that there is a password to change. The daemon asks a `is_local` app for none.
    pub fn new(is_set: bool, is_local: bool) -> Self {
        Self {
            step: if is_set { Step::Change } else { Step::Set },
            is_local,
            typed: Default::default(),
            problems: [None; 3],
            is_asking: false,
            failure: None,
        }
    }

    pub const fn step(&self) -> Step {
        self.step
    }

    pub const fn is_local(&self) -> bool {
        self.is_local
    }

    /// The daemon was asked, and did not answer yet.
    pub const fn is_asking(&self) -> bool {
        self.is_asking
    }

    pub const fn typed(&self, field: Field) -> &Typed {
        &self.typed[field as usize]
    }

    pub const fn problem(&self, field: Field) -> Option<Problem> {
        self.problems[field as usize]
    }

    /// What went wrong that no field is to blame for.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// The fields to fill in now, from the top.
    pub fn fields(&self) -> &'static [Field] {
        match (self.step, self.is_local) {
            (Step::Set, _) | (Step::Change, true) => &[Field::New, Field::Again],
            (Step::Change, false) => &[Field::Current, Field::New, Field::Again],
            (Step::Remove, false) => &[Field::Current],
            (Step::Remove, true) => &[],
        }
    }

    pub fn write(&mut self, field: Field, text: Typed) {
        self.typed[field as usize] = text;
        self.problems[field as usize] = None;
        if field == Field::New {
            self.problems[Field::Again as usize] = None;
        }
        self.failure = None;
    }

    /// Goes on to remove the password in place of changing it.
    pub fn go_to_remove(&mut self) {
        self.go(Step::Change, Step::Remove);
    }

    pub fn back_to_change(&mut self) {
        self.go(Step::Remove, Step::Change);
    }

    fn go(&mut self, from: Step, to: Step) {
        if self.step == from && !self.is_asking {
            self.step = to;
            self.problems = [None; 3];
            self.failure = None;
        }
    }

    /// What to ask the daemon for, if every field is right.
    pub fn submit(&mut self) -> Option<Asked> {
        if self.is_asking {
            return None;
        }
        let needs_current = self.fields().contains(&Field::Current);
        let current = self.typed(Field::Current).clone();
        let new = self.typed(Field::New).clone();
        let mut problems = [None; 3];
        if needs_current && current.0.is_empty() {
            problems[Field::Current as usize] = Some(Problem::NoCurrent);
        }
        if self.step != Step::Remove {
            // As JavaScript counts.
            if new.0.encode_utf16().count() < LEAST {
                problems[Field::New as usize] = Some(Problem::TooShort);
            } else if new.0.len() > MOST {
                problems[Field::New as usize] = Some(Problem::TooLong);
            } else if *self.typed(Field::Again) != new {
                problems[Field::Again as usize] = Some(Problem::NotTheSame);
            }
        }
        self.problems = problems;
        self.failure = None;
        self.is_asking = problems == [None; 3];
        self.is_asking.then(|| Asked {
            password: (self.step != Step::Remove).then_some(new),
            current: needs_current.then_some(current),
        })
    }

    pub fn succeed(&mut self) {
        self.is_asking = false;
        self.problems = [None; 3];
        self.failure = None;
    }

    /// What was typed stays, so that nobody has to do it again.
    pub fn fail(&mut self, failed: Failed) {
        self.succeed();
        let (field, problem) = match failed.code.as_deref() {
            Some("incorrect_password") => (Field::Current, Problem::WrongCurrent),
            Some("current_password_required") => (Field::Current, Problem::NoCurrent),
            Some("invalid_password") => (Field::New, Problem::Refused),
            _ => {
                self.failure = Some(failed.message);
                return;
            }
        };
        self.problems[field as usize] = Some(problem);
    }
}

/// What to say once it is done. The daemon ends the connections of `others`.
pub fn done(step: Step, others: u64) -> String {
    let what = match step {
        Step::Remove => return "Password removed.".into(),
        Step::Set => "Password set.",
        Step::Change => "Password updated.",
    };
    match others {
        0 => what.into(),
        1 => format!("{what} Disconnected 1 other device."),
        others => format!("{what} Disconnected {others} other devices."),
    }
}
