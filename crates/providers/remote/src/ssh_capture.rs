use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path};
use std::process::ExitStatus;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;

pub(crate) const CLEANUP_LIMIT: Duration = Duration::from_secs(5);
pub(crate) const POST_EXIT_DRAIN_LIMIT: Duration = Duration::from_secs(1);
pub(crate) const CONNECT_TIMEOUT_SECONDS: u64 = 10;
pub(crate) const LOCAL_PATH_LIMIT: usize = 4096;
pub(crate) const MAX_KNOWN_HOSTS_BYTES: u64 = 1_048_576;
pub(crate) const EMPTY_KNOWN_HOSTS: &str = "/dev/null";
pub(crate) const TRUST_PATH_UNSUPPORTED: &str =
    "its path contains whitespace or control characters, which ssh cannot be given safely";
pub(crate) const TRUST_NOT_A_FILE: &str = "it is not a regular file";
pub(crate) const TRUST_TOO_LARGE: &str = "it exceeds its size limit";
pub(crate) const TRUST_UNREADABLE: &str = "it could not be inspected";
pub(crate) const TRUST_MISSING: &str = "it is absent from a directory writable by other users";
pub(crate) const TRUST_SYMLINK: &str = "it is a symbolic link";
pub(crate) const TRUST_UNSAFE_OWNER: &str = "it is not owned by the current user";
pub(crate) const TRUST_UNSAFE_PERMISSIONS: &str = "it is writable by other users";

const UNTRUSTED_WRITE: u32 = 0o022;
const STICKY_DIRECTORY: u32 = 0o1000;
const ROOT_UID: u32 = 0;

const HOST_KEY_CHANGED_MARKER: &str = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @";
const HOST_KEY_VERIFICATION_MARKER: &str = "Host key verification failed.";
pub(crate) const SSH_FAILURE_EXIT: i32 = 255;
const REFUSAL_REASON_CHARS: usize = 512;
pub(crate) const SSH_STDIN_OPERATION: &str = "upload_stdin";
const AUTHENTICATION_MARKERS: [&str; 2] = ["Permission denied", "Too many authentication failures"];
const UNREACHABLE_MARKERS: [&str; 5] = [
    "Connection refused",
    "Connection timed out",
    "No route to host",
    "Network is unreachable",
    "Operation timed out",
];
const SSH_BANNER_TIMEOUT: &str = "Connection timed out during banner exchange";
const SSH_TIMED_OUT_PREFIX: &str = "Connection to ";
const SSH_TIMED_OUT_SUFFIX: &str = " timed out";
const SSH_CONNECT_PREFIX: &str = "ssh: connect to host ";
const SSH_RESOLVE_PREFIX: &str = "ssh: Could not resolve hostname ";
const SSH_RESOLVE_SUFFIXES: [&str; 2] =
    [": Name or service not known", ": nodename nor servname provided, or not known"];
