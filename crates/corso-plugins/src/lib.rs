//! Plugins that run in processes of their own. A plugin talks to the daemon over a private pipe, in Paseo's messages.
//! Those in TypeScript run in Node, on Paseo's own code.

pub mod messages;
pub mod node;
pub mod parcels;
pub mod process;
pub mod running;
pub mod sessions;
