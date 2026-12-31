use super::{
    REMOVAL_CLOSES_TERMINAL, TERMINAL_DIRECTORY_UNAVAILABLE, TERMINAL_ENDED,
    TERMINAL_ENDED_AT_ONCE, TERMINAL_INPUT_QUEUE_FULL, TERMINAL_INVALID_GRID_SIZE,
    TERMINAL_PASTE_TOO_LARGE, TERMINAL_PTY_FAILED, TERMINAL_RUN_TAKEN_OVER,
    TERMINAL_SEARCH_INVALID, TERMINAL_SHELL_MISSING, TERMINAL_SPAWN_FAILED,
    TERMINAL_TEXT_REQUIRES_CONFIRMATION, TERMINAL_VM_BUSY, TERMINAL_VM_NO_IMAGE_SUPPORT,
    TERMINAL_VM_NONE, TERMINAL_VM_OTHER_PROCESS, TERMINAL_VM_RUN_ENDED, TERMINAL_VM_RUN_NOT_READY,
    TERMINAL_VM_SHELL_FAILED,
};

use shared_errors::{Error, TerminalError};

pub fn terminal_end_line(at_once: bool, how: String) -> String {
    match at_once {
        true => format!("{TERMINAL_ENDED_AT_ONCE}. {how}"),
        false => how,
    }
}

pub fn terminal_paste_detail(line_count: usize) -> String {
    super::terminal_paste_lines(line_count)
}

pub fn terminal_paste_invisible_detail(invisible_char_count: usize) -> String {
    super::terminal_paste_invisible(invisible_char_count)
}

pub fn removal_closes_terminal(programs: &[String]) -> String {
    match programs {
        [] => REMOVAL_CLOSES_TERMINAL.to_owned(),
        running => super::terminal_removal_running(REMOVAL_CLOSES_TERMINAL, running.join(", ")),
    }
}

pub fn terminal_error_message(error: &Error) -> ::texts::Text {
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
