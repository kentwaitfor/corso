//! Something is dragged over a page: by the page itself, or files from another program.
//!
//! In a window, the system runs the drag and asks the page what it would do. Here is no window, so this asks, with what
//! the app tells of the pointer.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use cef::{sys::cef_drag_operations_mask_t as Does, *};
use corso_browser_link::{
    Button, Cursor, DragPicture, FileDrag, Held, PageAsk, PageId, PageTell, Point, View,
};

use crate::input;
use crate::pages;
use crate::tell::{png, tell_of};

/// A page hears this often of something that rests over it, in milliseconds. It is the time of the HTML standard.
const AGAIN: i64 = 350;

const NOTHING: Does = Does::DRAG_OPERATION_NONE;

pub struct Dragging {
    page: PageId,
    drag: RefCell<Option<Drag>>,
    /// What the pointer would look like without a drag. Chromium does not say it again after one.
    cursor: Cell<Cursor>,
    /// Counts the places of the pointer, so that only the last one is told again.
    place: Cell<u32>,
}

struct Drag {
    data: DragData,
    allowed: Does,
    /// The page started it, and waits for its end.
    is_own: bool,
    at: Point,
    held: Held,
    is_over: bool,
    /// What the page would do with it.
    does: Does,
    /// The page was asked that so often and has not answered yet.
    unanswered: u32,
    is_let_go: bool,
}

/// What Chromium has to know of a new place.
struct Step {
    data: DragData,
    allowed: DragOperationsMask,
    event: MouseEvent,
    was_over: bool,
    is_over: bool,
}

impl Dragging {
    pub fn new(page: PageId) -> Self {
        Self {
            page,
            drag: RefCell::default(),
            cursor: Cell::default(),
            place: Cell::default(),
        }
    }

    /// The page wants the pointer to carry something. Gives whether it does from now on.
    pub fn starts(&self, data: &DragData, allowed: DragOperationsMask) -> bool {
        if self.drag.borrow().is_some() {
            return false;
        }
        // Nobody may change the one that Chromium gives.
        let Some(data) = ImplDragData::clone(data) else {
            return false;
        };
        let picture = picture(&data);
        // Chromium does not allow these in a page.
        data.reset_file_contents();
        self.begin(data, *allowed.as_ref(), true);
        self.tell(PageTell::Carries { picture });
        true
    }

    fn begin(&self, data: DragData, allowed: Does, is_own: bool) {
        self.drag.replace(Some(Drag {
            data,
            allowed,
            is_own,
            at: Point::default(),
            held: Held::default(),
            is_over: false,
            does: NOTHING,
            unanswered: 0,
            is_let_go: false,
        }));
    }

    fn is_own(&self) -> bool {
        self.drag.borrow().as_ref().is_some_and(|drag| drag.is_own)
    }

    /// Takes what the person does while the pointer carries something of the page. Gives back what the page gets.
    pub fn hears(&self, host: &BrowserHost, view: View, ask: PageAsk) -> Option<PageAsk> {
        if !self.is_own() {
            return Some(ask);
        }
        match ask {
            PageAsk::PointerMoved { at, held } => self.moves(host, view, at, held),
            PageAsk::PointerLeft => {}
            PageAsk::Button { pressed: true, .. } => {
                // Somebody lost that the last one came up.
                self.ends(host);
                return Some(ask);
            }
            PageAsk::Button {
                at,
                button: Button::Left,
                held,
                ..
            } => self.drops(host, view, at, held),
            PageAsk::Button { .. } => {}
            PageAsk::KeyDown { key, .. } if key.name == "escape" => self.ends(host),
            PageAsk::KeyDown { held, .. } | PageAsk::KeyUp { held, .. } => {
                let at = self.drag.borrow().as_ref().map(|drag| drag.at);
                if let Some(at) = at {
                    self.moves(host, view, at, held);
                }
            }
            other => return Some(other),
        }
        None
    }

