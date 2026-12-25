use shared_errors::{Error, TerminalError};

use super::plural;

pub const TERMINAL_NEW_TAB: &str = "New tab";
pub const TERMINAL_CLOSE_TAB: &str = "Close tab";
pub const TERMINAL_RENAME_TAB: &str = "Rename tab";
pub const TERMINAL_UNNAMED_TAB: &str = "Terminal";
pub const TERMINAL_RESTART: &str = "Start again";

pub const TERMINAL_SHELL_MISSING: &str = "No usable login shell is configured for this account";
pub const TERMINAL_DIRECTORY_UNAVAILABLE: &str = "This folder is no longer available";
pub const TERMINAL_PTY_FAILED: &str = "Could not open a pseudo terminal";
pub const TERMINAL_SPAWN_FAILED: &str = "Could not start the shell";
pub const TERMINAL_INPUT_QUEUE_FULL: &str = "Too much typed input is still being sent";
pub const TERMINAL_SEARCH_INVALID: &str = "That search could not be run";

pub fn terminal_exited_message(code: i32) -> String {
    format!("Ended with code {code}")
}

pub fn terminal_signaled_message(signal: i32) -> String {
    format!("Ended by signal {signal}")
}

pub const TERMINAL_CLOSE_TAB_WARNING: &str =
    "A program is still attached to this tab. Closing it ends that program.";
pub const TERMINAL_CLOSE_TAB_CONFIRM: &str = "Close tab";

pub const TERMINAL_PASTE_TITLE: &str = "Paste multiple lines?";
pub const TERMINAL_PASTE_WARNING: &str = "Review this paste before it reaches the terminal.";
pub const TERMINAL_PASTE_CONFIRM: &str = "Paste";
pub const TERMINAL_PASTE_SUSPICIOUS_WARNING: &str =
    "This text contains a character that changes reading direction or is invisible.";

pub fn terminal_paste_detail(line_count: usize) -> String {
    format!("This pastes {} into the terminal.", plural(line_count, "line", "lines"))
}

pub fn terminal_paste_suspicious_detail(code_points: &[u32]) -> String {
    let listed: Vec<String> = code_points.iter().map(|point| format!("U+{point:04X}")).collect();
    format!("Hidden characters: {}", listed.join(", "))
}

pub const TERMINAL_SEARCH_PLACEHOLDER: &str = "Find in terminal";
pub const TERMINAL_SEARCH_NEXT: &str = "Next match";
pub const TERMINAL_SEARCH_PREVIOUS: &str = "Previous match";
pub const TERMINAL_SEARCH_CLOSE: &str = "Close search";
pub const TERMINAL_SEARCH_NO_MATCH: &str = "No matches";

pub fn terminal_error_message(error: &Error) -> &'static str {
    let Error::Terminal { reason } = error else {
        return TERMINAL_SPAWN_FAILED;
    };
    match reason {
        TerminalError::ShellMissing => TERMINAL_SHELL_MISSING,
        TerminalError::DirectoryUnavailable { .. } => TERMINAL_DIRECTORY_UNAVAILABLE,
        TerminalError::Pty { .. } => TERMINAL_PTY_FAILED,
        TerminalError::Spawn { .. } => TERMINAL_SPAWN_FAILED,
        TerminalError::InputQueueFull => TERMINAL_INPUT_QUEUE_FULL,
        TerminalError::Ended => TERMINAL_SPAWN_FAILED,
        TerminalError::InvalidSearch => TERMINAL_SEARCH_INVALID,
    }
}
