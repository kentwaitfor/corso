//! What a finger takes to change where a selection begins and ends.

use corso_terminal::drawing::Ink;
use corso_terminal::screen::Rgb;
use corso_terminal::touching::{GRIP, Handle};
use gpui::{App, Bounds, Pixels, Point, TransformationMatrix, Window, fill, point, px, size};

use crate::picture::color;

/// Also the color of what a finger selected, where it is paler.
pub const TOUCHED: Rgb = Rgb(0x26, 0x84, 0xff);
const LINE: f32 = 2.;

/// A drop whose corner is at the line.
fn grip(is_left: bool, is_above: bool) -> (String, String) {
    let path = match is_left {
        true => "M18 0H9C4 0 0 4 0 9S4 18 9 18 18 14 18 9Z",
        false => "M0 0H9C14 0 18 4 18 9S14 18 9 18 0 14 0 9Z",
    };
    let turned = match is_above {
        true => r#" transform="translate(0 18) scale(1 -1)""#,
        false => "",
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><path d="{path}"{turned}/></svg>"#
    );
    (format!("terminal/grip/{is_left}/{is_above}"), svg)
}

/// `origin` is the first cell. Every row is as high as `height`, and as wide as `width`.
pub(crate) fn paint(
    handle: &Handle,
    origin: Point<Pixels>,
    height: f32,
    width: f32,
    window: &mut Window,
    cx: &App,
) {
    let blue = color(Ink {
        color: TOUCHED,
        alpha: 1.,
    });
    let place = |x: f32, y: f32| origin + point(px(x), px(y));
    let left = (handle.line.x as f32 - 1.).min(width - LINE).max(0.);
    let line = Bounds {
        origin: place(left, handle.line.y as f32),
        size: size(px(LINE), px(height)),
    };
    window.paint_quad(fill(line, blue));
    let half = GRIP / 2.;
    let area = Bounds {
        origin: place((handle.grip.x - half) as f32, (handle.grip.y - half) as f32),
        size: size(px(GRIP as f32), px(GRIP as f32)),
    };
    let (name, svg) = grip(handle.is_left, handle.is_above);
    let unmoved = TransformationMatrix::unit();
    // Without its grip the line still shows where the end is.
    let _ = window.paint_svg(area, name.into(), Some(svg.as_bytes()), unmoved, blue, cx);
}
