//! Pages that show a document that nobody trusts, such as an HTML file of a workspace.
//!
//! As in Paseo, the document is in a frame that may run scripts and nothing else. Around it is an empty page.

use std::cell::RefCell;

use cef::*;
use serde_json::json;

use crate::{quiet, refused};

thread_local! {
    /// What such pages keep is only in memory, and apart from what web pages keep.
    static MEMORY: RefCell<Option<RequestContext>> = const { RefCell::new(None) };
}

wrap_request_context_handler! {
    struct Prepared {}

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, request_context: Option<&mut RequestContext>) {
            if let Some(profile) = request_context {
                quiet::set_profile(profile);
                refused::refuse(profile);
            }
        }
    }
}

/// The place for what these pages keep. All of them share it until the program ends.
pub fn memory() -> Option<RequestContext> {
    MEMORY.with_borrow_mut(|memory| {
        if memory.is_none() {
            // Without a folder, nothing is written down.
            let settings = RequestContextSettings::default();
            *memory = request_context_create_context(Some(&settings), Some(&mut Prepared::new()));
        }
        memory.clone()
    })
}

pub fn forget() {
    MEMORY.take();
}

/// Puts the document into the empty page. Each one gets a new frame.
pub fn script(address: &str) -> String {
    let style = "position:fixed;inset:0;width:100%;height:100%;border:none;background-color:white";
    let frame = json!({ "title": "HTML", "sandbox": "allow-scripts", "referrerpolicy": "no-referrer", "style": style, "src": address });
    format!(
        "{{ const frame = document.createElement('iframe');
        for (const [name, value] of Object.entries({frame})) frame.setAttribute(name, value);
        document.body.replaceChildren(frame); }}"
    )
}

/// Whether the document may go there by itself. As in Paseo, a link in it leads to the web within the frame.
pub fn may_go(address: &str) -> bool {
    let start = |scheme| address.starts_with(scheme);
    ["https:", "http:", "data:", "blob:", "about:"]
        .into_iter()
        .any(start)
}