const SSH_CLOSED_PREFIX: &str = "Connection closed by ";
const SSH_PORT_SEPARATOR: &str = " port ";
const SSH_NEGOTIATION_PREFIX: &str = "Unable to negotiate with ";
const SSH_HOST_KEY_TYPE_MARKER: &str = ": no matching host key type found. Their offer: ";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TrustRefusal {
    pub reason: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionFailure {
    HostKeyUnverified,
    AuthenticationFailed,
    HostUnreachable,
    SessionFailed,
}

#[derive(Debug)]
pub(crate) enum ReapOutcome {
    Killed,
    KillFailed(std::io::Error),
    TimedOut,
}

pub(crate) struct CapturedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

pub(crate) enum CaptureFailure {
    Wait(std::io::Error),
    Stdout(std::io::Error),
    Stderr(std::io::Error),
    Timeout,
    Incomplete,
}

pub(crate) async fn capture_child(
    child: &mut Child,
    mut stdout: impl AsyncRead + Unpin,
    mut stderr: impl AsyncRead + Unpin,
    stdout_limit: usize,
    stderr_limit: usize,
    chunk_size: usize,
    timeout: Duration,
) -> Result<CapturedOutput, CaptureFailure> {
    let mut status = None;
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let mut stdout_truncated = false;
    let mut stderr_truncated = false;
    let mut stdout_open = true;
    let mut stderr_open = true;
    let mut stdout_chunk = vec![0; chunk_size];
    let mut stderr_chunk = vec![0; chunk_size];
    let mut deadline = tokio::time::Instant::now() + timeout;
    while status.is_none() || stdout_open || stderr_open {
        tokio::select! {
            result = child.wait(), if status.is_none() => {
                status = Some(result.map_err(CaptureFailure::Wait)?);
                deadline = deadline.min(tokio::time::Instant::now() + POST_EXIT_DRAIN_LIMIT);
            }
            result = stdout.read(&mut stdout_chunk), if stdout_open => {
                let count = result.map_err(CaptureFailure::Stdout)?;
                stdout_open = count != 0;
                retain(&mut stdout_bytes, &mut stdout_truncated, &stdout_chunk[..count], stdout_limit);
            }
            result = stderr.read(&mut stderr_chunk), if stderr_open => {
                let count = result.map_err(CaptureFailure::Stderr)?;
                stderr_open = count != 0;
                retain(&mut stderr_bytes, &mut stderr_truncated, &stderr_chunk[..count], stderr_limit);
            }
            _ = tokio::time::sleep_until(deadline) => {
                if status.is_none() {
                    return Err(CaptureFailure::Timeout);
                }
                if !stdout_truncated && !stderr_truncated {
                    return Err(CaptureFailure::Incomplete);
                }
                break;
            }
        }
    }
    let status = status.ok_or(CaptureFailure::Incomplete)?;
    Ok(CapturedOutput {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
        stdout_truncated,
        stderr_truncated,
    })
}

fn retain(bytes: &mut Vec<u8>, truncated: &mut bool, chunk: &[u8], limit: usize) {
    let retained = chunk.len().min(limit.saturating_sub(bytes.len()));
    bytes.extend_from_slice(&chunk[..retained]);
    *truncated |= chunk.len() > retained;
}

pub(crate) async fn reap(child: &mut Child) -> ReapOutcome {
    match tokio::time::timeout(CLEANUP_LIMIT, child.kill()).await {
        Ok(Ok(())) => ReapOutcome::Killed,
        Ok(Err(source)) if source.kind() == std::io::ErrorKind::InvalidInput => ReapOutcome::Killed,
        Ok(Err(source)) => ReapOutcome::KillFailed(source),
        Err(_) => ReapOutcome::TimedOut,
    }
}

pub(crate) fn classify_session_failure(stderr: &[u8]) -> SessionFailure {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().map(|line| line.trim_end_matches('\r')).collect();
    if lines.iter().any(|line| host_key_diagnostic(line)) {
        return SessionFailure::HostKeyUnverified;
    }
    if lines.iter().any(|line| authentication_diagnostic(line)) {
        return SessionFailure::AuthenticationFailed;
    }
    if lines.iter().any(|line| unreachable_diagnostic(line)) {
        return SessionFailure::HostUnreachable;
    }
    SessionFailure::SessionFailed
}

fn host_key_diagnostic(line: &str) -> bool {
    line == HOST_KEY_CHANGED_MARKER
        || line == HOST_KEY_VERIFICATION_MARKER
        || line.strip_prefix(SSH_NEGOTIATION_PREFIX).is_some_and(|detail| {
            detail.split_once(SSH_HOST_KEY_TYPE_MARKER).is_some_and(|(target_port, offer)| {
                !offer.is_empty()
                    && target_port.rsplit_once(SSH_PORT_SEPARATOR).is_some_and(|(host, port)| {
                        !host.is_empty()
                            && !host.chars().any(char::is_whitespace)
                            && port.parse::<u16>().is_ok()
                    })
            })
        })
}

fn authentication_diagnostic(line: &str) -> bool {
    AUTHENTICATION_MARKERS.contains(&line)
        || line.split_once(": Permission denied (").is_some_and(|(target, methods)| {
            !target.is_empty()
                && !target.chars().any(char::is_whitespace)
                && methods.strip_suffix(").").is_some_and(|methods| {
                    !methods.is_empty()
                        && methods
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte == b',' || byte == b'-')
                })
        })
}

