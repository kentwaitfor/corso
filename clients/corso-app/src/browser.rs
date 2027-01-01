//! The program with Chromium, which shows web pages in tabs.

mod downloads;

use std::env;
use std::io;
use std::path::{Path, PathBuf};

use corso_browser::{ProfileSlug, Profiles};
use corso_browser_download::Store;
use corso_browser_link::SPEAKS;
use corso_browser_program::{NAME, Program};
use corso_ui::storage::storage;
use gpui::App;

use self::downloads::Downloads;
use crate::say;
use crate::storage::folder;
use crate::tunnels::gates::Opener;

/// Where it is, unless it is with the app.
const CHOSEN: &str = "PASEO_BROWSER_HOST";
const FOLDER: &str = "browser";
/// The downloaded ones. What pages keep is in the other folder, and stays when a newer one comes.
const DOWNLOADS: &str = "browser-program";

/// Offers web pages, unless there is no place for what they keep. If the program is missing, their
/// tabs say so.
pub(crate) fn offer(cx: &mut App) {
    let Some(own) = folder() else {
        return;
    };
    let (data, store) = (own.join(FOLDER), Store::new(own.join(DOWNLOADS)));
    clean(&data, cx);
    // No browser runs yet, so none of its files is in use.
    if let Err(error) = store.clean() {
        say(&format!("Something is left of an older browser: {error}"));
    }
    let downloads = given().is_none().then(|| Downloads::ours(store.clone()));
    let start = move || {
        let (engine, told) = Program::start(&place(&store)?, &data)?;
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
    if let Some(downloads) = downloads.flatten() {
        corso_screens::supply_browser(Box::new(downloads), cx);
    }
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

/// The one that somebody chose, or that came with the app. Nobody has to download another one then.
fn given() -> Option<PathBuf> {
    let chosen = env::var_os(CHOSEN).filter(|path| !path.is_empty());
    if let Some(chosen) = chosen {
        return Some(chosen.into());
    }
    let own = env::current_exe().ok()?;
    // On a Mac both are app bundles, and this is where one has the programs of its own.
    let beside = match cfg!(target_os = "macos") {
        true => "../Frameworks",
        false => FOLDER,
    };
    Some(program_in(&own.with_file_name(beside))).filter(|program| program.is_file())
}

/// As `browser/build.mjs` puts it there.
fn program_in(folder: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        return folder.join(format!("{NAME}.app/Contents/MacOS/{NAME}"));
    }
    folder.join(NAME)
}

fn place(store: &Store) -> io::Result<PathBuf> {
    let installed = || store.installed(SPEAKS).map(|own| program_in(&own.folder));
    given()
        .or_else(installed)
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}
