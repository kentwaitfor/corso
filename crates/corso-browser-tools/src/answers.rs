//! What becomes of a command.

use std::borrow::Cow;
use std::sync::Arc;

use corso_protocol::{
    BrowserAutomationDialogEvent as Dialog, BrowserAutomationErrorCode as KnownCode,
    BrowserAutomationNewTabResult, BrowserAutomationResult, BrowserAutomationTabInfo,
};
use serde::Serialize;

/// An app that can show web pages, as agents see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub browser_host_id: String,
    pub label: String,
    pub can_open_tabs: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Done {
        result: Done,
        dialogs: Option<Vec<Dialog>>,
    },
    Failed {
        fault: Fault,
        dialogs: Option<Vec<Dialog>>,
    },
}

/// What the page or the app did. Agents hear where a tab is.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    NewTab(Box<BrowserAutomationNewTabResult>, Arc<Target>),
    Tabs(Vec<(BrowserAutomationTabInfo, Arc<Target>)>),
    /// Never one of the two above.
    Other(BrowserAutomationResult),
}

/// Why a command did not work.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    pub code: Code,
    pub message: Cow<'static, str>,
    pub retryable: bool,
    /// The apps to choose from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_hosts: Option<Vec<Arc<Target>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Code {
    Known(KnownCode),
    /// Only agents hear this one, so the protocol does not have it.
    Own(OwnCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum OwnCode {
    #[serde(rename = "browser_host_ambiguous")]
    HostAmbiguous,
}

impl Fault {
    pub fn new(code: KnownCode, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            code: Code::Known(code),
            message: message.into(),
            retryable: false,
            browser_hosts: None,
        }
    }

    /// The same command can work later.
    pub(crate) fn passing(code: KnownCode, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            retryable: true,
            ..Self::new(code, message)
        }
    }

    pub(crate) fn ambiguous(among: Vec<Arc<Target>>) -> Self {
        Self {
            code: Code::Own(OwnCode::HostAmbiguous),
            message: "Choose a browser host and retry with its browserHostId.".into(),
            retryable: false,
            browser_hosts: Some(among),
        }
    }
}

impl From<Fault> for Answer {
    fn from(fault: Fault) -> Self {
        Self::Failed {
            fault,
            dialogs: None,
        }
    }
}
