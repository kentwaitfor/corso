//! macOS asks whether the app may end now, such as from the Dock or when the user logs out. GPUI
//! does not hear that question, so the app adds the answer to GPUI's delegate.

use std::cell::OnceCell;

use gpui::{App, AsyncApp};
use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply as Answer};

use crate::local_daemon;

thread_local! {
    static CONTEXT: OnceCell<AsyncApp> = const { OnceCell::new() };
}

type ShouldEnd = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> Answer;

pub(crate) fn follow(cx: &App) {
    let is_first = CONTEXT.with(|context| context.set(cx.to_async()).is_ok());
    if !is_first || !add_answer() {
        crate::say("The app can't be asked whether it may end.");
    }
}

/// Tells whether nobody else answers already.
fn add_answer() -> bool {
    let Some(delegate) = AnyClass::get(c"GPUIApplicationDelegate") else {
        return false;
    };
    let answer: ShouldEnd = should_end;
    // SAFETY: Both are pointers to functions, and Objective-C calls this one only with the types that
    // stand below.
    let answer = unsafe { std::mem::transmute::<ShouldEnd, Imp>(answer) };
    // SAFETY: The class is registered. The types are those of the function: it gives a whole number,
    // and takes the object, the selector and one more object.
    let is_new = unsafe {
        class_addMethod(
            std::ptr::from_ref(delegate).cast_mut(),
            sel!(applicationShouldTerminate:),
            answer,
            c"Q@:@".as_ptr(),
        )
    };
    is_new.as_bool()
}

extern "C-unwind" fn should_end(_: &AnyObject, _: Sel, _: *mut AnyObject) -> Answer {
    let context = CONTEXT.with(|context| context.get().cloned());
    let waits = context.is_some_and(|cx| cx.update(local_daemon::quit_for_system));
    if waits {
        Answer::TerminateLater
    } else {
        Answer::TerminateNow
    }
}

/// Tells macOS that the app may end now, after it had to wait.
pub(crate) fn may_end() {
    if let Some(thread) = MainThreadMarker::new() {
        NSApplication::sharedApplication(thread).replyToApplicationShouldTerminate(true);
    }
}
