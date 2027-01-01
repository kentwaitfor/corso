//! The network tunnel. The browser in Paseo's desktop app opens connections through it as if it ran on the daemon's
//! computer, so that it reaches what only that computer reaches. Many connections go over one WebSocket.
//!
//! A client first asks for a [ticket](Tickets) over its usual connection. Then it opens another one, shows the ticket
//! there, and speaks [frames](Frame) from then on.

mod channel;
mod connection;
mod destination;
mod frames;
mod tickets;

pub use channel::{Close, End, Limits, serve};
pub use frames::{Frame, Malformed, Reason, StreamId, Told};
pub use tickets::{Issued, Tickets};
