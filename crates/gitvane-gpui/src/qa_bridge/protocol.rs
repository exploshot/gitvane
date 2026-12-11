use std::io::{BufRead, Read};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_LINE_BYTES: usize = 4096;
pub const MAX_TEXT_CHARS: usize = 256;
pub const MAX_ELEMENT_ID_BYTES: usize = 128;
pub const MAX_KEY_BYTES: usize = 32;
pub const MAX_PATH_BYTES: usize = 1024;
const SCREENSHOT_EXTENSION: &str = "png";
const LINE_END: u8 = b'\n';

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Dashboard,
    PullRequests,
    Workspace,
    Agents,
    Settings,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SelectTab { index: usize },
    OpenPage { page: Page },
    Click { element_id: String },
    TypeText { text: String },
    PressKey { key: String },
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Screenshot { path: PathBuf },
    State,
    Act { action: Action },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Modal {
    CommandPalette,
    SourceDialog,
    AccountMenu,
    TabMenu,
    SourceMenu,
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub page: Page,
    pub active_tab: Option<usize>,
    pub tabs: Vec<Option<String>>,
    pub repository_path: Option<String>,
    pub modal: Option<Modal>,
    pub window_focused: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum Rejection {
    LineTooLong,
    MalformedRequest { detail: String },
    PathNotAbsolute,
    PathTraversal,
    PathNotPng,
    PathOutsideBridge,
    PathTooLong,
    ElementIdInvalid,
    TextInvalid,
    KeyInvalid,
    TabOutOfRange,
    ElementNotFound,
    KeyRejected,
    ScreenshotUnsupported,
    ScreenshotFailed,
    WindowGone,
    SerializationFailed,
}

impl Request {
    pub fn parse(line: &[u8], bridge_directory: &Path) -> Result<Self, Rejection> {
        if line.len() > MAX_LINE_BYTES {
            return Err(Rejection::LineTooLong);
        }
        let request: Self = serde_json::from_slice(line)
            .map_err(|error| Rejection::MalformedRequest { detail: error.to_string() })?;
        request.validate(bridge_directory)?;
        Ok(request)
    }

    fn validate(&self, bridge_directory: &Path) -> Result<(), Rejection> {
        match self {
            Self::Screenshot { path } => validate_screenshot_path(path, bridge_directory),
            Self::State => Ok(()),
            Self::Act { action } => action.validate(),
        }
    }
}

impl Action {
    fn validate(&self) -> Result<(), Rejection> {
        match self {
            Self::SelectTab { .. } | Self::OpenPage { .. } => Ok(()),
            Self::Click { element_id } => {
                visible_ascii_within(element_id, MAX_ELEMENT_ID_BYTES, Rejection::ElementIdInvalid)
            }
            Self::TypeText { text } => {
                let valid = !text.is_empty()
                    && text.chars().count() <= MAX_TEXT_CHARS
                    && !text.chars().any(char::is_control);
                valid.then_some(()).ok_or(Rejection::TextInvalid)
            }
            Self::PressKey { key } => {
                visible_ascii_within(key, MAX_KEY_BYTES, Rejection::KeyInvalid)
            }
        }
    }
}

fn visible_ascii_within(value: &str, limit: usize, rejection: Rejection) -> Result<(), Rejection> {
    let valid =
        !value.is_empty() && value.len() <= limit && value.bytes().all(|b| b.is_ascii_graphic());
    valid.then_some(()).ok_or(rejection)
}

pub fn validate_screenshot_path(path: &Path, bridge_directory: &Path) -> Result<(), Rejection> {
    if path.as_os_str().len() > MAX_PATH_BYTES {
        return Err(Rejection::PathTooLong);
    }
    if !path.is_absolute() {
        return Err(Rejection::PathNotAbsolute);
    }
    if path.components().any(|component| matches!(component, Component::ParentDir)) {
        return Err(Rejection::PathTraversal);
    }
    if !path.starts_with(bridge_directory) {
        return Err(Rejection::PathOutsideBridge);
    }
    let is_png = path.extension().is_some_and(|extension| extension == SCREENSHOT_EXTENSION);
    is_png.then_some(()).ok_or(Rejection::PathNotPng)
}

pub fn read_request_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, ReadFailure> {
    let mut line = Vec::new();
    let limit = (MAX_LINE_BYTES + 1) as u64;
    let read = reader.by_ref().take(limit).read_until(LINE_END, &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() == Some(&LINE_END) {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    if line.len() > MAX_LINE_BYTES {
        return Err(ReadFailure::Rejected(Rejection::LineTooLong));
    }
    Ok(Some(line))
}

#[derive(Debug)]
pub enum ReadFailure {
    Rejected(Rejection),
    Io(std::io::Error),
}

impl From<std::io::Error> for ReadFailure {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn reply_line(outcome: &Result<Value, Rejection>) -> Result<String, serde_json::Error> {
    let body = match outcome {
        Ok(result) => serde_json::json!({ "ok": true, "result": result }),
        Err(rejection) => serde_json::json!({ "ok": false, "error": rejection }),
    };
    serde_json::to_string(&body)
}
