use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use shared_errors::SshHostSpecsError as Error;
use shared_types::remote_connect::{ssh_label, HOST_BYTES, USER_BYTES};
use shared_types::remote_host_specs::{
    RemoteHostSpecs, RemoteHostSpecsRequest, BYTES_PER_KIBIBYTE,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

use crate::ssh_invocation::{quote, HARDENED_SSH_ARGUMENTS};

type Result<T> = std::result::Result<T, Error>;

const SCRIPT: &str = include_str!("host_specs.sh");
pub const PROBE_LIMIT: Duration = Duration::from_secs(15);
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT_SECONDS: u64 = 10;
const READ_CHUNK: usize = 1024;
const STDOUT_LIMIT: usize = 4096;
const STDERR_LIMIT: usize = 8 * 1024;
const LOCAL_PATH_LIMIT: usize = 4096;
const MAX_KNOWN_HOSTS_BYTES: u64 = 1_048_576;
const EMPTY_KNOWN_HOSTS: &str = "/dev/null";
const TRUST_PATH_UNSUPPORTED: &str =
    "its path contains whitespace or control characters, which ssh cannot be given safely";
const TRUST_NOT_A_FILE: &str = "it is not a regular file";
const TRUST_TOO_LARGE: &str = "it exceeds its size limit";
const TRUST_UNREADABLE: &str = "it could not be inspected";
const EXECUTABLE_BITS: u32 = 0o111;
const SSH_FAILURE_EXIT: i32 = 255;
const REMOTE_EXIT_UNSUPPORTED: i32 = 70;
const HEADER: &str = "GITVANE_SPECS_V1";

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

pub struct SshHostSpecsConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub timeout: Duration,
}

struct Captured {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

pub async fn probe_host_specs(
    config: SshHostSpecsConfig,
    request: &RemoteHostSpecsRequest,
) -> Result<RemoteHostSpecs> {
    validate(&config, request)?;
    let mut child =
        command(&config, request)?.spawn().map_err(|source| io("spawn_ssh_host_specs", source))?;
    let captured = capture(&mut child, config.timeout).await?;
    if let Some(error) = failure(captured.status, &captured.stderr) {
        return Err(error);
    }
    parse(&captured.stdout)
}

async fn capture(child: &mut Child, timeout: Duration) -> Result<Captured> {
    let pipes = (child.stdout.take(), child.stderr.take());
    let (Some(stdout), Some(stderr)) = pipes else {
        return Err(reap(child, Error::SupervisorStopped).await);
    };
    let drained = tokio::time::timeout(timeout, async {
        let out = tokio::spawn(read_bounded(stdout, STDOUT_LIMIT, "read_host_specs_stdout"));
        let err = tokio::spawn(read_bounded(stderr, STDERR_LIMIT, "read_host_specs_stderr"));
        let status = child.wait().await.map_err(|source| io("wait_ssh_host_specs", source))?;
        let (stdout, stdout_truncated) = out.await.map_err(|_| Error::SupervisorStopped)??;
        let (stderr, stderr_truncated) = err.await.map_err(|_| Error::SupervisorStopped)??;
        if stdout_truncated || stderr_truncated {
            return Err(Error::OutputTooLarge);
        }
        Ok::<_, Error>(Captured { status, stdout, stderr })
    })
    .await;
    match drained {
        Ok(Ok(captured)) => Ok(captured),
        Ok(Err(error)) => Err(reap(child, error).await),
        Err(_) => Err(reap(child, Error::Timeout).await),
    }
}

async fn reap(child: &mut Child, primary: Error) -> Error {
    match tokio::time::timeout(CLEANUP_LIMIT, child.kill()).await {
        Ok(Ok(())) => primary,
        Ok(Err(source)) if source.kind() == std::io::ErrorKind::InvalidInput => primary,
        Ok(Err(source)) => io("kill_ssh_host_specs", source),
        Err(_) => Error::CleanupTimeout,
    }
}

async fn read_bounded(
    mut stream: impl AsyncRead + Unpin,
    limit: usize,
    operation: &'static str,
) -> Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut chunk = [0; READ_CHUNK];
    loop {
        let count = stream.read(&mut chunk).await.map_err(|source| io(operation, source))?;
        if count == 0 {
            return Ok((bytes, false));
        }
        bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() >= limit {
            bytes.truncate(limit);
            return Ok((bytes, true));
        }
    }
}

fn failure(status: ExitStatus, stderr: &[u8]) -> Option<Error> {
    match status.code() {
        Some(0) => None,
        Some(SSH_FAILURE_EXIT) => Some(classify_session_failure(stderr)),
        Some(REMOTE_EXIT_UNSUPPORTED) => Some(Error::UnsupportedHost),
        Some(_) | None => Some(Error::UnexpectedExit),
    }
}

