//! Plugins that run in processes of their own. A plugin talks to the daemon over a private pipe, in Paseo's messages.
//! Those in TypeScript run in Node, on Paseo's own code.

pub mod compiler;
mod hook_rules;
mod listeners;
pub mod log_tails;
pub mod messages;
pub mod node;
pub mod notifications;
pub mod parcels;
pub mod process;
pub mod providers;
pub mod running;
pub mod service;
pub mod sessions;
pub mod source;
pub mod sources;
pub mod subscriptions;
pub mod timeline;
pub mod tunnels;
pub mod worktrees;
