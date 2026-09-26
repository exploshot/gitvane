use std::path::{Component, Path};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;

pub(crate) const CLEANUP_LIMIT: Duration = Duration::from_secs(5);
pub(crate) const CONNECT_TIMEOUT_SECONDS: u64 = 10;
pub(crate) const LOCAL_PATH_LIMIT: usize = 4096;
pub(crate) const MAX_KNOWN_HOSTS_BYTES: u64 = 1_048_576;
pub(crate) const EMPTY_KNOWN_HOSTS: &str = "/dev/null";
pub(crate) const TRUST_PATH_UNSUPPORTED: &str =
    "its path contains whitespace or control characters, which ssh cannot be given safely";
pub(crate) const TRUST_NOT_A_FILE: &str = "it is not a regular file";
pub(crate) const TRUST_TOO_LARGE: &str = "it exceeds its size limit";
pub(crate) const TRUST_UNREADABLE: &str = "it could not be inspected";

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

pub(crate) async fn reap(child: &mut Child) -> ReapOutcome {
    match tokio::time::timeout(CLEANUP_LIMIT, child.kill()).await {
        Ok(Ok(())) => ReapOutcome::Killed,
        Ok(Err(source)) if source.kind() == std::io::ErrorKind::InvalidInput => ReapOutcome::Killed,
        Ok(Err(source)) => ReapOutcome::KillFailed(source),
        Err(_) => ReapOutcome::TimedOut,
    }
}

pub(crate) async fn read_bounded(
    mut stream: impl AsyncRead + Unpin,
    limit: usize,
    chunk_size: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut chunk = vec![0; chunk_size];
    let mut truncated = false;
    loop {
        let count = stream.read(&mut chunk).await?;
        if count == 0 {
            return Ok((bytes, truncated));
        }
        let retained = count.min(limit.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&chunk[..retained]);
        truncated |= bytes.len() >= limit;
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
    let metadata = match std::fs::metadata(candidate) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(TrustRefusal { reason: TRUST_UNREADABLE }),
    };
    if !metadata.is_file() && candidate != Path::new(EMPTY_KNOWN_HOSTS) {
        return Err(TrustRefusal { reason: TRUST_NOT_A_FILE });
    }
    if metadata.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(TrustRefusal { reason: TRUST_TOO_LARGE });
    }
    Ok(())
}
