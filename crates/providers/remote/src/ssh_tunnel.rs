use crate::ssh_capture;
use crate::ssh_tail::SshStderrTail;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use shared_errors::{RemoteConnectError, RemoteConnectPhase, SshTunnelError};
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES, ssh_label, valid_ssh_host};
use shared_types::remote_path::is_valid_ssh_absolute_path;
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::ssh_invocation::{add_liveness_options, add_pinned_host, add_port};

const TUNNEL_FAILURE_PHASE: RemoteConnectPhase = RemoteConnectPhase::Tunnel;
const STARTUP_LIMIT: Duration = Duration::from_secs(30);
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);
const REAP_LIMIT: Duration = Duration::from_secs(4);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const STDERR_LIMIT: usize = 16 * 1024;
const READ_CHUNK: usize = 1024;
const SOCKET_PATH_LIMIT: usize = 103;
const SOCKET_NAME: &str = "s";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_SOCKET_MODE: u32 = 0o600;

pub struct SshTunnelConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub pinned_host: Option<String>,
    pub pinned_proxy_command: Option<String>,
    pub pinned_proxy_jump: Option<String>,
    pub remote_socket: PathBuf,
    pub startup_timeout: Duration,
}

pub struct SshTunnelExit {
    pub code: Option<i32>,
    pub stderr: Vec<u8>,
    pub stderr_truncated: bool,
}

#[derive(Clone)]
enum ProcessState {
    Running,
    Exited(Option<i32>),
    Failed,
}
type Supervisor = JoinHandle<Result<SshTunnelExit, SshTunnelError>>;

fn classify_tunnel_failure(primary: SshTunnelError, stderr: &[u8]) -> RemoteConnectError {
    match primary {
        SshTunnelError::Exited { code: Some(ssh_capture::SSH_FAILURE_EXIT) } => {
            match ssh_capture::session_connect_error(stderr, TUNNEL_FAILURE_PHASE) {
                Some(classified) => classified,
                None => SshTunnelError::Exited { code: Some(ssh_capture::SSH_FAILURE_EXIT) }.into(),
            }
        }
        other => other.into(),
    }
}

pub struct SshTunnel {
    shutdown: Option<oneshot::Sender<()>>,
    supervisor: Option<Supervisor>,
    state: watch::Receiver<ProcessState>,
    diagnostics: watch::Receiver<SshStderrTail>,
    socket: PathBuf,
}

impl SshTunnel {
    pub async fn open(config: SshTunnelConfig) -> Result<(Self, UnixStream), SshTunnelError> {
        let mut tunnel = Self::launch(&config).await?;
        match tunnel.forwarding_stream(config.startup_timeout).await {
            Ok(stream) => Ok((tunnel, stream)),
            Err(error) => {
                tunnel.shutdown().await?;
                Err(error)
            }
        }
    }

    pub async fn open_owned(
        config: SshTunnelConfig,
    ) -> Result<(Self, UnixStream), shared_errors::RemoteConnectError> {
        let mut tunnel = Self::launch(&config).await?;
        match tunnel.forwarding_stream(config.startup_timeout).await {
            Ok(stream) => Ok((tunnel, stream)),
            Err(primary) => {
                let diagnostics = tunnel.diagnostics.clone();
                match tunnel.shutdown().await {
                    Ok(exit) => Err(classify_tunnel_failure(primary, &exit.stderr)),
                    Err(cleanup) => Err(RemoteConnectError::CleanupFailed {
                        primary: Box::new(classify_tunnel_failure(
                            primary,
                            diagnostics.borrow().bytes.as_slice(),
                        )),
                        cleanup: Box::new(cleanup.into()),
                    }),
                }
            }
        }
    }

