use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use shared_errors::{Error, TerminalError};

const PASSWD_BUFFER_BYTES: usize = 16384;
const SHELL_ENV_VAR: &str = "SHELL";
const ARG0_PREFIX: &str = "-";

pub(crate) struct ResolvedShell {
    pub(crate) executable: PathBuf,
    pub(crate) arg0: String,
}

fn shell_missing() -> Error {
    Error::Terminal { reason: TerminalError::ShellMissing }
}

fn account_shell() -> Option<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; PASSWD_BUFFER_BYTES];
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return None;
    }
    let shell_pointer = unsafe { (*result).pw_shell };
    if shell_pointer.is_null() {
        return None;
    }
    let shell = unsafe { CStr::from_ptr(shell_pointer) };
    if shell.to_bytes().is_empty() {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(shell.to_bytes())))
}

fn is_usable_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    match std::fs::metadata(path) {
        Ok(metadata) => metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

fn environment_shell() -> Option<PathBuf> {
    let value = std::env::var_os(SHELL_ENV_VAR)?;
    let path = PathBuf::from(value);
    is_usable_executable(&path).then_some(path)
}

fn resolved_shell(executable: PathBuf) -> Result<ResolvedShell, Error> {
    let base_name =
        executable.file_name().and_then(|name| name.to_str()).ok_or_else(shell_missing)?.to_owned();
    Ok(ResolvedShell { executable, arg0: format!("{ARG0_PREFIX}{base_name}") })
}

pub(crate) fn resolve_login_shell() -> Result<ResolvedShell, Error> {
    let executable = account_shell()
        .filter(|path| is_usable_executable(path))
        .or_else(environment_shell)
        .ok_or_else(shell_missing)?;
    resolved_shell(executable)
}

pub(crate) fn resolve_explicit_shell(path: &Path) -> Result<ResolvedShell, Error> {
    if !is_usable_executable(path) {
        return Err(shell_missing());
    }
    resolved_shell(path.to_owned())
}
