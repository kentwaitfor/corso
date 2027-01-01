//! What goes with a message: files that the user chooses on this device. Pictures wait in the box,
//! and all others go to the daemon at once.

use std::io;
use std::path::PathBuf;

use corso_attachments::{Item, picture_type_of};
use corso_client::upload::File;
use corso_composer_view::{MessageBox, Wanted};
use corso_ui::device::PhoneApp;
use corso_ui::drop_zone::DropZone;
use corso_ui::file_chooser::{ChosenFile, Kind, choose};
use corso_ui::toast::{self, Toast};
use corso_workspaces::HostId;
use gpui::{App, AsyncApp, Context, Entity, IntoElement, Window};

use crate::screens::Screens;

const FAILED_TO_SELECT: &str = "Failed to select image";
const FAILED_TO_PASTE: &str = "Failed to paste image";
const UNKNOWN_TYPE: &str = "application/octet-stream";

fn picture_type(file: &ChosenFile) -> Option<&'static str> {
    picture_type_of(file.mime.as_deref(), &file.name)
}

async fn read_pictures(files: Vec<ChosenFile>, cx: &AsyncApp) -> io::Result<Vec<Item>> {
    let mut pictures = Vec::with_capacity(files.len());
    for file in files {
        let mime = picture_type(&file).ok_or(io::ErrorKind::InvalidData)?;
        let name = file.name.clone();
        let bytes = cx.update(|cx| file.read(cx)).await?;
        pictures.push(Item::picture(name, mime, bytes));
    }
    Ok(pictures)
}

async fn read_files(chosen: Vec<ChosenFile>, cx: &AsyncApp) -> io::Result<Vec<File>> {
    let mut files = Vec::with_capacity(chosen.len());
    for file in chosen {
        files.push(read_file(file, cx).await?);
    }
    Ok(files)
}

pub(crate) async fn read_file(file: ChosenFile, cx: &AsyncApp) -> io::Result<File> {
    let own = file.mime.clone().filter(|mime| !mime.is_empty());
    let mime = own.unwrap_or_else(|| picture_type(&file).unwrap_or(UNKNOWN_TYPE).into());
    let name = file.name.clone();
    let bytes = cx.update(|cx| file.read(cx)).await?.into();
    Ok(File { name, mime, bytes })
}

fn at(paths: Vec<PathBuf>) -> Vec<ChosenFile> {
    paths.into_iter().map(ChosenFile::at).collect()
}

/// Says why it doesn't take a file. As in Paseo, only a phone says that a picture could not be chosen.
fn refuse(why: &'static str, cx: &mut App) {
    if why != FAILED_TO_SELECT || PhoneApp::is_here(cx) {
        toast::show(Toast::error(why), cx);
    }
}

impl Screens {
    /// Lets the user choose files, which then go with the message in this box.
    pub(crate) fn choose_attachments(
        host: Option<HostId>,
        own: Entity<MessageBox>,
        wanted: Wanted,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let kind = match wanted {
            Wanted::Files => Kind::Files,
            _ => Kind::Pictures,
        };
        let chosen = choose(kind, cx);
        cx.spawn_in(window, async move |screens, cx| {
            let chosen = chosen.await;
            // The app is closing if there is no window.
            let _ = screens.update_in(cx, |screens, window, cx| match (chosen, kind) {
                (Ok(None), _) => {}
                (Ok(Some(files)), Kind::Files) => {
                    screens.attach_files(host.as_ref(), own, files, window, cx);
                }
                // Those that are no pictures are refused.
                (Ok(Some(files)), Kind::Pictures) => {
                    Self::attach_pictures(own, files, FAILED_TO_SELECT, window, cx);
                }
                (Err(_), kind) => {
                    let why = match kind {
                        Kind::Files => "Failed to upload file",
                        Kind::Pictures => FAILED_TO_SELECT,
                    };
                    refuse(why, cx);
                }
            });
        })
        .detach();
    }

    /// Says `failed` if one of them can't be read.
    pub(crate) fn paste_pictures(
        own: Entity<MessageBox>,
        paths: Vec<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        Self::attach_pictures(own, at(paths), FAILED_TO_PASTE, window, cx);
    }

