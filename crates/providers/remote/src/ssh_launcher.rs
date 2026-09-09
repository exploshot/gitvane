use crate::Cancellation;
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_bootstrap::DaemonBootstrapReceipt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

const GRACE_LIMIT: Duration = Duration::from_secs(5);
const REAP_LIMIT: Duration = Duration::from_secs(5);
const PIPE_LIMIT: Duration = Duration::from_secs(5);
const OUTPUT_LIMIT: usize = 16 * 1024;
const READ_CHUNK: usize = 1024;
const HOST_LIMIT: usize = 253;
const USER_LIMIT: usize = 64;
const PATH_LIMIT: usize = 4096;
type Result<T> = std::result::Result<T, Error>;

pub struct SshLauncherConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub graceful_timeout: Duration,
}
pub struct SshLauncherOutput {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}
pub struct SshLauncherExit {
    pub code: Option<i32>,
    pub stdout: SshLauncherOutput,
    pub stderr: SshLauncherOutput,
}
#[derive(Clone)]
enum State {
    Running,
    Exited(Option<i32>),
    Failed,
}
pub struct SshDaemonLauncher {
    stop: Cancellation,
    state: watch::Receiver<State>,
    supervisor: Option<JoinHandle<Result<SshLauncherExit>>>,
    shutdown_limit: Duration,
}
impl SshDaemonLauncher {
    pub fn start(config: SshLauncherConfig, receipt: &DaemonBootstrapReceipt) -> Result<Self> {
        validate(&config)?;
        safe_path(Path::new(receipt.executable_path()), "executable")?;
        safe_path(Path::new(receipt.runtime_directory()), "runtime")?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|error| io(Phase::Launch, "runtime", std::io::Error::other(error)))?;
        let mut command = command(&config, receipt)?;
        let child = command.spawn().map_err(|error| io(Phase::Launch, "spawn_launcher", error))?;
        let stop = Cancellation::default();
        let (sender, state) = watch::channel(State::Running);
        let worker_stop = stop.clone();
        let supervisor =
            runtime.spawn(supervise(child, worker_stop, sender, config.graceful_timeout));
        Ok(Self {
            stop,
            state,
            supervisor: Some(supervisor),
            shutdown_limit: config.graceful_timeout + REAP_LIMIT + PIPE_LIMIT,
        })
    }
    pub fn is_running(&self) -> bool {
        matches!(*self.state.borrow(), State::Running)
    }
    pub async fn wait_for_exit(&mut self) -> Result<Option<i32>> {
        loop {
            match self.state.borrow().clone() {
                State::Exited(code) => return Ok(code),
                State::Failed => return Err(Error::SupervisorStopped),
                State::Running => {}
            }
            self.state.changed().await.map_err(|_| Error::SupervisorStopped)?;
        }
    }
    pub async fn shutdown(mut self) -> Result<SshLauncherExit> {
        self.stop.request();
        let mut supervisor = self.supervisor.take().ok_or(Error::SupervisorStopped)?;
        match tokio::time::timeout(self.shutdown_limit, &mut supervisor).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Error::SupervisorStopped),
            Err(_) => Err(Error::Timeout { phase: Phase::Shutdown }),
        }
    }
}
impl Drop for SshDaemonLauncher {
    fn drop(&mut self) {
        self.stop.request();
    }
}