    async fn launch(config: &SshTunnelConfig) -> Result<Self, SshTunnelError> {
        validate(config)?;
        tokio::runtime::Handle::try_current().map_err(|_| SshTunnelError::NoRuntime)?;
        let directory = tempfile::Builder::new()
            .prefix("gv-")
            .permissions(std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
            .tempdir()
            .map_err(|source| io("create_private_directory", source))?;
        let metadata = directory
            .path()
            .symlink_metadata()
            .map_err(|source| io("inspect_private_directory", source))?;
        if metadata.mode() & 0o777 != PRIVATE_DIRECTORY_MODE
            || metadata.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(invalid("local_directory"));
        }
        let socket = directory.path().join(SOCKET_NAME);
        let local = socket.to_str().ok_or_else(|| invalid("local_socket"))?;
        if local.len() > SOCKET_PATH_LIMIT
            || local.contains(':')
            || local.chars().any(char::is_whitespace)
        {
            return Err(invalid("local_socket"));
        }
        let remote = config.remote_socket.to_str().ok_or_else(|| invalid("remote_socket"))?;
        let mut command =
            Command::from(shared_types::child_environment::command(&config.ssh_binary));
        command.args([
            "-N",
            "-T",
            "-o",
            "UpdateHostKeys=no",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ControlMaster=no",
            "-o",
            "ControlPath=none",
            "-o",
            "PermitLocalCommand=no",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ForwardX11=no",
            "-o",
            "RemoteCommand=none",
            "-o",
            "ForkAfterAuthentication=no",
            "-o",
            "StreamLocalBindMask=0177",
            "-o",
            "StreamLocalBindUnlink=no",
        ]);
        add_liveness_options(&mut command);
        add_port(&mut command, config.port);
        if let Some(host) = &config.pinned_host {
            add_pinned_host(
                &mut command,
                host,
                config.pinned_proxy_command.as_deref(),
                config.pinned_proxy_jump.as_deref(),
            );
        }
        command.arg("-L").arg(format!("{local}:{remote}"));
        if let Some(user) = &config.user {
            command.arg("-l").arg(user);
        }
        command
            .arg("--")
            .arg(&config.host)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = crate::ssh_spawn::spawn_with_retry_async(|| command.spawn())
            .await
            .map_err(|source| io("spawn_ssh", source))?;
        let stderr = match child.stderr.take() {
            Some(stderr) => stderr,
            None => {
                child.kill().await.map_err(|source| io("kill_ssh_without_stderr", source))?;
                return Err(SshTunnelError::SupervisorStopped);
            }
        };
        let (shutdown, mut requested) = oneshot::channel();
        let (state_sender, state) = watch::channel(ProcessState::Running);
        let (diagnostic_sender, diagnostics) = watch::channel(SshStderrTail::default());
        let supervisor = tokio::spawn(async move {
            let mut reader = tokio::spawn(read_stderr(stderr, diagnostic_sender));
            let status = tokio::select! {
                result = child.wait() => result.map_err(|source| io("wait_ssh", source)),
                _ = &mut requested => {
                    let kill_error = child.start_kill().err();
                    let exited = tokio::time::timeout(REAP_LIMIT, child.wait()).await;
                    match (exited, kill_error) {
                        (Ok(Ok(_)), Some(source)) => Err(io("kill_ssh", source)),
                        (Ok(Ok(status)), None) => Ok(status),
                        (Ok(Err(cleanup)), Some(kill)) => Err(SshTunnelError::KillAndCleanupFailed {
                            kill,
                            cleanup: Box::new(io("wait_ssh", cleanup)),
                        }),
                        (Ok(Err(source)), None) => Err(io("wait_ssh", source)),
                        (Err(_), Some(kill)) => Err(SshTunnelError::KillAndCleanupFailed {
                            kill,
                            cleanup: Box::new(SshTunnelError::CleanupTimeout),
                        }),
                        (Err(_), None) => Err(SshTunnelError::CleanupTimeout),
                    }
                }
            };
            let result = match status {
                Ok(status) => {
                    state_sender.send_replace(ProcessState::Exited(status.code()));
                    match tokio::time::timeout(CLEANUP_LIMIT, &mut reader).await {
                        Ok(Ok(Ok((stderr, stderr_truncated)))) => {
                            Ok(SshTunnelExit { code: status.code(), stderr, stderr_truncated })
                        }
                        Ok(Ok(Err(error))) => Err(error),
                        Ok(Err(_)) => Err(SshTunnelError::SupervisorStopped),
                        Err(_) => {
                            reader.abort();
                            Err(SshTunnelError::CleanupTimeout)
                        }
                    }
                }
                Err(error) => {
                    state_sender.send_replace(ProcessState::Failed);
                    reader.abort();
                    Err(error)
                }
            };
            if matches!(*state_sender.borrow(), ProcessState::Failed) {
                let _retained_directory = directory.keep();
            } else {
                drop(directory);
            }
            result
        });
        Ok(Self {
            shutdown: Some(shutdown),
            supervisor: Some(supervisor),
            state,
            diagnostics,
            socket,
        })
    }

    pub fn local_socket(&self) -> &Path {
        &self.socket
    }

    pub fn is_running(&self) -> bool {
        matches!(*self.state.borrow(), ProcessState::Running)
    }

    pub fn stderr_tail(&self) -> SshStderrTail {
        self.diagnostics.borrow().clone()
    }

