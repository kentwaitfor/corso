//! What is new about the labels of workspaces.

use corso_core::workspaces::labels::Change;

/// A change of a label, for clients that keep a copy.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelChange {
    pub count: String,
    pub seq: u64,
    pub change: Change,
}
