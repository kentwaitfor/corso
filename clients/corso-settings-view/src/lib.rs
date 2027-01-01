//! Draws the settings, as Paseo's app does: a list of pages, and beside it the open one. In a narrow
//! window it is one or the other.
//!
//! [`Choices`] holds what a person chose and keeps it. [`SettingsScreen`] fills the window of a
//! [`corso_ui::shell::Shell`].

mod about;
mod add_model;
mod appearance;
mod chat;
mod choices;
mod confirm;
mod daemon;
mod general;
mod heading;
mod host;
mod host_look;
mod host_sheet;
mod hosts;
mod instructions_sheet;
mod integrations;
mod list;
mod local_daemon;
mod local_sheets;
pub mod names;
mod notifications;
mod page;
mod preview;
mod profile_sheet;
mod program;
mod project_edit;
mod project_form;
mod projects;
mod prompt_sheet;
mod provider_sheet;
mod providers;
mod resume_sheet;
mod screen;
mod script_form;
mod select;
mod shortcuts;
mod sidebar;
mod skills;
mod terminals;
mod theme_tile;
mod tools;
mod typed;
mod workspaces;

pub use choices::Choices;
pub use general::SetupAgain;
pub use host::{Host, Reach, Updates};
pub use host_look::{badge_of, icon_of, ink_of};
pub use hosts::{Known, Problem, Speed, Way};
pub use integrations::{CommandLine, command_row, turn_command};
pub use local_daemon::{Found, LocalDaemon, LocalHost, Log, NoStart, Process, Stage};
pub use notifications::Notices;
pub use page::{AppPage, HostPage, Page};
pub use projects::{HearRemoving, Project, ProjectStore, Projects, Removing};
pub use screen::{HostChange, Leave, SettingsScreen};
pub use skills::SkillsForSetup;
pub use theme_tile::{choose_theme, theme_tiles};
pub use tools::{Hear, HostStore, Tell};
