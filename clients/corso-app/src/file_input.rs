//! The browser's own dialog for files.

use std::io;

use corso_ui::file_chooser::{Chosen, ChosenFile, FileChooser, Kind, NotOffered};
use gpui::{App, Task};
use js_sys::{Promise, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{File, HtmlInputElement};

pub(crate) struct FileInput;

impl FileChooser for FileInput {
    fn choose(&self, kind: Kind, cx: &App) -> Task<Chosen> {
        let Ok((input, answered)) = open(kind) else {
            return Task::ready(Err(NotOffered));
        };
        cx.foreground_executor().spawn(async move {
            let _ = answered.await;
            let files = input.files();
            input.set_onchange(None);
            input.set_oncancel(None);
            input.remove();
            let files = files.into_iter().flat_map(|files| {
                let all = 0..files.length();
                all.filter_map(move |at| files.item(at)).collect::<Vec<_>>()
            });
            let files: Vec<_> = files.map(chosen).collect();
            Ok((!files.is_empty()).then_some(files))
        })
    }
}

/// The browser says when there is an answer, and the files are in the element then.
fn open(kind: Kind) -> Result<(HtmlInputElement, JsFuture), JsValue> {
    let page = web_sys::window().and_then(|window| window.document());
    let page = page.ok_or("There is no page")?;
    let input: HtmlInputElement = page.create_element("input")?.dyn_into()?;
    input.set_type("file");
    input.set_multiple(true);
    input.set_hidden(true);
    if kind == Kind::Pictures {
        input.set_accept("image/*");
    }
    let answered = Promise::new(&mut |tell, _| {
        input.set_onchange(Some(&tell));
        input.set_oncancel(Some(&tell));
    });
    // Some browsers only open it for an element of the page.
    page.body()
        .ok_or("The page is empty")?
        .append_child(&input)?;
    input.click();
    Ok((input, answered.into()))
}

fn chosen(file: File) -> ChosenFile {
    let (name, mime) = (file.name(), file.type_());
    ChosenFile::new(name, Some(mime), move |cx| {
        cx.foreground_executor().spawn(async move {
            let bytes = JsFuture::from(file.array_buffer()).await;
            let bytes = bytes.map_err(|why| io::Error::other(format!("{why:?}")))?;
            Ok(Uint8Array::new(&bytes).to_vec())
        })
    })
}