fn unreachable_diagnostic(line: &str) -> bool {
    UNREACHABLE_MARKERS.contains(&line)
        || line == SSH_BANNER_TIMEOUT
        || line.strip_prefix(SSH_TIMED_OUT_PREFIX).is_some_and(|detail| {
            detail.strip_suffix(SSH_TIMED_OUT_SUFFIX).is_some_and(|address_port| {
                address_port.split_once(SSH_PORT_SEPARATOR).is_some_and(|(address, port)| {
                    address.parse::<std::net::IpAddr>().is_ok() && port.parse::<u16>().is_ok()
                })
            })
        })
        || line.strip_prefix(SSH_CONNECT_PREFIX).is_some_and(|detail| {
            detail.rsplit_once(": ").is_some_and(|(target_port, reason)| {
                UNREACHABLE_MARKERS.contains(&reason)
                    && target_port.rsplit_once(SSH_PORT_SEPARATOR).is_some_and(|(host, port)| {
                        !host.is_empty()
                            && !host.chars().any(char::is_whitespace)
                            && port.parse::<u16>().is_ok()
                    })
            })
        })
        || line.strip_prefix(SSH_RESOLVE_PREFIX).is_some_and(|detail| {
            SSH_RESOLVE_SUFFIXES.iter().any(|&suffix| {
                detail
                    .strip_suffix(suffix)
                    .is_some_and(|host| !host.is_empty() && !host.chars().any(char::is_whitespace))
            })
        })
        || line.strip_prefix(SSH_CLOSED_PREFIX).is_some_and(|detail| {
            detail.split_once(SSH_PORT_SEPARATOR).is_some_and(|(address, port)| {
                address.parse::<std::net::IpAddr>().is_ok() && port.parse::<u16>().is_ok()
            })
        })
}

pub(crate) fn classify_connect_error(
    error: shared_errors::RemoteConnectError,
    stderr: &[u8],
) -> shared_errors::RemoteConnectError {
    use shared_errors::RemoteConnectError as Error;
    match error {
        Error::Exited { phase, code: Some(SSH_FAILURE_EXIT) } => {
            match session_connect_error(stderr, phase) {
                Some(classified) => classified,
                None => session_failed_or(
                    stderr,
                    phase,
                    Error::Exited { phase, code: Some(SSH_FAILURE_EXIT) },
                ),
            }
        }
        exited @ Error::Exited { phase: shared_errors::RemoteConnectPhase::Preparation, code } => {
            match refusal_reason(stderr) {
                Some(reason) => {
                    Error::Preparation(shared_errors::DaemonBootstrapError::ProcessRefused {
                        code,
                        reason,
                    })
                }
                None => exited,
            }
        }
        Error::Io { phase, operation: SSH_STDIN_OPERATION, source } => {
            match session_connect_error(stderr, phase) {
                Some(classified) => classified,
                None => session_failed_or(
                    stderr,
                    phase,
                    Error::Io { phase, operation: SSH_STDIN_OPERATION, source },
                ),
            }
        }
        Error::CleanupFailed { primary, cleanup } => Error::CleanupFailed {
            primary: Box::new(classify_connect_error(*primary, stderr)),
            cleanup,
        },
        other => other,
    }
}

fn refusal_reason(stderr: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stderr)
        .lines()
        .find_map(|line| {
            line.strip_prefix(shared_errors::DAEMON_BOOTSTRAP_REFUSAL_MARKER).map(|reason| {
                reason
                    .chars()
                    .filter(|character| character.is_ascii_graphic() || *character == ' ')
                    .take(REFUSAL_REASON_CHARS)
                    .collect::<String>()
                    .trim_start_matches(':')
                    .trim()
                    .to_owned()
            })
        })
        .filter(|reason| !reason.is_empty())
}