    /// Says `failed` if one of them can't be read.
    fn attach_pictures(
        own: Entity<MessageBox>,
        files: Vec<ChosenFile>,
        failed: &'static str,
        window: &Window,
        cx: &Context<Self>,
    ) {
        cx.spawn_in(window, async move |_, cx| {
            let pictures = read_pictures(files, cx).await;
            own.update(cx, |own, cx| match pictures {
                Ok(pictures) => own.add(pictures, cx),
                Err(_) => refuse(failed, cx),
            });
        })
        .detach();
    }

    /// The files go to this daemon, which keeps them for the agent.
    pub(crate) fn attach_files(
        &self,
        host: Option<&HostId>,
        own: Entity<MessageBox>,
        chosen: Vec<ChosenFile>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(daemon) = host.and_then(|host| self.hosts.daemon(host)).cloned() else {
            return;
        };
        let names = chosen.iter().map(|file| file.name.clone()).collect();
        let upload = own.update(cx, |own, cx| own.uploads(names, cx));
        cx.spawn_in(window, async move |_, cx| {
            let kept = match read_files(chosen, cx).await {
                Ok(files) => {
                    let kept = daemon.keep_files(files).await;
                    kept.map_err(|why| why.to_string())
                }
                Err(why) => Err(why.to_string()),
            };
            own.update(cx, |own, cx| {
                let (files, why) = match kept {
                    Ok(files) => (files, None),
                    Err(why) => (vec![], Some(why)),
                };
                let files = files.into_iter().map(Item::File).collect();
                own.uploaded(&upload, files, cx);
                if let Some(why) = why {
                    toast::show(Toast::error(why), cx);
                }
            });
        })
        .detach();
    }

    /// Takes files that are dropped anywhere on this chat into its box.
    pub(crate) fn with_drops(
        &self,
        name: &str,
        host: Option<HostId>,
        own: Option<Entity<MessageBox>>,
        chat: impl IntoElement,
        cx: &Context<Self>,
    ) -> DropZone {
        let is_refusing = own.as_ref().is_none_or(|own| own.read(cx).is_busy());
        let screens = cx.weak_entity();
        let (zone_box, zone_screens) = (own.clone(), screens.clone());
        let zone = DropZone::new(format!("drop-{name}"), chat, move |paths, window, cx| {
            let Some(own) = own.clone() else { return };
            // The app is closing if they are gone.
            let _ = screens.update(cx, |screens, cx| {
                screens.take_drop(host.as_ref(), own, at(paths), window, cx);
            });
        });
        let zone = zone.takes_file(move |file, window, cx| {
            let Some(own) = &zone_box else { return };
            let _ = zone_screens.update(cx, |screens, cx| {
                screens.take_dropped_file(own, file, window, cx);
            });
        });
        zone.refusing(is_refusing)
    }

    fn take_drop(
        &self,
        host: Option<&HostId>,
        own: Entity<MessageBox>,
        dropped: Vec<ChosenFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (pictures, files): (Vec<_>, Vec<_>) = dropped
            .into_iter()
            .partition(|file| picture_type(file).is_some());
        if !pictures.is_empty() {
            Self::take_dropped_pictures(own.clone(), pictures, window, cx);
        }
        if files.is_empty() {
            return;
        }
        if !own.read(cx).is_connected() {
            let why = "Daemon client is disconnected";
            toast::show(Toast::error(why), cx);
            return;
        }
        own.update(cx, |own, cx| own.focus(window, cx));
        self.attach_files(host, own, files, window, cx);
    }

    /// As in Paseo, nothing is said about those that can't be read.
    fn take_dropped_pictures(
        own: Entity<MessageBox>,
        files: Vec<ChosenFile>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        cx.spawn_in(window, async move |_, cx| {
            let Ok(pictures) = read_pictures(files, cx).await else {
                return;
            };
            // The app is closing if there is no window.
            let _ = own.update_in(cx, |own, window, cx| {
                own.add(pictures, cx);
                own.focus(window, cx);
            });
        })
        .detach();
    }
}
