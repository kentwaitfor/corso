use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::arriving::{Arriving, Whole};
use crate::list::{Build, List, Number, System, Version};

const RECORD: &str = "installed.json";
const PART: &str = ".part";

/// The folder with the downloaded browser. Only one app at a time may use it.
#[derive(Debug, Clone)]
pub struct Store(PathBuf);

/// A browser that can be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: Version,
    /// What was in the download.
    pub folder: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// Of the newest list that was seen.
    newest: Number,
    installed: Option<Kept>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    version: Version,
    /// Counts the changes of the messages between the app and the browser.
    speaks: u32,
    folder: String,
}

impl Store {
    #[must_use]
    pub const fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// The one to start, if it understands this app.
    #[must_use]
    pub fn installed(&self, speaks: u32) -> Option<Installed> {
        let kept = self.record().installed?;
        let folder = self.0.join(&kept.folder);
        (kept.speaks == speaks && folder.is_dir()).then_some(Installed {
            version: kept.version,
            folder,
        })
    }

    /// What this list has that is newer than what is here. A list that is older than one seen before offers nothing,
    /// because somebody may send it again to bring back an old fault.
    ///
    /// # Errors
    ///
    /// If it cannot be written down that this list was seen.
    pub fn offered(&self, list: &List, system: System, speaks: u32) -> io::Result<Option<Build>> {
        let mut record = self.record();
        if list.number() < record.newest {
            return Ok(None);
        }
        if list.number() > record.newest {
            record.newest = list.number();
            self.write(&record)?;
        }
        let here = self.installed(speaks).map(|installed| installed.version);
        let newest = list.newest(system, speaks);
        Ok(newest.filter(|build| Some(build.version()) > here).cloned())
    }

    /// Makes room for a download.
    ///
    /// # Errors
    ///
    /// If the folder cannot be written.
    pub fn receive(&self, build: Build) -> io::Result<Arriving> {
        fs::create_dir_all(&self.0)?;
        // One that was cancelled removes its file a moment later, and that must not be the file of the next one.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = self.0.join(format!("{}-{next}{PART}", build.file()));
        Arriving::new(build, path)
    }

    /// Unpacks it. The next start of the browser takes it, and one that runs goes on with its own files.
    ///
    /// # Errors
    ///
    /// If it cannot be unpacked. Then the one before stays.
    pub fn install(&self, whole: &Whole, speaks: u32) -> io::Result<Installed> {
        let version = whole.build.version();
        let sum = whole
            .build
            .sha256
            .map(|byte| format!("{byte:02x}"))
            .concat();
        // Two builds can have the same Chromium.
        let name = format!("{version}-{}", &sum[..12]);
        let fresh = self.0.join(format!("{name}{PART}"));
        remove(&fresh)?;
        fs::create_dir_all(&fresh)?;
        let unpacked = unpack(whole.archive.path(), &fresh);
        let folder = self.0.join(&name);
        let moved = unpacked.and_then(|()| {
            remove(&folder)?;
            fs::rename(&fresh, &folder)
        });
        if let Err(why) = moved {
            remove(&fresh)?;
            return Err(why);
        }
        let installed = Some(Kept {
            version,
            speaks,
            folder: name,
        });
        self.write(&Record {
            installed,
            ..self.record()
        })?;
        Ok(Installed { version, folder })
    }

    /// Removes older browsers and what is left of downloads that did not end. Only for the start of the app, before the
    /// browser runs.
    ///
    /// # Errors
    ///
    /// If something cannot be removed.
    pub fn clean(&self) -> io::Result<()> {
        let entries = match fs::read_dir(&self.0) {
            Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        let kept = self.record().installed.map(|kept| kept.folder);
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if name != RECORD && Some(&*name.to_string_lossy()) != kept.as_deref() {
                remove(&entry.path())?;
            }
        }
        Ok(())
    }

    /// One that cannot be read is like none: the browser is offered again.
    fn record(&self) -> Record {
        let text = fs::read_to_string(self.0.join(RECORD));
        let record = text.ok().and_then(|text| serde_json::from_str(&text).ok());
        record.unwrap_or_default()
    }

    fn write(&self, record: &Record) -> io::Result<()> {
        fs::create_dir_all(&self.0)?;
        let part = self.0.join(format!("{RECORD}{PART}"));
        fs::write(&part, serde_json::to_vec(record)?)?;
        fs::rename(part, self.0.join(RECORD))
    }
}

fn remove(path: &Path) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(why) => Err(why),
    };
    match removed {
        Err(why) if why.kind() != io::ErrorKind::NotFound => Err(why),
        _ => Ok(()),
    }
}

/// With the system's own program, which every Linux and every Mac has.
fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    let mut tar = Command::new("tar");
    tar.arg("-xf").arg(archive).arg("-C").arg(into);
    let done = tar.stdin(Stdio::null()).stdout(Stdio::null()).output()?;
    if done.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&done.stderr);
    Err(io::Error::other(format!("tar says: {}", why.trim())))
}