#[derive(Clone, Copy)]
enum Stream {
    Stdout,
    Stderr,
}
type Reader = (Stream, Result<SshLauncherOutput>);
async fn supervise(
    mut child: tokio::process::Child,
    stop: Cancellation,
    state: watch::Sender<State>,
    grace: Duration,
) -> Result<SshLauncherExit> {
    let mut failure = None;
    let mut readers = JoinSet::<Reader>::new();
    let mut stdout = None;
    let mut stderr = None;
    let input = child.stdin.take();
    match child.stdout.take() {
        Some(pipe) => {
            readers.spawn(async move { (Stream::Stdout, read_output(pipe).await) });
        }
        None => append(&mut failure, Error::SupervisorStopped),
    }
    match child.stderr.take() {
        Some(pipe) => {
            readers.spawn(async move { (Stream::Stderr, read_output(pipe).await) });
        }
        None => append(&mut failure, Error::SupervisorStopped),
    }
    if input.is_none() {
        append(&mut failure, Error::SupervisorStopped);
    }
    let initial = if failure.is_some() {
        None
    } else {
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break None,
                status = child.wait() => break Some(status),
                completed = readers.join_next(), if !readers.is_empty() => {
                    if let Err(error) = collect(completed, &mut stdout, &mut stderr) {
                        append(&mut failure, error);
                        break None;
                    }
                }
            }
        }
    };
    drop(input);
    let status = match initial {
        Some(status) => status,
        None => match tokio::time::timeout(grace, child.wait()).await {
            Ok(status) => status,
            Err(_) => {
                append(&mut failure, Error::Timeout { phase: Phase::Shutdown });
                if let Err(error) = child.start_kill() {
                    append(&mut failure, io(Phase::Shutdown, "kill_launcher", error));
                }
                child.wait().await
            }
        },
    };
    let code = match status {
        Ok(status) => {
            state.send_replace(State::Exited(status.code()));
            if !status.success() {
                append(&mut failure, Error::Exited { phase: Phase::Launch, code: status.code() });
            }
            status.code()
        }
        Err(error) => {
            append(&mut failure, io(Phase::Shutdown, "wait_launcher", error));
            if let Err(error) = child.start_kill() {
                append(&mut failure, io(Phase::Shutdown, "kill_after_wait_error", error));
            }
            match child.wait().await {
                Ok(status) => {
                    state.send_replace(State::Exited(status.code()));
                    status.code()
                }
                Err(error) => {
                    state.send_replace(State::Failed);
                    append(&mut failure, io(Phase::Shutdown, "reap_after_wait_error", error));
                    None
                }
            }
        }
    };
    let drained = tokio::time::timeout(PIPE_LIMIT, async {
        while !readers.is_empty() {
            collect(readers.join_next().await, &mut stdout, &mut stderr)?;
        }
        Ok(())
    })
    .await;
    match drained {
        Ok(Ok(())) => {}
        Ok(Err(error)) => append(&mut failure, error),
        Err(_) => append(&mut failure, Error::Timeout { phase: Phase::Shutdown }),
    }
    readers.abort_all();
    while readers.join_next().await.is_some() {}
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(SshLauncherExit {
        code,
        stdout: stdout.ok_or(Error::SupervisorStopped)?,
        stderr: stderr.ok_or(Error::SupervisorStopped)?,
    })
}
fn collect(
    completed: Option<std::result::Result<Reader, tokio::task::JoinError>>,
    stdout: &mut Option<SshLauncherOutput>,
    stderr: &mut Option<SshLauncherOutput>,
) -> Result<()> {
    let (stream, result) =
        completed.ok_or(Error::SupervisorStopped)?.map_err(|_| Error::SupervisorStopped)?;
    let output = result?;
    match stream {
        Stream::Stdout => {
            *stdout = Some(output);
        }
        Stream::Stderr => {
            *stderr = Some(output);
        }
    }
    Ok(())
}
async fn read_output(mut pipe: impl AsyncRead + Unpin) -> Result<SshLauncherOutput> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut chunk = [0; READ_CHUNK];
    loop {
        let count = pipe
            .read(&mut chunk)
            .await
            .map_err(|error| io(Phase::Launch, "read_launcher_output", error))?;
        if count == 0 {
            return Ok(SshLauncherOutput { bytes, truncated });
        }
        let overflow = bytes.len().saturating_add(count).saturating_sub(OUTPUT_LIMIT);
        if overflow > 0 {
            bytes.drain(..overflow);
            truncated = true;
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}
fn append(failure: &mut Option<Error>, next: Error) {
    *failure = Some(match failure.take() {
        Some(primary) => {
            Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(next) }
        }
        None => next,
    });
}
fn command(config: &SshLauncherConfig, receipt: &DaemonBootstrapReceipt) -> Result<Command> {
    let known_hosts = config.known_hosts.to_str().ok_or_else(|| invalid("known_hosts"))?;
    let mut command = Command::new(&config.ssh_binary);
    command
        .args([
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
        ])
        .arg("-o")
        .arg(format!("UserKnownHostsFile={known_hosts}"))
        .arg("-p")
        .arg(config.port.to_string());
    if let Some(user) = &config.user {
        command.arg("-l").arg(user);
    }
    command
        .arg("--")
        .arg(&config.host)
        .arg(format!(
            "exec '{}' --serve-owned '{}'",
            receipt.executable_path(),
            receipt.runtime_directory()
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}
fn validate(config: &SshLauncherConfig) -> Result<()> {
    if !label(&config.host, HOST_LIMIT) {
        return Err(invalid("host"));
    }
    if config.user.as_ref().is_some_and(|user| !label(user, USER_LIMIT)) {
        return Err(invalid("user"));
    }
    if config.port == 0 {
        return Err(invalid("port"));
    }
    if config.graceful_timeout.is_zero() || config.graceful_timeout > GRACE_LIMIT {
        return Err(invalid("graceful_timeout"));
    }
    safe_path(&config.known_hosts, "known_hosts")?;
    if !config.known_hosts.is_file() {
        return Err(invalid("known_hosts"));
    }
    if !config.ssh_binary.is_absolute() || !config.ssh_binary.is_file() {
        return Err(invalid("ssh_binary"));
    }
    let metadata =
        config.ssh_binary.metadata().map_err(|error| io(Phase::Launch, "inspect_ssh", error))?;
    if metadata.permissions().mode() & 0o111 == 0 {
        return Err(invalid("ssh_binary"));
    }
    Ok(())
}
fn safe_path(path: &Path, field: &'static str) -> Result<()> {
    let value = path.to_str().ok_or_else(|| invalid(field))?;
    if !value.starts_with('/')
        || value.len() <= 1
        || value.len() > PATH_LIMIT
        || value.bytes().any(|byte| !(byte.is_ascii_alphanumeric() || b"/._-".contains(&byte)))
        || value[1..].split('/').any(|part| part.is_empty() || part == "." || part == "..")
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
fn invalid(field: &'static str) -> Error {
    Error::InvalidIntent { field }
}
fn io(phase: Phase, operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { phase, operation, source }
}
