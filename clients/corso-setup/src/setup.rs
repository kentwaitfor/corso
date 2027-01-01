//! When the setup opens, and its steps.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Appearance,
    Providers,
    Projects,
    Orchestration,
    Phone,
}

/// Which steps there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Steps {
    All,
    /// The app is on a phone itself, where pairing one makes no sense.
    WithoutPhone,
}

impl Steps {
    pub const fn list(self) -> &'static [Step] {
        const ALL: [Step; 5] = [
            Step::Appearance,
            Step::Providers,
            Step::Projects,
            Step::Orchestration,
            Step::Phone,
        ];
        match self {
            Self::All => &ALL,
            Self::WithoutPhone => ALL.split_at(4).0,
        }
    }
}

/// What is known of the daemon that the setup is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Host {
    pub is_connected: bool,
    /// `None` until it told of them.
    pub has_projects: Option<bool>,
}

/// One stay on a step. It ends with every move, and when the setup closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Visit(u32);

/// Where the user is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open {
    steps: Steps,
    at: usize,
    visit: Visit,
}

impl Open {
    pub const fn step(self) -> Step {
        self.steps.list()[self.at]
    }

    pub const fn steps(self) -> &'static [Step] {
        self.steps.list()
    }

    /// The first one is 0.
    pub const fn index(self) -> usize {
        self.at
    }

    pub const fn visit(self) -> Visit {
        self.visit
    }

    pub const fn is_first(self) -> bool {
        self.at == 0
    }

    pub const fn is_last(self) -> bool {
        self.at + 1 == self.steps.list().len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Until enough is known of the daemon.
    Deciding,
    Hidden,
    Open(Open),
}

/// The setup of this start of the app.
#[derive(Debug, Clone)]
pub struct Setup {
    state: State,
    visits: u32,
}

impl Setup {
    /// `was_completed` tells whether the user was done with it at an earlier start.
    pub const fn new(was_completed: bool) -> Self {
        Self {
            state: if was_completed {
                State::Hidden
            } else {
                State::Deciding
            },
            visits: 0,
        }
    }

    pub const fn state(&self) -> State {
        self.state
    }

    /// It decides once. A daemon that later loses its projects does not open it, and one that gets
    /// its first one does not close it.
    pub fn look_at(&mut self, host: Host, steps: Steps) {
        if self.state != State::Deciding || !host.is_connected {
            return;
        }
        match host.has_projects {
            None => {}
            Some(true) => self.state = State::Hidden,
            Some(false) => self.go(steps, 0),
        }
    }

    /// Opens it at its first step, also for somebody who was done with it.
    pub const fn reopen(&mut self, steps: Steps) {
        self.go(steps, 0);
    }

    /// Goes on from the visit that the caller saw, and completes the setup after the last step.
    /// Nothing happens once that visit ended: something that takes long must not move a step that
    /// the user came to in between.
    pub fn next(&mut self, seen: Visit) {
        match self.state {
            State::Open(open) if open.visit == seen => {
                if open.is_last() {
                    self.complete();
                } else {
                    self.go(open.steps, open.at + 1);
                }
            }
            State::Deciding | State::Hidden | State::Open(_) => {}
        }
    }

    pub fn back(&mut self) {
        if let State::Open(open) = self.state
            && !open.is_first()
        {
            self.go(open.steps, open.at - 1);
        }
    }

    pub fn go_to(&mut self, step: Step) {
        let State::Open(open) = self.state else {
            return;
        };
        let place = open.steps().iter().position(|own| *own == step);
        if let Some(place) = place.filter(|place| *place != open.at) {
            self.go(open.steps, place);
        }
    }

    /// The user is done with it, whether the end was reached or not. Whoever calls it keeps a
    /// [`Record`](crate::Record).
    pub const fn complete(&mut self) {
        self.state = State::Hidden;
    }

    const fn go(&mut self, steps: Steps, at: usize) {
        self.visits += 1;
        self.state = State::Open(Open {
            steps,
            at,
            visit: Visit(self.visits),
        });
    }
}