    pub fn hears_files(&self, host: &BrowserHost, view: View, drag: FileDrag) {
        let held = Held::default();
        match drag {
            FileDrag::Enter { at, files } => {
                self.ends(host);
                if let Some(data) = data_of(&files) {
                    // Programs that show files offer all of these.
                    let allowed = Does::DRAG_OPERATION_COPY
                        | Does::DRAG_OPERATION_LINK
                        | Does::DRAG_OPERATION_MOVE;
                    self.begin(data, allowed, false);
                    self.moves(host, view, at, held);
                }
            }
            _ if self.is_own() => {}
            FileDrag::Move { at } => self.moves(host, view, at, held),
            FileDrag::Leave => self.ends(host),
            FileDrag::Drop { at } => self.drops(host, view, at, held),
        }
    }

    fn moves(&self, host: &BrowserHost, view: View, at: Point, held: Held) {
        let is_over =
            (0. ..view.width as f32).contains(&at.x) && (0. ..view.height as f32).contains(&at.y);
        let Some(step) = self.step(at, held, is_over) else {
            return;
        };
        // Chromium may answer while it is asked, so nothing is borrowed here.
        if step.was_over && !step.is_over {
            host.drag_target_drag_leave();
            self.tell_cursor(NOTHING);
        }
        if step.is_over {
            if !step.was_over {
                let mut data = step.data;
                host.drag_target_drag_enter(Some(&mut data), Some(&step.event), step.allowed);
            }
            host.drag_target_drag_over(Some(&step.event), step.allowed);
            self.tell_again_later();
        }
    }

    fn step(&self, at: Point, held: Held, is_over: bool) -> Option<Step> {
        let mut drag = self.drag.borrow_mut();
        let drag = drag.as_mut().filter(|drag| !drag.is_let_go)?;
        let was_over = drag.is_over;
        (drag.at, drag.held, drag.is_over) = (at, held, is_over);
        match (was_over, is_over) {
            (_, false) => drag.does = NOTHING,
            (true, true) => drag.unanswered += 1,
            // It answers both that it came and where it is.
            (false, true) => drag.unanswered += 2,
        }
        Some(Step {
            data: Clone::clone(&drag.data),
            allowed: narrowed(drag.allowed, held, cfg!(target_os = "macos")).into(),
            event: input::pointer(at, held),
            was_over,
            is_over,
        })
    }

    fn tell_again_later(&self) {
        let place = self.place.get().wrapping_add(1);
        self.place.set(place);
        let mut task = Rests::new(self.page, place);
        post_delayed_task(ThreadId::UI, Some(&mut task), AGAIN);
    }

    /// The pointer has not moved since then. Pages want to hear that, too.
    pub fn rests(&self, host: &BrowserHost, view: View, place: u32) {
        let drag = self.drag.borrow();
        let now = drag.as_ref().map(|drag| (drag.at, drag.held));
        drop(drag);
        if let Some((at, held)) = now.filter(|_| self.place.get() == place) {
            self.moves(host, view, at, held);
        }
    }

    fn drops(&self, host: &BrowserHost, view: View, at: Point, held: Held) {
        self.moves(host, view, at, held);
        if let Some(drag) = self.drag.borrow_mut().as_mut() {
            drag.is_let_go = true;
        }
        self.drop_if_answered(host);
    }

    /// What the page would do with it.
    pub fn answered(&self, host: &BrowserHost, does: DragOperationsMask) {
        let does = *does.as_ref();
        {
            let mut drag = self.drag.borrow_mut();
            let Some(drag) = drag.as_mut() else { return };
            drag.unanswered = drag.unanswered.saturating_sub(1);
            if !drag.is_over {
                return;
            }
            drag.does = does;
        }
        self.tell_cursor(does);
        self.drop_if_answered(host);
    }

    /// Chromium takes it only once it knows that the page wants it, and where it came from has to hear what became of it.
    fn drop_if_answered(&self, host: &BrowserHost) {
        let is_ready = |drag: &mut Drag| drag.is_let_go && (drag.unanswered == 0 || !drag.is_over);
        let ready = self.drag.borrow_mut().take_if(is_ready);
        let Some(drag) = ready else { return };
        if drag.is_over {
            // If the page does not want it, Chromium knows what to do.
            host.drag_target_drop(Some(&input::pointer(drag.at, drag.held)));
        }
        self.end(host, &drag, drag.does);
    }