fn session_failed_or(
    stderr: &[u8],
    phase: shared_errors::RemoteConnectPhase,
    fallback: shared_errors::RemoteConnectError,
) -> shared_errors::RemoteConnectError {
    let tail = shared_errors::StderrTail::from_stderr(stderr);
    if tail.is_empty() {
        fallback
    } else {
        shared_errors::RemoteConnectError::SessionFailed { phase, tail }
    }
}

pub(crate) fn session_connect_error(
    stderr: &[u8],
    phase: shared_errors::RemoteConnectPhase,
) -> Option<shared_errors::RemoteConnectError> {
    use shared_errors::RemoteConnectError as Error;
    if String::from_utf8_lossy(stderr)
        .lines()
        .any(|line| line.trim_end_matches('\r') == HOST_KEY_CHANGED_MARKER)
    {
        return Some(Error::HostKeyChanged { phase });
    }
    match classify_session_failure(stderr) {
        SessionFailure::HostKeyUnverified => Some(Error::HostKeyUnverified { phase }),
        SessionFailure::AuthenticationFailed => Some(Error::AuthenticationRefused { phase }),
        SessionFailure::HostUnreachable => Some(Error::HostUnreachable { phase }),
        SessionFailure::SessionFailed => None,
    }
}

pub(crate) fn trusted_anchor(candidate: &Path) -> Result<(), TrustRefusal> {
    let text = candidate.to_str().ok_or(TrustRefusal { reason: TRUST_PATH_UNSUPPORTED })?;
    if !candidate.is_absolute()
        || text.len() > LOCAL_PATH_LIMIT
        || candidate
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
        || text.chars().any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(TrustRefusal { reason: TRUST_PATH_UNSUPPORTED });
    }
    if candidate == Path::new(EMPTY_KNOWN_HOSTS) {
        return Ok(());
    }
    let current_uid = rustix::process::geteuid().as_raw();
    let writable_parent = match candidate.parent() {
        Some(parent) => trusted_parent(parent, current_uid)?,
        None => false,
    };
    let metadata = match std::fs::symlink_metadata(candidate) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return if writable_parent {
                Err(TrustRefusal { reason: TRUST_MISSING })
            } else {
                Ok(())
            };
        }
        Err(_) => return Err(TrustRefusal { reason: TRUST_UNREADABLE }),
    };
    if metadata.file_type().is_symlink() {
        return Err(TrustRefusal { reason: TRUST_SYMLINK });
    }
    if !metadata.is_file() {
        return Err(TrustRefusal { reason: TRUST_NOT_A_FILE });
    }
    if metadata.uid() != current_uid {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_OWNER });
    }
    if metadata.permissions().mode() & UNTRUSTED_WRITE != 0 {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_PERMISSIONS });
    }
    if macos_acl_writable(candidate)? {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_PERMISSIONS });
    }
    if metadata.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(TrustRefusal { reason: TRUST_TOO_LARGE });
    }
    Ok(())
}

fn trusted_parent(directory: &Path, current_uid: u32) -> Result<bool, TrustRefusal> {
    match std::fs::symlink_metadata(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match directory.parent() {
            Some(parent) => trusted_parent(parent, current_uid),
            None => Err(TrustRefusal { reason: TRUST_UNREADABLE }),
        },
        _ => trusted_directory(directory, current_uid),
    }
}

fn trusted_directory(directory: &Path, current_uid: u32) -> Result<bool, TrustRefusal> {
    if let Some(parent) = directory.parent() {
        trusted_directory(parent, current_uid)?;
    }
    let metadata = std::fs::symlink_metadata(directory)
        .map_err(|_| TrustRefusal { reason: TRUST_UNREADABLE })?;
    if metadata.file_type().is_symlink() {
        if metadata.uid() != ROOT_UID {
            return Err(TrustRefusal { reason: TRUST_SYMLINK });
        }
        let resolved = std::fs::canonicalize(directory)
            .map_err(|_| TrustRefusal { reason: TRUST_UNREADABLE })?;
        return trusted_directory(&resolved, current_uid);
    }
    if !metadata.is_dir() {
        return Err(TrustRefusal { reason: TRUST_NOT_A_FILE });
    }
    if metadata.uid() != current_uid && metadata.uid() != ROOT_UID {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_OWNER });
    }
    let writable = metadata.permissions().mode() & UNTRUSTED_WRITE != 0;
    if writable && metadata.permissions().mode() & STICKY_DIRECTORY == 0 {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_PERMISSIONS });
    }
    if macos_acl_writable(directory)? {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_PERMISSIONS });
    }
    Ok(writable)
}

