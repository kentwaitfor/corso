//! HTML files, drawn by the program that has the web pages.

use std::rc::Rc;

use corso_browser::{BrowserId, Trouble};
use corso_html_preview::{Document, PREVIEW, Page, draw_with};
use corso_ui::names::Named;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Window, div};

use crate::pane::BrowserPane;
use crate::tabs::BrowserTabs;

/// Has HTML files drawn by the program of these tabs.
pub fn draw_documents(tabs: &Entity<BrowserTabs>, cx: &mut App) {
    let tabs = tabs.clone();
    let draw = move |window: &mut Window, cx: &mut App| {
        let (trouble, has_download) =
            tabs.update(cx, |tabs, cx| (tabs.starts(cx), tabs.has_download()));
        // The source of the file helps more than a notice. If the program was there once, it can come back.
        match trouble {
            Some(Trouble::Missing) if !has_download => None,
            Some(Trouble::NoSandbox) => None,
            Some(Trouble::Missing | Trouble::Gone) | None => {
                let sheet = cx.new(|cx| Sheet::new(tabs.clone(), window, cx));
                Some(Rc::new(Held(sheet)) as Rc<dyn Page>)
            }
        }
    };
    draw_with(Box::new(draw), cx);
}

/// The page of one file.
struct Sheet {
    tabs: Entity<BrowserTabs>,
    id: BrowserId,
    pane: Entity<BrowserPane>,
}

impl Sheet {
    fn new(tabs: Entity<BrowserTabs>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = tabs.update(cx, |tabs, _| tabs.add_document());
        let pane = cx.new(|cx| BrowserPane::new(tabs.clone(), id.clone(), window, cx));
        cx.on_release(|sheet, cx| {
            sheet.tabs.update(cx, |tabs, cx| tabs.close(&sheet.id, cx));
        })
        .detach();
        Self { tabs, id, pane }
    }
}

struct Held(Entity<Sheet>);

impl Page for Held {
    fn load(&self, document: &Document, cx: &mut App) {
        let (tabs, id) = {
            let sheet = self.0.read(cx);
            (sheet.tabs.clone(), sheet.id.clone())
        };
        let address = document.address();
        tabs.update(cx, |tabs, cx| tabs.show_document(&id, address, cx));
    }

    fn element(self: Rc<Self>) -> AnyElement {
        Shown(self.0.clone()).into_any_element()
    }
}

#[derive(IntoElement)]
struct Shown(Entity<Sheet>);

impl RenderOnce for Shown {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let pane = self.0.read(cx).pane.clone();
        div().named(PREVIEW).size_full().child(pane)
    }
}
