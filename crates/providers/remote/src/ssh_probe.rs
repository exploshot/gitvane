use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use shared_errors::SshProbeError;
use shared_types::daemon_probe::{DaemonProbeIdentity, MAX_DAEMON_PROBE_BYTES};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::Cancellation;

const PROBE_LIMIT: Duration = Duration::from_secs(30);
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);
const STDERR_LIMIT: usize = 16 * 1024;
const READ_CHUNK: usize = 1024;
const HOST_LIMIT: usize = 253;
const USER_LIMIT: usize = 64;
const PATH_LIMIT: usize = 4096;
const MISSING: &[u8] = b"GITVANE_DAEMON_ABSENT_V1\n";
const PROBE_SCRIPT: &str = "if [ ! -d \"$2\" ] || [ ! -x \"$2\" ]; then exit 126; fi; if [ -L \"$1\" ]; then exit 126; fi; if [ ! -e \"$1\" ]; then printf \"GITVANE_DAEMON_ABSENT_V1\\n\"; exit 0; fi; if [ ! -f \"$1\" ] || [ ! -x \"$1\" ]; then exit 126; fi; exec \"$1\" --probe";

type ProbeResult<T> = Result<T, SshProbeError>;

pub struct SshProbeConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub remote_binary: PathBuf,
    pub timeout: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DaemonProbeState {
    Missing,
    Compatible { identity: DaemonProbeIdentity },
    ReplacementRequired { identity: DaemonProbeIdentity },
}

#[derive(Debug)]
pub struct SshProbeResult {
    pub state: DaemonProbeState,
    pub stderr: Vec<u8>,
    pub stderr_truncated: bool,
}

struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

struct Readers {
    stdout: JoinHandle<ProbeResult<Vec<u8>>>,
    stderr: JoinHandle<ProbeResult<(Vec<u8>, bool)>>,
}
impl Drop for Readers {
    fn drop(&mut self) {
        self.stdout.abort();
        self.stderr.abort();
    }
}

pub async fn probe_daemon(
    config: SshProbeConfig,
    expected: DaemonProbeIdentity,
) -> ProbeResult<SshProbeResult> {
    validate(&config)?;
    if !expected.is_valid() {
        return Err(invalid("expected_identity"));
    }
    let runtime = tokio::runtime::Handle::try_current().map_err(|_| SshProbeError::NoRuntime)?;
    let mut command = command(&config)?;
    let child = command.spawn().map_err(|source| io("spawn_ssh_probe", source))?;
    let stop = Cancellation::default();
    let _cancel = CancelOnDrop(stop.clone());
    let (sender, receiver) = oneshot::channel();
    runtime.spawn(async move {
        let result = supervise(child, stop, config.timeout, expected).await;
        let _receiver_closed = sender.send(result);
    });
    receiver.await.map_err(|_| SshProbeError::SupervisorStopped)?
}

