use std::os::fd::BorrowedFd;
use std::path::PathBuf;

use rustix::process::Pid;
use rustix::termios::tcgetpgrp;
use shared_errors::{Error, TerminalError};

use crate::limits::MAX_FOREGROUND_NAME_BYTES;

const TCGETPGRP: &str = "tcgetpgrp";

fn pty_error(operation: &'static str, error: rustix::io::Errno) -> Error {
    Error::Terminal {
        reason: TerminalError::Pty { operation, kind: std::io::Error::from(error).kind() },
    }
}

pub(crate) fn foreground_pid(controller: BorrowedFd<'_>) -> Result<Pid, Error> {
    tcgetpgrp(controller).map_err(|error| pty_error(TCGETPGRP, error))
}

fn sanitize_name(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let sanitized: String = text
        .chars()
        .filter(|character| !character.is_control() && *character != '\u{202e}')
        .take(MAX_FOREGROUND_NAME_BYTES)
        .collect();
    sanitized
}

#[cfg(target_os = "linux")]
pub(crate) fn process_name(pid: Pid) -> Option<String> {
    let path = format!("/proc/{}/comm", pid.as_raw_pid());
    let raw = std::fs::read(path).ok()?;
    let trimmed: &[u8] = if let Some(prefix) = raw.strip_suffix(b"\n") { prefix } else { &raw };
    Some(sanitize_name(trimmed))
}

#[cfg(target_os = "linux")]
pub(crate) fn process_working_directory(pid: Pid) -> Option<PathBuf> {
    let path = format!("/proc/{}/cwd", pid.as_raw_pid());
    std::fs::read_link(path).ok()
}

#[cfg(target_os = "macos")]
pub(crate) fn process_name(pid: Pid) -> Option<String> {
    let raw_pid = pid.as_raw_pid();
    let mut buffer = [0_u8; libc::MAXCOMLEN as usize * 2];
    let written =
        unsafe { libc::proc_name(raw_pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if written <= 0 {
        return None;
    }
    Some(sanitize_name(&buffer[..written as usize]))
}

#[cfg(target_os = "macos")]
pub(crate) fn process_working_directory(pid: Pid) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let raw_pid = pid.as_raw_pid();
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>();
    let written = unsafe {
        libc::proc_pidinfo(
            raw_pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size as i32,
        )
    };
    if written < 0 || written as usize != size {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let mut bytes = Vec::with_capacity(info.pvi_cdir.vip_path.len() * 32);
    for chunk in info.pvi_cdir.vip_path.iter() {
        bytes.extend(chunk.iter().map(|value| *value as u8));
    }
    let end = match bytes.iter().position(|byte| *byte == 0) {
        Some(end) => end,
        None => bytes.len(),
    };
    bytes.truncate(end);
    if bytes.is_empty() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}
