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
pub(crate) const TRUST_SYMLINK: &str = "it is a symbolic link";
pub(crate) const TRUST_UNSAFE_OWNER: &str = "it is not owned by the current user";
pub(crate) const TRUST_UNSAFE_PERMISSIONS: &str = "it is writable by other users";

const UNTRUSTED_WRITE: u32 = 0o022;
const STICKY_DIRECTORY: u32 = 0o1000;
const ROOT_UID: u32 = 0;

const HOST_KEY_MARKERS: [&str; 3] = [
    "host key verification failed",
    "remote host identification has changed",
    "no matching host key",
];
const AUTHENTICATION_MARKERS: [&str; 4] = [
    "permission denied",
    "too many authentication failures",
    "no supported authentication methods",
    "authentications that can continue",
];
const UNREACHABLE_MARKERS: [&str; 8] = [
    "could not resolve hostname",
    "name or service not known",
    "connection refused",
    "connection timed out",
    "connection closed by remote host",
    "no route to host",
    "network is unreachable",
    "operation timed out",
];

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
    *truncated |= bytes.len() >= limit;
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
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if HOST_KEY_MARKERS.iter().any(|marker| text.contains(marker)) {
        return SessionFailure::HostKeyUnverified;
    }
    if AUTHENTICATION_MARKERS.iter().any(|marker| text.contains(marker)) {
        return SessionFailure::AuthenticationFailed;
    }
    if UNREACHABLE_MARKERS.iter().any(|marker| text.contains(marker)) {
        return SessionFailure::HostUnreachable;
    }
    SessionFailure::SessionFailed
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
    if let Some(parent) = candidate.parent() {
        trusted_directory(parent, current_uid)?;
    }
    let metadata = match std::fs::symlink_metadata(candidate) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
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
    if metadata.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(TrustRefusal { reason: TRUST_TOO_LARGE });
    }
    Ok(())
}

fn trusted_directory(directory: &Path, current_uid: u32) -> Result<(), TrustRefusal> {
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
    if metadata.permissions().mode() & UNTRUSTED_WRITE != 0
        && metadata.permissions().mode() & STICKY_DIRECTORY == 0
    {
        return Err(TrustRefusal { reason: TRUST_UNSAFE_PERMISSIONS });
    }
    Ok(())
}