fn classify_session_failure(stderr: &[u8]) -> Error {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if HOST_KEY_MARKERS.iter().any(|marker| text.contains(marker)) {
        return Error::HostKeyUnverified;
    }
    if AUTHENTICATION_MARKERS.iter().any(|marker| text.contains(marker)) {
        return Error::AuthenticationFailed;
    }
    if UNREACHABLE_MARKERS.iter().any(|marker| text.contains(marker)) {
        return Error::HostUnreachable;
    }
    Error::SessionFailed
}

fn parse(stdout: &[u8]) -> Result<RemoteHostSpecs> {
    let text = std::str::from_utf8(stdout).map_err(|_| Error::MalformedOutput)?;
    let mut lines = text.lines();
    let header = lines.next().ok_or(Error::MalformedOutput)?;
    if header != HEADER {
        return Err(Error::MalformedOutput);
    }
    let cpu_line = lines.next().ok_or(Error::MalformedOutput)?;
    let mem_line = lines.next().ok_or(Error::MalformedOutput)?;
    let kernel_line = lines.next().ok_or(Error::MalformedOutput)?;
    if lines.next().is_some() {
        return Err(Error::MalformedOutput);
    }
    let cpu_count: u32 = cpu_line.trim().parse().map_err(|_| Error::MalformedOutput)?;
    let mem_total_kib: u64 = mem_line.trim().parse().map_err(|_| Error::MalformedOutput)?;
    let total_memory_bytes =
        mem_total_kib.checked_mul(BYTES_PER_KIBIBYTE).ok_or(Error::MalformedOutput)?;
    RemoteHostSpecs::new(cpu_count, total_memory_bytes, kernel_line.trim().to_owned())
}

fn command(config: &SshHostSpecsConfig, request: &RemoteHostSpecsRequest) -> Result<Command> {
    let known_hosts = config.known_hosts.to_str().ok_or_else(|| invalid("known_hosts"))?;
    let mut command = Command::new(&config.ssh_binary);
    command.args(HARDENED_SSH_ARGUMENTS);
    command
        .arg("-o")
        .arg(format!("UserKnownHostsFile={known_hosts}"))
        .arg("-o")
        .arg(format!("ConnectTimeout={CONNECT_TIMEOUT_SECONDS}"))
        .arg("-p")
        .arg(request.port().to_string());
    if let Some(user) = request.user() {
        command.arg("-l").arg(user);
    }
    command
        .arg("--")
        .arg(request.host())
        .arg(format!("sh -c {}", quote(SCRIPT)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

fn trusted_anchor(candidate: &Path) -> Result<()> {
    let text = candidate.to_str().ok_or_else(|| unusable(TRUST_PATH_UNSUPPORTED))?;
    if !candidate.is_absolute()
        || text.len() > LOCAL_PATH_LIMIT
        || candidate
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
        || text.chars().any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(unusable(TRUST_PATH_UNSUPPORTED));
    }
    let metadata = match std::fs::metadata(candidate) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(unusable(TRUST_UNREADABLE)),
    };
    if !metadata.is_file() && candidate != Path::new(EMPTY_KNOWN_HOSTS) {
        return Err(unusable(TRUST_NOT_A_FILE));
    }
    if metadata.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(unusable(TRUST_TOO_LARGE));
    }
    Ok(())
}

fn validate(config: &SshHostSpecsConfig, request: &RemoteHostSpecsRequest) -> Result<()> {
    if !ssh_label(request.host(), HOST_BYTES) {
        return Err(invalid("host"));
    }
    if request.user().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
        return Err(invalid("user"));
    }
    if request.port() == 0 {
        return Err(invalid("port"));
    }
    if config.timeout.is_zero() || config.timeout > PROBE_LIMIT {
        return Err(invalid("timeout"));
    }
    trusted_anchor(&config.known_hosts)?;
    if !config.ssh_binary.is_absolute() || !config.ssh_binary.is_file() {
        return Err(invalid("ssh_binary"));
    }
    let metadata =
        config.ssh_binary.metadata().map_err(|source| io("inspect_ssh_binary", source))?;
    if metadata.permissions().mode() & EXECUTABLE_BITS == 0 {
        return Err(invalid("ssh_binary"));
    }
    Ok(())
}

fn invalid(field: &'static str) -> Error {
    Error::InvalidRequest { field }
}
fn unusable(reason: &'static str) -> Error {
    Error::HostTrustUnusable { reason }
}
fn io(operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { operation, source }
}
