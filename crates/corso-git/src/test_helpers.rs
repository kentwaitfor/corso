//! What tests of this and other crates share.

use std::path::Path;

use crate::git;

/// Paseo made no worktrees.
pub fn none() -> &'static Path {
    Path::new("/none")
}

/// Runs commands that change a repository. Their words are divided by single spaces.
pub async fn commands(folder: &str, commands: &[&str]) {
    for command in commands {
        let person = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
        let args: Vec<&str> = person.into_iter().chain(command.split(' ')).collect();
        assert!(git(folder, &args).await.is_some(), "git {command}");
    }
}