    pub fn exit_code(&self) -> Option<i32> {
        match *self.state.borrow() {
            ProcessState::Exited(code) => code,
            ProcessState::Running | ProcessState::Failed => None,
        }
    }

    async fn forwarding_stream(&mut self, timeout: Duration) -> Result<UnixStream, SshTunnelError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.state.borrow().clone() {
                ProcessState::Running => {}
                ProcessState::Exited(code) => return Err(SshTunnelError::Exited { code }),
                ProcessState::Failed => return Err(SshTunnelError::SupervisorStopped),
            }
            match self.socket.symlink_metadata() {
                Ok(metadata) => {
                    if !metadata.file_type().is_socket()
                        || metadata.permissions().mode() & 0o777 != PRIVATE_SOCKET_MODE
                        || metadata.uid() != rustix::process::geteuid().as_raw()
                    {
                        return Err(invalid("forwarding_socket"));
                    }
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    let connection =
                        tokio::time::timeout(remaining, UnixStream::connect(&self.socket))
                            .await
                            .map_err(|_| SshTunnelError::StartTimeout)?;
                    match connection {
                        Ok(stream) if self.is_running() => return Ok(stream),
                        Ok(_) => return Err(SshTunnelError::SupervisorStopped),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(source) => return Err(io("connect_forwarding_socket", source)),
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(io("inspect_forwarding_socket", source)),
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(SshTunnelError::StartTimeout);
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    pub async fn shutdown(mut self) -> Result<SshTunnelExit, SshTunnelError> {
        self.request_shutdown();
        let mut supervisor = self.supervisor.take().ok_or(SshTunnelError::SupervisorStopped)?;
        match tokio::time::timeout(CLEANUP_LIMIT, &mut supervisor).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(SshTunnelError::SupervisorStopped),
            Err(_) => Err(SshTunnelError::CleanupTimeout),
        }
    }

    fn request_shutdown(&mut self) {
        if let Some(sender) = self.shutdown.take() {
            let _already_finished = sender.send(());
        }
    }
}
impl Drop for SshTunnel {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

async fn read_stderr(
    mut stderr: tokio::process::ChildStderr,
    diagnostics: watch::Sender<SshStderrTail>,
) -> Result<(Vec<u8>, bool), SshTunnelError> {
    let mut retained = SshStderrTail::default();
    let mut chunk = [0; READ_CHUNK];
    loop {
        let count =
            stderr.read(&mut chunk).await.map_err(|source| io("read_ssh_stderr", source))?;
        if count == 0 {
            return Ok((retained.bytes, retained.truncated));
        }
        retained.retain(&chunk[..count], STDERR_LIMIT);
        diagnostics.send_replace(retained.clone());
    }
}

fn validate(config: &SshTunnelConfig) -> Result<(), SshTunnelError> {
    if config.pinned_host.as_deref().is_some_and(|host| !valid_ssh_host(host)) {
        return Err(invalid("pinned_host"));
    }
    if !ssh_label(&config.host, HOST_BYTES) {
        return Err(invalid("host"));
    }
    if config.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
        return Err(invalid("user"));
    }
    if config.startup_timeout.is_zero() || config.startup_timeout > STARTUP_LIMIT {
        return Err(invalid("startup_timeout"));
    }
    safe_path(&config.remote_socket, "remote_socket")?;
    if config.remote_socket.as_os_str().len() > SOCKET_PATH_LIMIT {
        return Err(invalid("remote_socket"));
    }
    ssh_capture::trusted_anchor(&config.known_hosts).map_err(|_| invalid("known_hosts"))?;
    if !config.ssh_binary.is_absolute() || !config.ssh_binary.is_file() {
        return Err(invalid("ssh_binary"));
    }
    let metadata =
        config.ssh_binary.metadata().map_err(|source| io("inspect_ssh_binary", source))?;
    if metadata.mode() & 0o111 == 0 {
        return Err(invalid("ssh_binary"));
    }
    Ok(())
}
fn safe_path(path: &Path, field: &'static str) -> Result<(), SshTunnelError> {
    let text = path.to_str().ok_or_else(|| invalid(field))?;
    if !is_valid_ssh_absolute_path(text) {
        return Err(invalid(field));
    }
    Ok(())
}
fn invalid(field: &'static str) -> SshTunnelError {
    SshTunnelError::InvalidConfig { field }
}
fn io(operation: &'static str, source: std::io::Error) -> SshTunnelError {
    SshTunnelError::Io { operation, source }
}
