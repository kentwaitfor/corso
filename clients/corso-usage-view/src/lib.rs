//! Draws how much of their plans the accounts of a host have used.
//!
//! [`Usage`] knows the reports of all hosts and asks for them through [`Hosts`]. The
//! [`UsageDialog`], the [`UsagePage`] of the settings and the [`UsageRow`] of the sidebar show them.
//! [`AgentUsage`] is about the account of one agent.

mod agent;
mod card;
mod dialog;
mod drawing;
mod known;
pub mod names;
mod options;
mod page;
mod row;
mod surface;

pub use agent::AgentUsage;
pub use dialog::UsageDialog;
pub use known::{Account, Hosts, KnownHost, Setting, Told, Usage, UsageEvent};
pub use page::UsagePage;
pub use row::{Lines, UsageRow, UsageRowEvent};
