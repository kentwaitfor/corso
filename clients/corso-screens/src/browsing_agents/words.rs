//! What came of a command, in the words of the daemon.

use corso_browser::{Dialog, DialogKind, Failure, FailureKind};
use corso_browser_view::Done;
use corso_protocol::{
    BrowserAutomationDialogEvent, BrowserAutomationDialogEventAction,
    BrowserAutomationDialogEventType, BrowserAutomationError, BrowserAutomationErrorCode,
    BrowserAutomationExecuteResponsePayload, BrowserAutomationExecuteResponsePayloadError,
    BrowserAutomationExecuteResponsePayloadOk, BrowserAutomationResult,
};

fn error(failure: Failure) -> BrowserAutomationError {
    use BrowserAutomationErrorCode as Code;
    let code = match failure.kind {
        FailureKind::NoTab => Code::BrowserTabNotFound,
        FailureKind::TabClosed => Code::BrowserTabClosed,
        FailureKind::StaleRef => Code::BrowserStaleRef,
        FailureKind::TooLate => Code::BrowserTimeout,
        FailureKind::NothingDrawn => Code::ScreenshotNoFrame,
        FailureKind::Denied => Code::BrowserDenied,
        FailureKind::Unsupported => Code::BrowserUnsupported,
        FailureKind::Other => Code::BrowserUnknownError,
    };
    BrowserAutomationError {
        code,
        message: failure.says,
        retryable: Some(failure.again),
    }
}

fn event(dialog: Dialog) -> BrowserAutomationDialogEvent {
    use BrowserAutomationDialogEventType as Type;
    BrowserAutomationDialogEvent {
        r#type: match dialog.kind {
            DialogKind::Alert => Type::Alert,
            DialogKind::Confirm => Type::Confirm,
            DialogKind::Prompt => Type::Prompt,
            DialogKind::Leaving => Type::Beforeunload,
        },
        message: dialog.text,
        default_value: dialog.given,
        action: match dialog.kind.is_accepted() {
            true => BrowserAutomationDialogEventAction::Accepted,
            false => BrowserAutomationDialogEventAction::Dismissed,
        },
        prompt_text: None,
        timestamp: (dialog.at as f64).into(),
    }
}

pub(super) fn answer(
    request_id: String,
    done: Done<BrowserAutomationResult>,
) -> BrowserAutomationExecuteResponsePayload {
    let dialogs: Vec<_> = done.dialogs.into_iter().map(event).collect();
    let dialogs = Some(dialogs).filter(|dialogs| !dialogs.is_empty());
    match done.result {
        Ok(result) => {
            let answer = BrowserAutomationExecuteResponsePayloadOk {
                request_id,
                ok: Default::default(),
                result,
                dialogs,
            };
            BrowserAutomationExecuteResponsePayload::Ok(Box::new(answer))
        }
        Err(failure) => {
            let answer = BrowserAutomationExecuteResponsePayloadError {
                request_id,
                ok: Default::default(),
                error: error(failure),
                dialogs,
            };
            BrowserAutomationExecuteResponsePayload::Error(Box::new(answer))
        }
    }
}
