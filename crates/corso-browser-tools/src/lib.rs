//! Agents can use the web pages that an app shows. The daemon has no browser of its own: it finds the
//! app that has the page, passes the command on, and waits for the answer.

mod answers;
mod broker;
mod commands;
mod said;

pub use answers::{Answer, Code, Done, Fault, OwnCode, Target};
pub use broker::{Broker, Browser, Caller, Registration, Task};
pub use commands::{CommandName, Unreadable, known, read};
pub use said::{Told, hosts, no_workspace, tell};
