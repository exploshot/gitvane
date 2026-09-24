use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use shared_errors::SshHostSpecsError as Error;
use shared_types::remote_connect::{ssh_label, HOST_BYTES, USER_BYTES};
use shared_types::remote_host_specs::{
    RemoteHostSpecs, RemoteHostSpecsRequest, BYTES_PER_KIBIBYTE,
};
use tokio::process::{Child, Command};

use crate::ssh_capture::{
    self, ReapOutcome, SessionFailure, CONNECT_TIMEOUT_SECONDS, EMPTY_KNOWN_HOSTS,
};
use crate::ssh_invocation::{quote, HARDENED_SSH_ARGUMENTS};

type Result<T> = std::result::Result<T, Error>;

const SCRIPT: &str = include_str!("host_specs.sh");
pub const PROBE_LIMIT: Duration = Duration::from_secs(15);
const READ_CHUNK: usize = 1024;
const STDOUT_LIMIT: usize = 4096;
const STDERR_LIMIT: usize = 8 * 1024;
const EXECUTABLE_BITS: u32 = 0o111;
const SSH_FAILURE_EXIT: i32 = 255;
const REMOTE_EXIT_UNSUPPORTED: i32 = 70;
const HEADER: &str = "GITVANE_SPECS_V1";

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
        let out = tokio::spawn(async move {
            ssh_capture::read_bounded(stdout, STDOUT_LIMIT, READ_CHUNK)
                .await
                .map_err(|source| io("read_host_specs_stdout", source))
        });
        let err = tokio::spawn(async move {
            ssh_capture::read_bounded(stderr, STDERR_LIMIT, READ_CHUNK)
                .await
                .map_err(|source| io("read_host_specs_stderr", source))
        });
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
    match ssh_capture::reap(child).await {
        ReapOutcome::Killed => primary,
        ReapOutcome::KillFailed(source) => io("kill_ssh_host_specs", source),
        ReapOutcome::TimedOut => Error::CleanupTimeout,
    }
}

fn failure(status: ExitStatus, stderr: &[u8]) -> Option<Error> {
    match status.code() {
        Some(0) => None,
        Some(SSH_FAILURE_EXIT) => Some(match ssh_capture::classify_session_failure(stderr) {
            SessionFailure::HostKeyUnverified => Error::HostKeyUnverified,
            SessionFailure::AuthenticationFailed => Error::AuthenticationFailed,
            SessionFailure::HostUnreachable => Error::HostUnreachable,
            SessionFailure::SessionFailed => Error::SessionFailed,
        }),
        Some(REMOTE_EXIT_UNSUPPORTED) => Some(Error::UnsupportedHost),
        Some(_) | None => Some(Error::UnexpectedExit),
    }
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
    ssh_capture::trusted_anchor(&config.known_hosts).map_err(|refusal| unusable(refusal.reason))?;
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
