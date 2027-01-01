//! The browser tabs of the clients, as Paseo has them.
//!
//! The pages themselves are in a program with Chromium. This decides what it is asked, and what its answers mean for a
//! tab. It starts nothing and draws nothing: [`Engine`] is the program, and whoever draws a tab gives its answers here.

mod address;
mod agents;
mod browser;
mod browsers;
mod documents;
mod engine;
mod hosts;
mod icons;
mod keys;
mod menu;
mod pages;
mod picking;
mod profiles;
mod viewport;
mod windows;
mod wish;

pub use address::{Address, Refused};
pub use agents::elements::{Focused, SeenElement, SeenElements, Snapshot, Spot, Used, snapshot};
pub use agents::evaluating::{Evaluated, Function, NotEvaluated};
pub use agents::input::{self, Click, HeldKeys, MouseButton};
pub use agents::logs::{self, Console, Loaded, Logged};
pub use agents::{
    AgentAddress, AgentTab, AgentWindow, Dialog, DialogKind, Dialogs, Failure, FailureKind, SeenTab,
};
pub use browser::{Browser, BrowserId, Routing};
pub use browsers::Browsers;
pub use engine::{Engine, Picture, Pictures, Told};
pub use hosts::{Blocked, Gate, GateState, HostName, Link, Route, Way};
pub use icons::Icons;
pub use keys::{PageKey, edit_of, pastes};
pub use menu::{Does, Line};
pub use pages::{Drawing, Heard, Pages, Running, Trouble};
pub use picking::{CANCEL, Chosen, MadeBy, Mark, Marks, PICK, Purpose, Selection, UNMARK};
pub use profiles::{Profile, ProfileColor, ProfileName, ProfileProblem, ProfileSlug, Profiles};
pub use viewport::{DEVICES, Device, DeviceKind, Viewport};
pub use wish::{UnusedKey, Wish};