fn command(config: &SshProbeConfig) -> ProbeResult<Command> {
    let binary = config.remote_binary.to_str().ok_or_else(|| invalid("remote_binary"))?;
    let parent = config
        .remote_binary
        .parent()
        .and_then(Path::to_str)
        .ok_or_else(|| invalid("remote_binary"))?;
    let known_hosts = config.known_hosts.to_str().ok_or_else(|| invalid("known_hosts"))?;
    let mut command = Command::new(&config.ssh_binary);
    command.args([
        "-F",
        "/dev/null",
        "-T",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "BatchMode=yes",
        "-o",
        "UpdateHostKeys=no",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ForwardX11=no",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "PermitLocalCommand=no",
        "-o",
        "RemoteCommand=none",
        "-o",
        "ForkAfterAuthentication=no",
    ]);
    command.arg("-o").arg(format!("UserKnownHostsFile={known_hosts}"));
    command.arg("-p").arg(config.port.to_string());
    if let Some(user) = &config.user {
        command.arg("-l").arg(user);
    }
    command
        .arg("--")
        .arg(&config.host)
        .arg(format!("sh -c '{PROBE_SCRIPT}' sh '{binary}' '{parent}'"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

async fn supervise(
    mut child: Child,
    stop: Cancellation,
    timeout: Duration,
    expected: DaemonProbeIdentity,
) -> ProbeResult<SshProbeResult> {
    let pipes = (child.stdout.take(), child.stderr.take());
    let (Some(stdout), Some(stderr)) = pipes else {
        reap(&mut child).await?;
        return Err(SshProbeError::SupervisorStopped);
    };
    let mut readers = Readers {
        stdout: tokio::spawn(read_stdout(stdout)),
        stderr: tokio::spawn(read_stderr(stderr)),
    };
    let mut output = None;
    let mut stdout_consumed = false;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let status: ProbeResult<ExitStatus> = loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break Err(SshProbeError::Cancelled),
            _ = &mut deadline => break Err(SshProbeError::Timeout),
            collected = &mut readers.stdout, if output.is_none() => {
                stdout_consumed = true;
                match collected {
                    Ok(Ok(bytes)) => output = Some(bytes),
                    Ok(Err(error)) => break Err(error),
                    Err(_) => break Err(SshProbeError::SupervisorStopped),
                }
            },
            result = child.wait() => break result.map_err(|source| io("wait_ssh_probe", source)),
        }
    };
    if status.is_err() {
        if let Err(error) = reap(&mut child).await {
            tokio::spawn(async move { child.wait().await });
            return Err(error);
        }
    }
    let drained = tokio::time::timeout(CLEANUP_LIMIT, async {
        let stdout = match output {
            Some(bytes) => Some(bytes),
            None if stdout_consumed => None,
            None => {
                Some((&mut readers.stdout).await.map_err(|_| SshProbeError::SupervisorStopped)??)
            }
        };
        let stderr =
            (&mut readers.stderr).await.map_err(|_| SshProbeError::SupervisorStopped)??;
        Ok::<_, SshProbeError>((stdout, stderr))
    })
    .await
    .map_err(|_| SshProbeError::CleanupTimeout)?;
    let status = status?;
    let (stdout, (stderr, stderr_truncated)) = drained?;
    if !status.success() {
        return Err(SshProbeError::Exited { code: status.code(), stderr, stderr_truncated });
    }
    let stdout = stdout.ok_or(SshProbeError::SupervisorStopped)?;
    let state = if stdout == MISSING {
        DaemonProbeState::Missing
    } else {
        let identity: DaemonProbeIdentity =
            serde_json::from_slice(&stdout).map_err(|_| SshProbeError::InvalidIdentity)?;
        if !identity.is_valid() {
            return Err(SshProbeError::InvalidIdentity);
        }
        if identity == expected {
            DaemonProbeState::Compatible { identity }
        } else {
            DaemonProbeState::ReplacementRequired { identity }
        }
    };
    Ok(SshProbeResult { state, stderr, stderr_truncated })
}

async fn reap(child: &mut Child) -> ProbeResult<()> {
    tokio::time::timeout(CLEANUP_LIMIT, child.kill())
        .await
        .map_err(|_| SshProbeError::CleanupTimeout)?
        .map_err(|source| io("kill_ssh_probe", source))
}

async fn read_stdout(mut stream: impl AsyncRead + Unpin) -> ProbeResult<Vec<u8>> {
    let mut output = Vec::new();
    let mut chunk = [0; READ_CHUNK];
    loop {
        let count =
            stream.read(&mut chunk).await.map_err(|source| io("read_probe_stdout", source))?;
        if count == 0 {
            return Ok(output);
        }
        if output.len() + count > MAX_DAEMON_PROBE_BYTES {
            return Err(SshProbeError::OutputTooLarge);
        }
        output.extend_from_slice(&chunk[..count]);
    }
}

async fn read_stderr(mut stream: impl AsyncRead + Unpin) -> ProbeResult<(Vec<u8>, bool)> {
    let mut retained = Vec::new();
    let mut truncated = false;
    let mut chunk = [0; READ_CHUNK];
    loop {
        let count =
            stream.read(&mut chunk).await.map_err(|source| io("read_probe_stderr", source))?;
        if count == 0 {
            return Ok((retained, truncated));
        }
        let overflow = retained.len().saturating_add(count).saturating_sub(STDERR_LIMIT);
        if overflow > 0 {
            retained.drain(..overflow);
            truncated = true;
        }
        retained.extend_from_slice(&chunk[..count]);
    }
}

fn validate(config: &SshProbeConfig) -> ProbeResult<()> {
    if !label(&config.host, HOST_LIMIT) {
        return Err(invalid("host"));
    }
    if config.user.as_ref().is_some_and(|user| !label(user, USER_LIMIT)) {
        return Err(invalid("user"));
    }
    if config.port == 0 {
        return Err(invalid("port"));
    }
    if config.timeout.is_zero() || config.timeout > PROBE_LIMIT {
        return Err(invalid("timeout"));
    }
    safe_path(&config.remote_binary, "remote_binary")?;
    if config.remote_binary.file_name().is_none() {
        return Err(invalid("remote_binary"));
    }
    safe_path(&config.known_hosts, "known_hosts")?;
    if !config.known_hosts.is_file() {
        return Err(invalid("known_hosts"));
    }
    if !config.ssh_binary.is_absolute() || !config.ssh_binary.is_file() {
        return Err(invalid("ssh_binary"));
    }
    let metadata =
        config.ssh_binary.metadata().map_err(|source| io("inspect_probe_binary", source))?;
    if metadata.permissions().mode() & 0o111 == 0 {
        return Err(invalid("ssh_binary"));
    }
    Ok(())
}

fn safe_path(path: &Path, field: &'static str) -> ProbeResult<()> {
    let text = path.to_str().ok_or_else(|| invalid(field))?;
    if !path.is_absolute()
        || text.len() > PATH_LIMIT
        || path.components().any(|part| matches!(part, Component::CurDir | Component::ParentDir))
        || text.bytes().any(|byte| !(byte.is_ascii_alphanumeric() || b"/._-".contains(&byte)))
    {
        return Err(invalid(field));
    }
    Ok(())
}

fn label(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && !value.starts_with('-')
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn invalid(field: &'static str) -> SshProbeError {
    SshProbeError::InvalidConfig { field }
}
fn io(operation: &'static str, source: std::io::Error) -> SshProbeError {
    SshProbeError::Io { operation, source }
}
