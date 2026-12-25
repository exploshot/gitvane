use std::os::fd::{AsRawFd, BorrowedFd};
use std::path::PathBuf;

use rustix::process::Pid;
use shared_errors::{Error, TerminalError};

use crate::limits::MAX_FOREGROUND_NAME_CHARS;

const TCGETPGRP: &str = "tcgetpgrp";

pub(crate) fn foreground_group(controller: BorrowedFd<'_>) -> Result<Option<Pid>, Error> {
    let raw = unsafe { libc::tcgetpgrp(controller.as_raw_fd()) };
    if raw < 0 {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::EIO | libc::ENOTTY | libc::ESRCH)) {
            return Ok(None);
        }
        return Err(Error::Terminal {
            reason: TerminalError::Pty { operation: TCGETPGRP, kind: error.kind() },
        });
    }
    Ok(Pid::from_raw(raw))
}

fn inspection_error(operation: &'static str, error: std::io::Error) -> Error {
    Error::Terminal { reason: TerminalError::Pty { operation, kind: error.kind() } }
}

fn belongs_to_group(pid: Pid, group: Pid) -> Result<bool, Error> {
    match rustix::process::getpgid(Some(pid)) {
        Ok(actual) => Ok(actual == group),
        Err(rustix::io::Errno::SRCH) => Ok(false),
        Err(error) => Err(inspection_error("process_group", error.into())),
    }
}

pub(crate) fn group_process_name(group: Pid) -> Result<Option<String>, Error> {
    for pid in group_candidates(group)? {
        if !belongs_to_group(pid, group)? {
            continue;
        }
        if let Some(name) = process_name(pid)
            && belongs_to_group(pid, group)?
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
fn group_candidates(_group: Pid) -> Result<Vec<Pid>, Error> {
    let entries =
        std::fs::read_dir("/proc").map_err(|error| inspection_error("process_list", error))?;
    let mut pids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| inspection_error("process_list", error))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(raw) = name.parse::<libc::pid_t>() else {
            continue;
        };
        if let Some(pid) = Pid::from_raw(raw) {
            pids.push(pid);
        }
    }
    Ok(pids)
}

#[cfg(target_os = "macos")]
fn group_candidates(group: Pid) -> Result<Vec<Pid>, Error> {
    let pid_size = std::mem::size_of::<libc::pid_t>();
    let size_bytes =
        unsafe { libc::proc_listpgrppids(group.as_raw_pid(), std::ptr::null_mut(), 0) };
    if size_bytes < 0 {
        return Err(inspection_error("process_list", std::io::Error::last_os_error()));
    }
    if size_bytes == 0 {
        return Ok(Vec::new());
    }
    let capacity = usize::try_from(size_bytes)
        .ok()
        .map(|bytes| bytes.div_ceil(pid_size))
        .ok_or_else(|| inspection_error("process_list", std::io::ErrorKind::InvalidData.into()))?;
    let buffer_size = capacity
        .checked_mul(pid_size)
        .and_then(|bytes| libc::c_int::try_from(bytes).ok())
        .ok_or_else(|| inspection_error("process_list", std::io::ErrorKind::InvalidData.into()))?;
    let mut pids = vec![0; capacity];
    let written = unsafe {
        libc::proc_listpgrppids(group.as_raw_pid(), pids.as_mut_ptr().cast(), buffer_size)
    };
    if written < 0 {
        return Err(inspection_error("process_list", std::io::Error::last_os_error()));
    }
    let written_pids = usize::try_from(written)
        .ok()
        .map(|bytes| bytes.div_ceil(pid_size))
        .ok_or_else(|| inspection_error("process_list", std::io::ErrorKind::InvalidData.into()))?;
    if written_pids > pids.len() {
        return Err(inspection_error("process_list", std::io::ErrorKind::InvalidData.into()));
    }
    pids.truncate(written_pids);
    Ok(pids.into_iter().filter_map(Pid::from_raw).collect())
}

fn sanitize_name(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let sanitized: String = text
        .chars()
        .filter(|character| !character.is_control() && !matches!(*character, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .take(MAX_FOREGROUND_NAME_CHARS)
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
