//! Puts the command `corso` of the package into the terminals of this computer: a link in
//! `~/.local/bin`, and a line for the shell if that folder is not in its path.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use corso_settings_view::CommandLine;
use gpui::{App, Task};

use crate::local_daemon::{aside, command};
use crate::log::write as say;

/// Where a person's own programs are.
const FOLDER: &str = ".local/bin";

#[derive(Debug, Clone)]
struct Place {
    /// The command in the package.
    command: PathBuf,
    /// The person's home folder.
    home: PathBuf,
    /// Their shell.
    shell: Option<PathBuf>,
    /// The folders that programs are looked for in.
    folders: Vec<PathBuf>,
}

/// None for an app that did not come as a package, because it has no command.
pub(crate) fn here() -> Option<Rc<dyn CommandLine>> {
    let app = std::env::current_exe().ok()?.canonicalize().ok()?;
    let folders = std::env::var_os("PATH").unwrap_or_default();
    Some(Rc::new(Place {
        command: command(&app)?,
        home: std::env::home_dir()?,
        shell: std::env::var_os("SHELL").map(Into::into),
        folders: std::env::split_paths(&folders).collect(),
    }))
}

impl Place {
    fn link(&self) -> PathBuf {
        self.home.join(FOLDER).join("corso")
    }

    /// As in Paseo, whatever is there counts, also a link to nothing.
    fn is_there(&self) -> bool {
        self.link().symlink_metadata().is_ok()
    }

    fn install(&self) -> io::Result<bool> {
        let link = self.link();
        fs::create_dir_all(self.home.join(FOLDER))?;
        if self.is_there() {
            fs::remove_file(&link)?;
        }
        symlink(&self.command, &link)?;
        if let Err(why) = self.add_to_path() {
            say(&format!("The shell was not told of {FOLDER}: {why}"));
        }
        Ok(self.is_there())
    }

    /// The line for the shell stays: it does no harm, and other programs there may need it.
    fn uninstall(&self) -> io::Result<bool> {
        let link = self.link();
        if fs::read_link(&link).is_ok_and(|to| to == self.command) {
            fs::remove_file(&link)?;
        }
        Ok(self.is_there())
    }

    /// What a shell reads as it starts, and the line for it.
    fn start_file(&self) -> Option<(PathBuf, &'static str)> {
        const LINE: &str = r#"export PATH="$HOME/.local/bin:$PATH""#;
        let shell = self.shell.as_ref()?.file_name().and_then(OsStr::to_str)?;
        let (file, line) = match shell {
            "zsh" => (".zshrc", LINE),
            "bash" if cfg!(target_os = "macos") => (".bash_profile", LINE),
            "bash" => (".bashrc", LINE),
            "fish" => (".config/fish/config.fish", "fish_add_path $HOME/.local/bin"),
            _ => return None,
        };
        Some((self.home.join(file), line))
    }

    fn add_to_path(&self) -> io::Result<()> {
        let own = self.home.join(FOLDER);
        let is_known = |folder: &PathBuf| *folder == own || folder == Path::new("~/.local/bin");
        if self.folders.iter().any(is_known) {
            return Ok(());
        }
        let Some((file, line)) = self.start_file() else {
            return Ok(());
        };
        if file.symlink_metadata().is_ok() {
            let text = fs::read(&file)?;
            if String::from_utf8_lossy(&text).contains(FOLDER) {
                return Ok(());
            }
        }
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut file = OpenOptions::new().append(true).create(true).open(file)?;
        write!(file, "\n# Added by Corso\n{line}\n")
    }

    fn work(
        &self,
        what: &'static str,
        work: impl FnOnce(&Self) -> io::Result<bool> + Send + 'static,
        cx: &App,
    ) -> Task<Result<bool, String>> {
        let place = self.clone();
        cx.spawn(async move |_| {
            let done = aside(move || work(&place).map_err(|why| why.to_string()));
            let done = done.await.flatten();
            done.inspect_err(|why| say(&format!("The command corso was not {what}: {why}")))
        })
    }
}