#[cfg(not(target_os = "macos"))]
fn macos_acl_writable(_path: &Path) -> Result<bool, TrustRefusal> {
    Ok(false)
}

#[cfg(target_os = "macos")]
fn macos_acl_writable(path: &Path) -> Result<bool, TrustRefusal> {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;

    const ACL_TYPE_EXTENDED: c_int = 0x0000_0100;
    const ACL_FIRST_ENTRY: c_int = 0;
    const ACL_NEXT_ENTRY: c_int = -1;
    const ACL_EXTENDED_ALLOW: c_int = 1;
    const ACL_WRITE_DATA: c_int = 1 << 2;
    const ACL_DELETE: c_int = 1 << 4;
    const ACL_APPEND_DATA: c_int = 1 << 5;
    const ACL_DELETE_CHILD: c_int = 1 << 6;
    const ACL_WRITE_SECURITY: c_int = 1 << 12;
    const ACL_CHANGE_OWNER: c_int = 1 << 13;

    unsafe extern "C" {
        fn acl_get_file(path: *const c_char, kind: c_int) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, entry_id: c_int, entry: *mut *mut c_void) -> c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
        fn acl_get_permset(entry: *mut c_void, permissions: *mut *mut c_void) -> c_int;
        fn acl_get_perm_np(permissions: *mut c_void, permission: c_int) -> c_int;
        fn acl_free(acl: *mut c_void) -> c_int;
    }

    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| TrustRefusal { reason: TRUST_PATH_UNSUPPORTED })?;
    let acl = unsafe { acl_get_file(path.as_ptr(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(code) if code == rustix::io::Errno::NOENT.raw_os_error() => Ok(false),
            _ => Err(TrustRefusal { reason: TRUST_UNREADABLE }),
        };
    }
    let inspection = (|| {
        let mut entry = std::ptr::null_mut();
        let mut entry_id = ACL_FIRST_ENTRY;
        loop {
            match unsafe { acl_get_entry(acl, entry_id, &mut entry) } {
                0 => {}
                -1 if std::io::Error::last_os_error().raw_os_error()
                    == Some(rustix::io::Errno::INVAL.raw_os_error()) =>
                {
                    return Ok(false);
                }
                _ => return Err(TrustRefusal { reason: TRUST_UNREADABLE }),
            }
            entry_id = ACL_NEXT_ENTRY;
            let mut tag = 0;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return Err(TrustRefusal { reason: TRUST_UNREADABLE });
            }
            if tag != ACL_EXTENDED_ALLOW {
                continue;
            }
            let mut permissions = std::ptr::null_mut();
            if unsafe { acl_get_permset(entry, &mut permissions) } != 0 {
                return Err(TrustRefusal { reason: TRUST_UNREADABLE });
            }
            for permission in [
                ACL_WRITE_DATA,
                ACL_DELETE,
                ACL_APPEND_DATA,
                ACL_DELETE_CHILD,
                ACL_WRITE_SECURITY,
                ACL_CHANGE_OWNER,
            ] {
                match unsafe { acl_get_perm_np(permissions, permission) } {
                    1 => return Ok(true),
                    0 => {}
                    _ => return Err(TrustRefusal { reason: TRUST_UNREADABLE }),
                }
            }
        }
    })();
    if unsafe { acl_free(acl) } != 0 {
        return Err(TrustRefusal { reason: TRUST_UNREADABLE });
    }
    inspection
}
