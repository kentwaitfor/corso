//! The devices that are connected to a daemon, and how another one gets there.
//!
//! [`Connected`] says in Paseo's words what a device is. [`Rights`] and [`Access`] tell what a device
//! may do, [`PasswordForm`] sets the password of the daemon, [`Squares`] is the code that a phone
//! scans, and [`identity`] is how this app presents itself in the list of others.

mod access;
mod connected;
pub mod identity;
mod password;
mod squares;

pub use access::{Access, PasswordState, Rights};
pub use connected::{Connected, since};
pub use password::{Asked, Failed, Field, PasswordForm, Problem, Step, Typed, done};
pub use squares::Squares;
