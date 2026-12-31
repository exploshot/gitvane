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
pub const TERMINAL_ENDED: &str = "The shell in this tab has ended";
pub const TERMINAL_ENDED_AT_ONCE: &str = "The shell ended at once";

pub fn terminal_end_line(at_once: bool, how: String) -> String {
    match at_once {
        true => format!("{TERMINAL_ENDED_AT_ONCE}. {how}"),
        false => how,
    }
}
pub const TERMINAL_INPUT_QUEUE_FULL: &str = "Too much typed input is still being sent";
pub const TERMINAL_SEARCH_INVALID: &str = "That search could not be run";
pub const TERMINAL_INVALID_GRID_SIZE: &str = "The terminal panel size is not usable";
pub const TERMINAL_TEXT_REQUIRES_CONFIRMATION: &str = "That paste needs confirmation first";
pub const TERMINAL_PASTE_TOO_LARGE: &str = "That paste is too large to preview";
pub const TERMINAL_RUNNING_PROGRAM_UNKNOWN: &str = "A running program (could not be checked)";

pub fn terminal_exited_message(code: i32) -> String {
    format!("Ended with code {code}")
}

pub fn terminal_signaled_message(signal: i32) -> String {
    format!("Ended by signal {signal}")
}

pub const TERMINAL_SHELL_FAILED: &str = "The shell stopped unexpectedly";

pub const TERMINAL_CLOSE_TAB_WARNING: &str =
    "A program is still attached to this tab. Closing it ends that program.";
pub const TERMINAL_CLOSE_TAB_CONFIRM: &str = "Close tab";
pub const TERMINAL_CLOSE_AND_DISCARD_WARNING: &str =
    "Closing ends the programs listed here and discards the unsent text listed here.";
pub const TERMINAL_NOT_RUNNING: &str = "The shell is not running";

pub const TERMINAL_PASTE_TITLE: &str = "Paste multiple lines?";
pub const TERMINAL_PASTE_WARNING: &str = "Review this paste before it reaches the terminal.";
pub const TERMINAL_PASTE_CONFIRM: &str = "Paste";
pub const TERMINAL_PASTE_SUSPICIOUS_WARNING: &str =
    "This text contains a character that changes reading direction or is invisible.";

pub fn terminal_paste_detail(line_count: usize) -> String {
    format!("This pastes {} into the terminal.", plural(line_count, "line", "lines"))
}

pub fn terminal_paste_invisible_detail(invisible_char_count: usize) -> String {
    format!(
        "{} that change reading direction or are invisible.",
        plural(invisible_char_count, "character", "characters")
    )
}

pub const TERMINAL_SEARCH_PLACEHOLDER: &str = "Find in terminal";
pub const TERMINAL_SEARCH_NEXT: &str = "Next match";
pub const TERMINAL_SEARCH_PREVIOUS: &str = "Previous match";
pub const TERMINAL_SEARCH_CLOSE: &str = "Close search";
pub const TERMINAL_SEARCH_NO_MATCH: &str = "No matches";

pub fn terminal_search_match_count(index: usize, total: usize) -> String {
    format!("{index} of {total}")
}

pub const TERMINAL_FOOTER_LABEL: &str = "Terminal";
pub const TERMINAL_UNAVAILABLE_NO_REPOSITORY: &str = "Open a repository to use the terminal";
pub const TERMINAL_UNAVAILABLE_REMOTE: &str =
    "The terminal is not available on a remote repository";
pub const TERMINAL_AGENT_FOLDER_NOTICE: &str =
    "An agent is working in this folder on this computer.";
pub const TERMINAL_UNAVAILABLE_AGENT_FOLDER: &str =
    "No terminal for this agent folder: its run is in a microVM or is not loaded yet";
pub const TERMINAL_TABS_FULL: &str = "No more terminal tabs can be opened. Close one first.";
pub const REMOVAL_CLOSES_TERMINAL: &str =
    "Terminal tabs in the removed folder are closed first, even if the removal then fails.";

