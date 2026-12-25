use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use shared_errors::SshHostSpecsError as Error;
use shared_types::remote_host_specs::{
    BYTES_PER_KIBIBYTE, RemoteHostSpecs, RemoteHostSpecsRequest,
};
use tokio::process::{Child, Command};

use crate::ssh_capture::{self, CaptureFailure, CapturedOutput, ReapOutcome, SessionFailure};
use crate::ssh_invocation::{self, SshInvocationError, quote};
use crate::ssh_spawn::spawn_with_retry_async;

type Result<T> = std::result::Result<T, Error>;

const SCRIPT: &str = include_str!("host_specs.sh");
pub const PROBE_LIMIT: Duration = Duration::from_secs(15);
const READ_CHUNK: usize = 1024;
const STDOUT_LIMIT: usize = 4096;
const STDERR_LIMIT: usize = 8 * 1024;
const SSH_FAILURE_EXIT: i32 = 255;
const REMOTE_EXIT_UNSUPPORTED: i32 = 70;
const HEADER: &str = "GITVANE_SPECS_V1";

pub struct SshHostSpecsConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub timeout: Duration,
}

pub async fn probe_host_specs(
    config: SshHostSpecsConfig,
    request: &RemoteHostSpecsRequest,
) -> Result<RemoteHostSpecs> {
    validate(&config, request)?;
    let mut command = command(&config, request)?;
    let mut child = spawn_with_retry_async(|| command.spawn())
        .await
        .map_err(|source| io("spawn_ssh_host_specs", source))?;
    let captured = capture(&mut child, config.timeout).await?;
    if let Some(error) = failure(captured.status, &captured.stderr, request.host()) {
        return Err(error);
    }
    parse(&captured.stdout)
}

async fn capture(child: &mut Child, timeout: Duration) -> Result<CapturedOutput> {
    let pipes = (child.stdout.take(), child.stderr.take());
    let (Some(stdout), Some(stderr)) = pipes else {
        return Err(reap(child, Error::SupervisorStopped).await);
    };
    let drained = ssh_capture::capture_child(
        child,
        stdout,
        stderr,
        STDOUT_LIMIT,
        STDERR_LIMIT,
        READ_CHUNK,
        timeout,
    )
    .await;
    match drained {
        Ok(captured) if captured.stdout_truncated || captured.stderr_truncated => {
            Err(Error::OutputTooLarge)
        }
        Ok(captured) => Ok(captured),
        Err(failure) => {
            let error = match failure {
                CaptureFailure::Wait(source) => io("wait_ssh_host_specs", source),
                CaptureFailure::Stdout(source) => io("read_host_specs_stdout", source),
                CaptureFailure::Stderr(source) => io("read_host_specs_stderr", source),
                CaptureFailure::Timeout => Error::Timeout,
                CaptureFailure::Incomplete => Error::CleanupTimeout,
            };
            Err(reap(child, error).await)
        }
    }
}

async fn reap(child: &mut Child, primary: Error) -> Error {
    match ssh_capture::reap(child).await {
        ReapOutcome::Killed => primary,
        ReapOutcome::KillFailed(source) => io("kill_ssh_host_specs", source),
        ReapOutcome::TimedOut => Error::CleanupTimeout,
    }
}

fn failure(status: ExitStatus, stderr: &[u8], host: &str) -> Option<Error> {
    match status.code() {
        Some(0) => None,
        Some(SSH_FAILURE_EXIT) => Some(match ssh_capture::classify_session_failure(stderr) {
            SessionFailure::HostKeyUnverified => Error::HostKeyUnverified,
            SessionFailure::AuthenticationFailed => Error::AuthenticationFailed,
            SessionFailure::HostUnreachable => Error::HostUnreachable {
                hint: shared_errors::local_network_hint(
                    host,
                    shared_errors::TransportCause::Unreachable,
                ),
            },
            SessionFailure::SessionFailed => {
                Error::SessionFailed { tail: shared_errors::StderrTail::from_stderr(stderr) }
            }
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
    let mut command =
        ssh_invocation::command(&config.ssh_binary, request.port(), request.user(), request.host());
    command.arg(format!("sh -c {}", quote(SCRIPT)));
    Ok(command)
}

fn validate(config: &SshHostSpecsConfig, request: &RemoteHostSpecsRequest) -> Result<()> {
    ssh_invocation::validate(
        request.host(),
        request.user(),
        config.timeout,
        PROBE_LIMIT,
        &config.known_hosts,
        &config.ssh_binary,
    )
    .map_err(invocation_error)
}

fn invocation_error(error: SshInvocationError) -> Error {
    match error {
        SshInvocationError::InvalidRequest { field } => invalid(field),
        SshInvocationError::HostTrustUnusable { reason } => unusable(reason),
        SshInvocationError::Io { operation, source } => io(operation, source),
    }
}

fn invalid(field: &'static str) -> Error {
    Error::InvalidRequest { field }
}
fn unusable(reason: &'static str) -> Error {
    Error::HostTrustUnusable { reason }
}
fn io(operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { operation, source: std::sync::Arc::new(source) }
}
