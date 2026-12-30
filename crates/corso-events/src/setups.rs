//! How far the setup of a worktree came.

use std::sync::Arc;

use corso_core::workspaces::setup::Setup;

/// A setup as clients hear about it.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupProgress {
    pub workspace: String,
    /// Later news have a higher number.
    pub number: u64,
    pub setup: Arc<Setup>,
}