    /// Nobody gets it.
    fn ends(&self, host: &BrowserHost) {
        let Some(drag) = self.drag.take() else { return };
        if drag.is_over {
            host.drag_target_drag_leave();
        }
        self.end(host, &drag, NOTHING);
    }

    fn end(&self, host: &BrowserHost, drag: &Drag, does: Does) {
        if drag.is_own {
            let at = input::pointer(drag.at, drag.held);
            host.drag_source_ended_at(at.x, at.y, does.into());
            host.drag_source_system_drag_ended();
        }
        self.put_down(drag.is_own);
    }

    /// The program that draws the page is gone, and so is what it gave.
    pub fn is_lost(&self, host: &BrowserHost) {
        if let Some(drag) = self.drag.take() {
            if drag.is_own {
                host.drag_source_system_drag_ended();
            }
            self.put_down(drag.is_own);
        }
    }

    /// Lets go of Chromium's things when the page closes.
    pub fn close(&self) {
        self.drag.take();
    }

    fn put_down(&self, is_own: bool) {
        if is_own {
            self.tell(PageTell::Carries { picture: None });
            self.tell(PageTell::Cursor {
                cursor: self.cursor.get(),
            });
        }
    }

    /// The pointer over the page looks like this, unless it carries something.
    pub fn shows(&self, cursor: Cursor) {
        self.cursor.set(cursor);
        if !self.is_own() {
            self.tell(PageTell::Cursor { cursor });
        }
    }

    fn tell_cursor(&self, does: Does) {
        // The system shows its own for files.
        if self.is_own() {
            let cursor = cursor(does);
            self.tell(PageTell::Cursor { cursor });
        }
    }

    fn tell(&self, what: PageTell) {
        tell_of(self.page, what);
    }
}

wrap_task! {
    struct Rests {
        page: PageId,
        place: u32,
    }

    impl Task {
        fn execute(&self) {
            pages::drag_rests(self.page, self.place);
        }
    }
}

fn has(all: Does, one: Does) -> bool {
    all & one != NOTHING
}

fn cursor(does: Does) -> Cursor {
    if has(does, Does::DRAG_OPERATION_COPY) {
        Cursor::Copy
    } else if has(does, Does::DRAG_OPERATION_LINK) {
        Cursor::Link
    } else if does == NOTHING && !cfg!(target_os = "macos") {
        Cursor::NotAllowed
    } else {
        Cursor::Arrow
    }
}

/// A Mac leaves only what goes with the keys that are held. Elsewhere the page has to look at them.
fn narrowed(allowed: Does, held: Held, is_mac: bool) -> Does {
    let moves = Does::DRAG_OPERATION_MOVE | Does::DRAG_OPERATION_GENERIC;
    match held {
        _ if !is_mac => allowed,
        Held { platform: true, .. } => allowed & moves,
        Held { alt: true, .. } => allowed & Does::DRAG_OPERATION_COPY,
        Held { control: true, .. } => allowed & Does::DRAG_OPERATION_LINK,
        _ => allowed,
    }
}

fn data_of(files: &[PathBuf]) -> Option<DragData> {
    let data = drag_data_create()?;
    for file in files {
        let name = file.file_name().unwrap_or(file.as_os_str());
        let (path, name) = (file.to_string_lossy(), name.to_string_lossy());
        data.add_file(Some(&(*path).into()), Some(&(*name).into()));
    }
    Some(data)
}

fn picture(data: &DragData) -> Option<DragPicture> {
    let image = data.image()?;
    let at = data.image_hotspot();
    Some(DragPicture {
        png: png(&image)?,
        width: image.width() as f32,
        height: image.height() as f32,
        at: Point {
            x: at.x as f32,
            y: at.y as f32,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_mac_looks_at_the_keys() {
        let all = Does::DRAG_OPERATION_EVERY;
        let option = Held {
            alt: true,
            ..Held::default()
        };
        assert_eq!(narrowed(all, option, false), all);
        assert_eq!(narrowed(all, option, true), Does::DRAG_OPERATION_COPY);
        assert_eq!(narrowed(Does::DRAG_OPERATION_LINK, option, true), NOTHING);
        assert_eq!(narrowed(all, Held::default(), true), all);
    }
}
