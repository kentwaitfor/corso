//! What the pointer carries of a page, and files that other programs drag over it.

use std::sync::Arc;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use corso_browser_link::{DragPicture, FileDrag, PageAsk, Point as PagePoint};
use corso_ui::drop_zone::use_the_mouse;
use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Context, DragMoveEvent, ExternalPaths, FileDropEvent, Pixels, Point,
    RenderImage, Size, Window, anchored, canvas, deferred, div, point, px, size,
};
use image::{Frame, ImageFormat, load_from_memory_with_format};

use crate::pane::BrowserPane;

/// A picture of something that is dragged.
pub struct Carried {
    pub picture: Arc<RenderImage>,
    size: Size<Pixels>,
    /// Where the pointer holds it.
    at: Point<Pixels>,
}

impl Carried {
    pub fn of(picture: &DragPicture) -> Option<Self> {
        let bytes = BASE64_STANDARD.decode(&picture.png).ok()?;
        let pixels = load_from_memory_with_format(&bytes, ImageFormat::Png).ok()?;
        let mut pixels = pixels.into_rgba8();
        for pixel in pixels.pixels_mut() {
            // The order that GPUI wants.
            pixel.0.swap(0, 2);
        }
        Some(Self {
            picture: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
            size: size(px(picture.width), px(picture.height)),
            at: point(px(picture.at.x), px(picture.at.y)),
        })
    }
}

impl BrowserPane {
    /// The picture at the pointer, over all else in the window.
    pub(crate) fn carried(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let carried = self.tabs.read(cx).surface(&self.id)?.carried.as_ref()?;
        let (picture, size, at) = (carried.picture.clone(), carried.size, carried.at);
        let all = window.viewport_size();
        // There, Chromium's own window with the picture lets through what is below.
        let opacity = if cx.compositor_name() == "X11" {
            0.75
        } else {
            1.
        };
        let drawn = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let place = Bounds::new(window.mouse_position() - at, size);
                let drawn = window.paint_image(place, place, Default::default(), picture, 0, false);
                if let Err(error) = drawn {
                    eprintln!("What is dragged was not drawn: {error}");
                }
            },
        );
        // It is as large as the window, because GPUI would push back what sticks out.
        let drawn = drawn.w(all.width).h(all.height);
        let drawn = anchored()
            .position(Point::default())
            .child(div().opacity(opacity).child(drawn));
        Some(deferred(drawn).with_priority(1).into_any_element())
    }

    /// The pointer moved, and what it carries goes with it.
    pub(crate) fn carry_on(&self, cx: &mut Context<Self>) {
        let surface = self.tabs.read(cx).surface(&self.id);
        if surface.is_some_and(|surface| surface.carried.is_some()) {
            cx.notify();
        }
    }

    /// Gives the page the files that are dragged over it.
    pub(crate) fn takes_files(&self, page: impl IntoElement, cx: &Context<Self>) -> gpui::Div {
        // Over the page, which on a Mac lets nothing below it have the mouse.
        let catcher = div()
            .absolute()
            .inset_0()
            .on_drag_move(
                cx.listener(|pane, event: &DragMoveEvent<ExternalPaths>, window, cx| {
                    use_the_mouse(window, cx);
                    let at = event.event.position;
                    if !event.bounds.contains(&at) {
                        pane.lose_files(cx);
                        return;
                    }
                    let at = pane.of_page(at);
                    let drag = if std::mem::replace(&mut pane.pointer.files, true) {
                        FileDrag::Move { at }
                    } else {
                        let files = event.drag(cx).paths().to_vec();
                        FileDrag::Enter { at, files }
                    };
                    pane.ask(PageAsk::DragFiles { drag }, cx);
                }),
            )
            .on_drop(cx.listener(|pane, _: &ExternalPaths, window, cx| {
                if std::mem::take(&mut pane.pointer.files) {
                    let at = pane.of_page(window.mouse_position());
                    let drag = FileDrag::Drop { at };
                    pane.ask(PageAsk::DragFiles { drag }, cx);
                }
            }));
        div().relative().size_full().child(page).child(catcher)
    }

    /// They are somewhere else now, or nobody drags them any more.
    pub(crate) fn lose_files(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pointer.files) {
            let drag = FileDrag::Leave;
            self.ask(PageAsk::DragFiles { drag }, cx);
        }
    }

    pub(crate) fn hear_files(&mut self, event: &FileDropEvent, cx: &mut Context<Self>) {
        if matches!(event, FileDropEvent::Exited | FileDropEvent::Ended) {
            self.lose_files(cx);
        }
    }

    fn of_page(&self, at: Point<Pixels>) -> PagePoint {
        let at = at - self.origin.get();
        PagePoint {
            x: at.x.as_f32(),
            y: at.y.as_f32(),
        }
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn a_picture_keeps_its_colors_and_its_size() {
        let mut png = std::io::Cursor::new(Vec::new());
        let red = RgbaImage::from_pixel(2, 2, Rgba([255, 0, 9, 128]));
        red.write_to(&mut png, ImageFormat::Png).unwrap();
        // On a screen with a scale of two it has more pixels than units.
        let picture = DragPicture {
            png: BASE64_STANDARD.encode(png.into_inner()),
            width: 1.,
            height: 1.,
            at: PagePoint::default(),
        };
        let carried = Carried::of(&picture).expect("a picture");
        assert_eq!(carried.size, size(px(1.), px(1.)));
        let bytes = carried.picture.as_bytes(0).unwrap();
        assert_eq!(&bytes[..4], [9, 0, 255, 128]);
    }

    #[test]
    fn a_broken_picture_is_none() {
        let picture = DragPicture {
            png: "no picture".into(),
            width: 1.,
            height: 1.,
            at: PagePoint::default(),
        };
        assert!(Carried::of(&picture).is_none());
    }
}
