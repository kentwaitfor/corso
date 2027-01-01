//! Lets the user choose files of the own device, in a window of the system or of the browser.

use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, Global, PathPromptOptions, Task};

/// What the user is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Not every system can offer only these, so there may be others among the chosen ones.
    Pictures,
    Files,
}

type Read = Box<dyn FnOnce(&App) -> Task<io::Result<Vec<u8>>>>;

/// A file that is only read when somebody needs what is in it.
pub struct ChosenFile {
    pub name: String,
    /// The media type, if the device tells one.
    pub mime: Option<String>,
    read: Read,
}

impl ChosenFile {
    pub fn new(
        name: String,
        mime: Option<String>,
        read: impl FnOnce(&App) -> Task<io::Result<Vec<u8>>> + 'static,
    ) -> Self {
        Self {
            name,
            mime,
            read: Box::new(read),
        }
    }

    pub fn at(path: PathBuf) -> Self {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = name.to_string_lossy().into_owned();
        Self::new(name, None, move |cx| read(path, cx))
    }

    /// Its bytes.
    pub fn read(self, cx: &App) -> Task<io::Result<Vec<u8>>> {
        (self.read)(cx)
    }
}

fn read(path: impl AsRef<Path> + Send + 'static, cx: &App) -> Task<io::Result<Vec<u8>>> {
    cx.background_executor()
        .spawn(async move { std::fs::read(path) })
}

/// There is no way to choose files here, or it does not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotOffered;

/// None if the user chose none.
pub type Chosen = Result<Option<Vec<ChosenFile>>, NotOffered>;

/// Opens the window in which files are chosen. More than one can be chosen.
pub trait FileChooser {
    fn choose(&self, kind: Kind, cx: &App) -> Task<Chosen>;
}

/// The dialog that GPUI opens on desktops.
struct SystemDialog;

impl FileChooser for SystemDialog {
    /// It can't offer pictures only.
    fn choose(&self, _: Kind, cx: &App) -> Task<Chosen> {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.foreground_executor().spawn(async move {
            match paths.await {
                Ok(Ok(paths)) => Ok(paths.map(|paths| {
                    let files = paths.into_iter().map(ChosenFile::at);
                    files.collect()
                })),
                Ok(Err(_)) => Err(NotOffered),
                // The app is closing.
                Err(_) => Ok(None),
            }
        })
    }
}

struct Own(Rc<dyn FileChooser>);

impl Global for Own {}

/// Uses this one instead of the dialog that GPUI opens.
pub fn use_chooser(chooser: impl FileChooser + 'static, cx: &mut App) {
    cx.set_global(Own(Rc::new(chooser)));
}

/// Lets the user choose. A browser only allows it while it tells of a click or a key.
pub fn choose(kind: Kind, cx: &App) -> Task<Chosen> {
    match cx.try_global::<Own>() {
        Some(own) => own.0.choose(kind, cx),
        None => SystemDialog.choose(kind, cx),
    }
}