impl CommandLine for Place {
    fn look(&self, cx: &App) -> Task<Result<bool, String>> {
        self.work("found", |place| Ok(place.is_there()), cx)
    }

    fn install(&self, cx: &App) -> Task<Result<bool, String>> {
        self.work("installed", Self::install, cx)
    }

    fn uninstall(&self, cx: &App) -> Task<Result<bool, String>> {
        self.work("removed", Self::uninstall, cx)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::local_daemon::tests::Folder;

    /// A made-up home folder, and a package beside it.
    struct Home {
        _folder: Folder,
        place: Place,
    }

    impl Home {
        fn new(shell: &str) -> Self {
            // Tests may run side by side.
            static LAST: AtomicU32 = AtomicU32::new(0);
            let number = LAST.fetch_add(1, Ordering::Relaxed);
            let folder = Folder::new(&format!("command-{number}"));
            let command = folder.0.join("package/bin/corso");
            fs::create_dir_all(command.parent().unwrap()).unwrap();
            fs::write(&command, "").unwrap();
            let place = Place {
                command,
                home: folder.0.join("home"),
                shell: Some(Path::new("/bin").join(shell)),
                folders: vec!["/usr/bin".into()],
            };
            Self {
                _folder: folder,
                place,
            }
        }

        fn read(&self, file: &str) -> Option<String> {
            fs::read_to_string(self.place.home.join(file)).ok()
        }
    }

    #[test]
    fn the_command_comes_and_goes_and_the_shell_is_told_once() {
        let home = Home::new("zsh");
        let place = &home.place;
        assert!(!place.is_there());
        assert!(place.install().unwrap());
        assert_eq!(fs::read_link(place.link()).unwrap(), place.command);
        let told = "\n# Added by Corso\nexport PATH=\"$HOME/.local/bin:$PATH\"\n";
        assert_eq!(home.read(".zshrc").unwrap(), told);
        assert!(place.install().unwrap());
        assert!(!place.uninstall().unwrap());
        assert_eq!(home.read(".zshrc").unwrap(), told);
    }

    #[test]
    fn a_command_of_somebody_else_is_replaced_but_never_removed() {
        let home = Home::new("zsh");
        let place = &home.place;
        fs::create_dir_all(place.home.join(FOLDER)).unwrap();
        fs::write(place.link(), "theirs").unwrap();
        assert!(place.uninstall().unwrap());
        assert_eq!(fs::read_to_string(place.link()).unwrap(), "theirs");
        assert!(place.install().unwrap());
        assert_eq!(fs::read_link(place.link()).unwrap(), place.command);
        // The app moved, so the link is not its own any more.
        fs::remove_file(place.link()).unwrap();
        symlink(place.home.join("elsewhere"), place.link()).unwrap();
        assert!(place.uninstall().unwrap());
    }

    #[test]
    fn a_shell_that_knows_the_folder_keeps_its_file() {
        let mut home = Home::new("zsh");
        home.place.folders.push(home.place.home.join(FOLDER));
        home.place.install().unwrap();
        assert_eq!(home.read(".zshrc"), None);

        let home = Home::new("zsh");
        fs::create_dir_all(&home.place.home).unwrap();
        fs::write(home.place.home.join(".zshrc"), "path+=~/.local/bin").unwrap();
        home.place.install().unwrap();
        assert_eq!(home.read(".zshrc").unwrap(), "path+=~/.local/bin");
    }

    #[test]
    fn each_shell_has_a_file_of_its_own() {
        let bash = if cfg!(target_os = "macos") {
            ".bash_profile"
        } else {
            ".bashrc"
        };
        let export = "export PATH=";
        let fish = "fish_add_path $HOME/.local/bin";
        for (shell, file, line) in [
            ("bash", bash, export),
            ("fish", ".config/fish/config.fish", fish),
        ] {
            let home = Home::new(shell);
            home.place.install().unwrap();
            assert!(home.read(file).unwrap().contains(line));
        }
        let home = Home::new("tcsh");
        assert!(home.place.install().unwrap());
        assert_eq!(fs::read_dir(&home.place.home).unwrap().count(), 1);
    }
}
