//! Pages that nobody sees, because this program needs them for itself.

use std::cell::Cell;
use std::os::raw::c_int;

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

wrap_task! {
    struct Close {
        host: BrowserHost,
    }

    impl Task {
        fn execute(&self) {
            self.host.close_browser(1);
        }
    }
}

/// Closes it once Chromium is done with what it does now.
pub fn close_soon(host: &BrowserHost) {
    post_task(ThreadId::UI, Some(&mut Close::new(host.clone())));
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

wrap_request_handler! {
    // Answers every request with this page, so that none leaves the program.
    pub struct FromHere {
        page: &'static str,
    }

    impl RequestHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: c_int,
            _is_download: c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(Answer::new(self.page))
        }
    }
}

wrap_resource_request_handler! {
    struct Answer {
        page: &'static str,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            ReturnValue::CONTINUE
        }

        fn resource_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            Some(Text::new(self.page, Cell::new(0)))
        }
    }
}

wrap_resource_handler! {
    struct Text {
        page: &'static str,
        read: Cell<usize>,
    }

    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handle_request: Option<&mut c_int>, _callback: Option<&mut Callback>) -> c_int {
            if let Some(now) = handle_request {
                *now = 1;
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, _redirect_url: Option<&mut CefString>) {
            if let Some(response) = response {
                response.set_status(200);
                response.set_mime_type(Some(&"text/html".into()));
            }
            if let Some(length) = response_length {
                *length = self.page.len() as i64;
            }
        }

        fn read(&self, data_out: *mut u8, bytes_to_read: c_int, bytes_read: Option<&mut c_int>, _callback: Option<&mut ResourceReadCallback>) -> c_int {
            let left = &self.page.as_bytes()[self.read.get()..];
            let count = left.len().min(bytes_to_read.max(0) as usize);
            if count > 0 {
                // SAFETY: CEF has room for as many bytes as it asks for.
                unsafe { std::ptr::copy_nonoverlapping(left.as_ptr(), data_out, count) };
                self.read.set(self.read.get() + count);
            }
            if let Some(read) = bytes_read {
                *read = count as c_int;
            }
            (count > 0).into()
        }
    }
}
