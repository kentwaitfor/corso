//! The program of a provider that a plugin brings.

use std::collections::BTreeMap;
use std::path::PathBuf;

use corso_providers::installed;
use corso_system::launch::{Launch, can_run, environment};

use super::wire::{MaybeProgram, Program};

/// How the program of a provider starts, with the user's settings.
#[derive(Debug, Clone)]
pub(crate) struct Start {
    launch: Launch,
}

impl Start {
    /// `usual` is the command of the plugin, and `chosen` the user's. `None` if the provider has no program.
    pub fn new(
        usual: Option<&[String]>,
        chosen: Option<Vec<String>>,
        environment: BTreeMap<String, String>,
    ) -> Option<Self> {
        let (program, arguments) = usual?.split_first()?;
        let mut launch = Launch::new(program, chosen, environment);
        if !launch.is_chosen {
            launch.arguments = arguments.into();
        }
        launch.finds_in_own_path = true;
        Some(Self { launch })
    }

    pub fn launch(&self) -> &Launch {
        &self.launch
    }

    /// As it was given.
    pub fn name(&self) -> &str {
        self.launch.name()
    }

    /// The program's whole path. Installers often put it in a folder that the daemon does not know of.
    pub fn find(&self) -> Option<PathBuf> {
        self.launch.find().or_else(|| self.find_of_user())
    }

    fn find_of_user(&self) -> Option<PathBuf> {
        let launch = &self.launch;
        if launch.is_chosen || launch.setting("PATH").is_some() || launch.program.contains('/') {
            return None;
        }
        let own = launch.variable("XDG_BIN_HOME").map(PathBuf::from);
        let home = launch.variable("HOME").map(PathBuf::from);
        let folders = [own, home.map(|home| home.join(".local/bin"))];
        let folders = folders.into_iter().flatten();
        let folders = folders.filter(|folder| !folder.as_os_str().is_empty());
        let mut programs = folders.map(|folder| folder.join(&launch.program));
        programs.find(can_run)
    }

    /// Whether the program that is there starts.
    pub async fn runs(&self) -> bool {
        // A whole path that is there counts as it is.
        self.launch.find().is_none() || installed::is_there(&self.launch).await
    }

    /// The program with everything it needs, also if it is not there.
    pub fn program(&self) -> MaybeProgram {
        let found = self.find();
        let resolved = found.is_some();
        let command = match found {
            Some(path) => path.display().to_string(),
            None => self.launch.program.clone(),
        };
        let text = |text: std::ffi::OsString| text.to_string_lossy().into_owned();
        let all = environment().into_iter();
        let mut env: BTreeMap<_, _> = all.map(|(name, value)| (text(name), text(value))).collect();
        env.extend(self.launch.environment.clone());
        MaybeProgram {
            program: Program {
                command,
                args: self.launch.arguments.clone(),
                env,
            },
            resolved,
        }
    }
}

#[cfg(test)]
mod tests {
    use corso_system::files::TestFolder;

    use super::*;

    #[test]
    fn a_program_can_be_where_the_user_installs_programs() {
        let folder = TestFolder::new();
        std::fs::create_dir_all(folder.0.join(".local/bin")).unwrap();
        let path = folder.program(".local/bin/corso-test-program", "exit 0\n");
        let home = folder.0.display().to_string();
        let start = |chosen: Option<&str>, more: Option<(&str, &str)>| {
            let mut environment = BTreeMap::from([("HOME".to_owned(), home.clone())]);
            environment.extend(more.map(|(name, value)| (name.into(), value.into())));
            let usual = ["corso-test-program".to_owned(), "serve".to_owned()];
            let chosen = chosen.map(|chosen| vec![chosen.to_owned()]);
            Start::new(Some(&usual), chosen, environment)
                .unwrap()
                .program()
        };
        let found = start(None, None);
        assert!(found.resolved);
        assert_eq!(found.program.command, path.display().to_string());
        assert_eq!(found.program.args, ["serve"]);
        assert_eq!(found.program.env["HOME"], home);

        for (chosen, more) in [
            (Some("corso-test-program"), None),
            (None, Some(("PATH", "/"))),
        ] {
            let found = start(chosen, more);
            assert!(!found.resolved);
            assert_eq!(found.program.command, "corso-test-program");
        }
        // The user's PATH for a provider counts for finding its program, too.
        let own = folder.0.join(".local/bin").display().to_string();
        assert!(start(None, Some(("PATH", &own))).resolved);
    }
}
