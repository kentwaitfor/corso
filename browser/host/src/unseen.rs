//! Pages that nobody sees, because this program needs them for itself.

use cef::*;

pub fn window() -> WindowInfo {
    WindowInfo {
        windowless_rendering_enabled: 1,
        ..Default::default()
    }
}

pub fn settings() -> BrowserSettings {
    BrowserSettings {
        windowless_frame_rate: 1,
        ..Default::default()
    }
}

wrap_render_handler! {
    pub struct Unseen {}

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                *rect = Rect { x: 0, y: 0, width: 1, height: 1 };
            }
        }
    }
}