pub fn removal_closes_terminal(programs: &[String]) -> String {
    match programs {
        [] => REMOVAL_CLOSES_TERMINAL.to_owned(),
        running => format!("{REMOVAL_CLOSES_TERMINAL} Running there: {}.", running.join(", ")),
    }
}
pub const TERMINAL_INPUT_REJECTED: &str = "The terminal did not take that input";
pub const TERMINAL_AGENT_RUN_NOTICE: &str =
    "An agent is working in this repository on this computer.";
pub const TERMINAL_VM_SHARED_NOTICE: &str =
    "The agent can read what you type here, and this shell can read its sign-in. Type no secrets.";

pub const TERMINAL_QUIT_TITLE: &str = "Programs are still running in the terminal";
pub const TERMINAL_QUIT_WARNING: &str =
    "Closing the window ends every program still running in a terminal tab.";
pub const TERMINAL_QUIT_CONFIRM: &str = "Close all";
pub const TERMINAL_QUIT_AND_DISCARD_WARNING: &str =
    "Quitting ends every program listed here and discards the unsent text named above.";

pub const TERMINAL_LINK_PATH_REFUSED: &str =
    "That path is outside the repository, so the link could not be opened";

pub const TERMINAL_PANEL_HEIGHT_LOAD_FAILED: &str = "The terminal panel size could not be loaded";
pub const TERMINAL_PANEL_HEIGHT_SAVE_FAILED: &str = "The terminal panel size could not be saved";

pub const TERMINAL_VM_NO_IMAGE_SUPPORT: &str = "This image has no terminal";
pub const TERMINAL_VM_RUN_NOT_READY: &str =
    "A terminal can be opened while the agent is running, not before and not after";
pub const TERMINAL_VM_RUN_ENDED: &str = "The run ended";
pub const TERMINAL_VM_BUSY: &str = "This run already has a terminal";
pub const TERMINAL_VM_SHELL_FAILED: &str = "The virtual machine could not start a shell";
pub const TERMINAL_VM_NONE: &str = "This run has no virtual machine";
pub const TERMINAL_VM_OTHER_PROCESS: &str = "This run belongs to another GitVane process";
pub const TERMINAL_WATCH_NOTICE: &str = "Read-only output of the run.";
pub const TERMINAL_WATCH_ENDED: &str = "The run stopped writing";
pub const TERMINAL_RUN_TAKEN_OVER: &str =
    "The run was taken over in a GitVane terminal. Resume it there";
pub const TERMINAL_CLOSE_BEFORE_GIVING_BACK: &str =
    "Close the terminal tabs in this run's folder, then resume";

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
        TerminalError::Ended => TERMINAL_ENDED,
        TerminalError::InvalidSearch => TERMINAL_SEARCH_INVALID,
        TerminalError::InvalidGridSize => TERMINAL_INVALID_GRID_SIZE,
        TerminalError::TextRequiresConfirmation => TERMINAL_TEXT_REQUIRES_CONFIRMATION,
        TerminalError::PasteTooLarge => TERMINAL_PASTE_TOO_LARGE,
        TerminalError::NoGuestImageSupport => TERMINAL_VM_NO_IMAGE_SUPPORT,
        TerminalError::RunNotReady => TERMINAL_VM_RUN_NOT_READY,
        TerminalError::RunEnded => TERMINAL_VM_RUN_ENDED,
        TerminalError::ShellBusy => TERMINAL_VM_BUSY,
        TerminalError::GuestShellFailed => TERMINAL_VM_SHELL_FAILED,
        TerminalError::NoMicroVm => TERMINAL_VM_NONE,
        TerminalError::NotThisProcess => TERMINAL_VM_OTHER_PROCESS,
        TerminalError::TakenOver => TERMINAL_RUN_TAKEN_OVER,
    }
}
