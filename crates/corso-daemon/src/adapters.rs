//! What the daemon needs from the machine it runs on.

pub mod acp;
pub mod agent_hooks;
pub mod antigravity;
pub mod catalog_file;
pub mod claude;
pub mod codex;
pub mod configured;
pub mod equipped;
pub mod folder;
pub mod git;
pub mod gitea;
pub mod github;
pub mod gitlab;
pub mod host_lines;
pub mod host_program;
pub mod icons;
mod installed;
mod journal;
pub mod listening;
pub mod log_file;
pub mod log_lines;
pub mod mock;
pub mod omp;
pub mod opencode;
mod patience;
pub mod phones;
mod pictures;
pub mod program;
pub mod project_files;
pub mod registry;
pub mod relay_socket;
mod releases;
mod shapes;
pub mod skills;
pub mod ssh;
pub mod storage;
pub mod suggest;
mod updater;
pub mod uploads;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "following Git and files needs it next")
)]
pub mod watching;
