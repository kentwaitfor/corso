//! An agent as it is at one moment.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use corso_core::agents::Agent;

/// Everybody who reads an agent shares it, because there can be thousands and each is large. Whoever changes one gets
/// a copy first if others still read it, so what they have stays as it was.
#[derive(Debug, Clone)]
pub struct Snapshot {
    agent: Arc<Agent>,
    version: Version,
}

/// Every change of an agent gives it a higher one, so of two snapshots of the same agent this tells the newer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64);

impl Version {
    fn next() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed))
    }
}

impl Snapshot {
    pub fn version(&self) -> Version {
        self.version
    }
}

/// What the agent is like counts, and not when it became so.
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.agent == other.agent
    }
}

impl From<Agent> for Snapshot {
    fn from(agent: Agent) -> Self {
        Self {
            agent: Arc::new(agent),
            version: Version::next(),
        }
    }
}

impl From<Snapshot> for Agent {
    fn from(snapshot: Snapshot) -> Self {
        Arc::unwrap_or_clone(snapshot.agent)
    }
}

impl Deref for Snapshot {
    type Target = Agent;

    fn deref(&self) -> &Agent {
        &self.agent
    }
}

impl DerefMut for Snapshot {
    fn deref_mut(&mut self) -> &mut Agent {
        self.version = Version::next();
        Arc::make_mut(&mut self.agent)
    }
}
