//! The names of what this crate draws. Paseo has only the first one.

use corso_setup::Step;
use corso_ui::names::Name;

pub const SETUP: Name = Name::new("onboarding-modal");

pub const SKIP: Name = Name::new("onboarding-skip");
pub const BACK: Name = Name::new("onboarding-back");
pub const CONTINUE: Name = Name::new("onboarding-continue");

pub const TITLE: Name = Name::new("onboarding-title");
pub const DESCRIPTION: Name = Name::new("onboarding-description");
pub const PANE: Name = Name::new("onboarding-pane");

pub const ADD_PROJECT: Name = Name::new("onboarding-add-project");
/// The switch of a folder that is offered as a project.
pub fn suggestion(root: &str) -> Name {
    Name::of("project-suggestion", root)
}

pub const SUGGESTIONS: Name = Name::new("project-suggestions");
pub const NO_SUGGESTIONS: Name = Name::new("project-suggestions-empty");
/// In place of the suggestions that may still come.
pub const READING: Name = Name::new("project-suggestions-skeleton");
pub const TOOLS: Name = Name::new("onboarding-enable-tools");
/// Not in Paseo.
pub const COMMAND_LINE: Name = Name::new("onboarding-command-line");

/// A step in the list.
pub const fn step(step: Step) -> Name {
    Name::new(match step {
        Step::Appearance => "onboarding-step-appearance",
        Step::Providers => "onboarding-step-providers",
        Step::Projects => "onboarding-step-projects",
        Step::Orchestration => "onboarding-step-orchestration",
        Step::Phone => "onboarding-step-phone",
    })
}
