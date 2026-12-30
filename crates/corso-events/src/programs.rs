//! How far the update of a provider's program came.

use corso_core::program_updates::{Operation, Piece};

/// What clients hear that follow the updates of a provider.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramUpdateProgress {
    pub provider: String,
    /// Later news have a higher number.
    pub number: u64,
    pub what: Told,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// It started, wrote something or ended.
    Came {
        operation: Operation,
        wrote: Option<Piece>,
    },
    /// The failed update with this id is forgotten.
    Cleared(String),
}
