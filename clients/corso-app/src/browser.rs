//! The program with Chromium, which shows web pages in tabs.

use std::env;
use std::io;
use std::path::{Path, PathBuf};

use corso_browser::{ProfileSlug, Profiles};
use corso_browser_program::{NAME, Program};
use corso_ui::storage::storage;
use gpui::App;

use crate::say;
use crate::storage::folder;
use crate::tunnels::gates::Opener;

/// Where it is, unless it is with the app.
const CHOSEN: &str = "PASEO_BROWSER_HOST";
const FOLDER: &str = "browser";

/// Offers web pages, unless there is no place for what they keep. If the program is missing, their
/// tabs say so.
pub(crate) fn offer(cx: &mut App) {
    let Some(data) = folder().map(|folder| folder.join(FOLDER)) else {
        return;
    };
    clean(&data, cx);
    let start = move || {
        let (engine, told) = Program::start(&place()?, &data)?;
        Ok((Box::new(engine) as _, told))
    };
    corso_screens::call_computer(
        rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .as_ref(),
        cx,
    );
    corso_screens::browse_with(Box::new(start), Some(Box::new(Opener)), cx);
}

/// Nothing stays of profiles that are gone. Those that cannot be read may still be there.
fn clean(data: &Path, cx: &App) {
    let profiles = Profiles::read(storage(cx).read(Profiles::NAME).as_deref());
    if !profiles.is_readable() {
        return;
    }
    let is_there = |slug: &str| {
        let slug = ProfileSlug::read(slug);
        // What no profile can be called is something else.
        slug.is_none_or(|slug| profiles.get(&slug).is_some())
    };
    if let Err(error) = corso_browser_program::clean(data, is_there) {
        say(&format!("Something is left of a browser profile: {error}"));
    }
}

fn place() -> io::Result<PathBuf> {
    let chosen = env::var_os(CHOSEN).filter(|path| !path.is_empty());
    if let Some(chosen) = chosen {
        return Ok(chosen.into());
    }
    let own = env::current_exe()?;
    // On a Mac both are app bundles, and this is where one has the programs of its own.
    if cfg!(target_os = "macos") {
        let place = format!("../Frameworks/{NAME}.app/Contents/MacOS/{NAME}");
        return Ok(own.with_file_name(place));
    }
    Ok(own.with_file_name(FOLDER).join(NAME))
}
