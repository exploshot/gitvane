use crate::Cancellation;
use crate::ssh_invocation::{HARDENED_SSH_ARGUMENTS, add_pinned_host, add_port};
use crate::ssh_spawn::spawn_with_retry;
use crate::ssh_tail::SshStderrTail;
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_bootstrap::DaemonBootstrapReceipt;
use shared_types::remote_connect::{HOST_BYTES, USER_BYTES, ssh_label, valid_ssh_host};
use shared_types::remote_path::is_valid_ssh_absolute_path;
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
const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const LINUX_RESOURCE_DIRECTORY: &str = "/usr/lib/GitVane";
const APPARMOR_ENABLED: &str = "/sys/module/apparmor/parameters/enabled";
const APPARMOR_PROFILES: &str = "/sys/kernel/security/apparmor/profiles";
const APPARMOR_PROFILE: &str = "gitvane";
pub const APPARMOR_PROFILE_LABEL: &str = "gitvane (enforce)";
const APPARMOR_EXEC: &str = "/usr/bin/aa-exec";
pub const APPARMOR_REQUIRED_ENV: &str = "GITVANE_REQUIRED_APPARMOR_PROFILE";
pub const APPARMOR_REFUSAL_MARKER: &str = "GITVANE_APPARMOR_PROFILE_UNAVAILABLE";
pub const APPARMOR_REFUSAL_EXIT: i32 = 93;
pub const DAEMON_READY_NONCE_ENV: &str = "GITVANE_READY_NONCE";
pub const DAEMON_READY_NONCE_HEX_BYTES: usize = 32;
const DAEMON_READY_NONCE_BYTES: usize = DAEMON_READY_NONCE_HEX_BYTES / 2;
pub const DAEMON_READY_LINE: &[u8] = b"GitVane daemon ready\n";
type Result<T> = std::result::Result<T, Error>;

pub fn daemon_ready_line(nonce: &str) -> Vec<u8> {
    let mut line = DAEMON_READY_LINE[..DAEMON_READY_LINE.len() - 1].to_vec();
    line.push(b' ');
    line.extend_from_slice(nonce.as_bytes());
    line.push(b'\n');
    line
}

pub struct SshLauncherConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub pinned_host: Option<String>,
    pub pinned_proxy_command: Option<String>,
    pub pinned_proxy_jump: Option<String>,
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
    ProfileUnavailable,
    Failed,
}
pub struct SshDaemonLauncher {
    stop: Cancellation,
    state: watch::Receiver<State>,
    ready: watch::Receiver<bool>,
    stderr: watch::Receiver<SshStderrTail>,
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
        let mut nonce = [0; DAEMON_READY_NONCE_BYTES];
        getrandom::fill(&mut nonce)
            .map_err(|_| io(Phase::Launch, "ready_nonce", std::io::ErrorKind::Other.into()))?;
        let nonce: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
        let ready_line = daemon_ready_line(&nonce);
        let profile_refusal = format!("{APPARMOR_REFUSAL_MARKER} {nonce}").into_bytes();
        let mut command = command(&config, receipt, &nonce)?;
        let child = spawn_with_retry(|| command.spawn())
            .map_err(|error| io(Phase::Launch, "spawn_launcher", error))?;
        let stop = Cancellation::default();
        let (sender, state) = watch::channel(State::Running);
        let (ready_sender, ready) = watch::channel(false);
        let (stderr_sender, stderr) = watch::channel(SshStderrTail::default());
        let worker_stop = stop.clone();
        let supervisor = runtime.spawn(supervise(
            child,
            worker_stop,
            sender,
            (ready_sender, ready_line),
            profile_refusal,
            stderr_sender,
            config.graceful_timeout,
        ));
        Ok(Self {
            stop,
            state,
            ready,
            stderr,
            supervisor: Some(supervisor),
            shutdown_limit: config.graceful_timeout + REAP_LIMIT + PIPE_LIMIT,
        })
    }
    pub fn is_running(&self) -> bool {
        matches!(*self.state.borrow(), State::Running)
    }
    pub fn exit_code(&self) -> Option<i32> {
        match *self.state.borrow() {
            State::Exited(code) => code,
            State::Running | State::ProfileUnavailable | State::Failed => None,
        }
    }
    pub fn stderr_tail(&self) -> SshStderrTail {
        self.stderr.borrow().clone()
    }
    pub async fn wait_for_exit(&mut self) -> Result<Option<i32>> {
        loop {
            match self.state.borrow().clone() {
                State::Exited(code) => return Ok(code),
                State::ProfileUnavailable => {
                    return Err(Error::AppArmorProfileUnavailable { profile: APPARMOR_PROFILE });
                }
                State::Failed => return Err(Error::SupervisorStopped),
                State::Running => {}
            }
            self.state.changed().await.map_err(|_| Error::SupervisorStopped)?;
        }
    }
    pub(crate) async fn wait_ready(&mut self) -> Result<()> {
        let mut ready_open = true;
        loop {
            match self.state.borrow().clone() {
                State::Exited(code) => return Err(Error::Exited { phase: Phase::Launch, code }),
                State::ProfileUnavailable => {
                    return Err(Error::AppArmorProfileUnavailable { profile: APPARMOR_PROFILE });
                }
                State::Failed => return Err(Error::SupervisorStopped),
                State::Running => {}
            }
            if *self.ready.borrow() {
                return Ok(());
            }
            tokio::select! {
                result = self.ready.changed(), if ready_open => {
                    ready_open = result.is_ok();
                },
                result = self.state.changed() => {
                    if result.is_err() && matches!(*self.state.borrow(), State::Running) {
                        return Err(Error::SupervisorStopped);
                    }
                },
            }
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
type Reader = (Stream, Result<(SshLauncherOutput, bool)>);
async fn supervise(
    mut child: tokio::process::Child,
    stop: Cancellation,
    state: watch::Sender<State>,
    readiness: (watch::Sender<bool>, Vec<u8>),
    profile_refusal: Vec<u8>,
    stderr_tail: watch::Sender<SshStderrTail>,
    grace: Duration,
) -> Result<SshLauncherExit> {
    let mut failure = None;
    let mut readers = JoinSet::<Reader>::new();
    let mut stdout = None;
    let mut stderr = None;
    let mut profile_refusal_seen = false;
    let input = child.stdin.take();
    match child.stdout.take() {
        Some(pipe) => {
            readers.spawn(async move {
                (Stream::Stdout, read_output(pipe, None, Some(readiness), None).await)
            });
        }
        None => append(&mut failure, Error::SupervisorStopped),
    }
    match child.stderr.take() {
        Some(pipe) => {
            readers.spawn(async move {
                (
                    Stream::Stderr,
                    read_output(pipe, Some(stderr_tail), None, Some(profile_refusal)).await,
                )
            });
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
                    if let Err(error) = collect(
                        completed,
                        &mut stdout,
                        &mut stderr,
                        &mut profile_refusal_seen,
                    ) {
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
    let (code, wait_failed) = match status {
        Ok(status) => {
            if !status.success() {
                append(&mut failure, Error::Exited { phase: Phase::Launch, code: status.code() });
            }
            (status.code(), false)
        }
        Err(error) => {
            append(&mut failure, io(Phase::Shutdown, "wait_launcher", error));
            if let Err(error) = child.start_kill() {
                append(&mut failure, io(Phase::Shutdown, "kill_after_wait_error", error));
            }
            match child.wait().await {
                Ok(status) => (status.code(), false),
                Err(error) => {
                    append(&mut failure, io(Phase::Shutdown, "reap_after_wait_error", error));
                    (None, true)
                }
            }
        }
    };
    let drained = tokio::time::timeout(PIPE_LIMIT, async {
        while !readers.is_empty() {
            collect(
                readers.join_next().await,
                &mut stdout,
                &mut stderr,
                &mut profile_refusal_seen,
            )?;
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
    let profile_unavailable = code == Some(APPARMOR_REFUSAL_EXIT) && profile_refusal_seen;
    state.send_replace(if profile_unavailable {
        State::ProfileUnavailable
    } else if wait_failed {
        State::Failed
    } else {
        State::Exited(code)
    });
    if let Some(error) = failure {
        let error = classify_profile_error(error, profile_unavailable);
        return Err(match &stderr {
            Some(output) => crate::ssh_capture::classify_connect_error(error, &output.bytes),
            None => error,
        });
    }
    Ok(SshLauncherExit {
        code,
        stdout: stdout.ok_or(Error::SupervisorStopped)?,
        stderr: stderr.ok_or(Error::SupervisorStopped)?,
    })
}
fn classify_profile_error(error: Error, profile_unavailable: bool) -> Error {
    if !profile_unavailable {
        return error;
    }
    match error {
        Error::Exited { phase: Phase::Launch, code: Some(APPARMOR_REFUSAL_EXIT) } => {
            Error::AppArmorProfileUnavailable { profile: APPARMOR_PROFILE }
        }
        Error::CleanupFailed { primary, cleanup } => Error::CleanupFailed {
            primary: Box::new(classify_profile_error(*primary, true)),
            cleanup,
        },
        other => other,
    }
}
fn collect(
    completed: Option<std::result::Result<Reader, tokio::task::JoinError>>,
    stdout: &mut Option<SshLauncherOutput>,
    stderr: &mut Option<SshLauncherOutput>,
    profile_refusal_seen: &mut bool,
) -> Result<()> {
    let (stream, result) =
        completed.ok_or(Error::SupervisorStopped)?.map_err(|_| Error::SupervisorStopped)?;
    let (output, refusal_seen) = result?;
    match stream {
        Stream::Stdout => {
            *stdout = Some(output);
        }
        Stream::Stderr => {
            *stderr = Some(output);
            *profile_refusal_seen = refusal_seen;
        }
    }
    Ok(())
}
async fn read_output(
    mut pipe: impl AsyncRead + Unpin,
    live: Option<watch::Sender<SshStderrTail>>,
    mut ready: Option<(watch::Sender<bool>, Vec<u8>)>,
    profile_refusal: Option<Vec<u8>>,
) -> Result<(SshLauncherOutput, bool)> {
    let mut retained = SshStderrTail::default();
    let mut chunk = [0; READ_CHUNK];
    let mut ready_bytes = 0;
    let mut skip_line = false;
    let mut refusal_bytes = 0;
    let mut skip_refusal_line = false;
    let mut refusal_seen = false;
    loop {
        let count = pipe
            .read(&mut chunk)
            .await
            .map_err(|error| io(Phase::Launch, "read_launcher_output", error))?;
        if count == 0 {
            if profile_refusal
                .as_ref()
                .is_some_and(|marker| !skip_refusal_line && refusal_bytes == marker.len())
            {
                refusal_seen = true;
            }
            return Ok((
                SshLauncherOutput { bytes: retained.bytes, truncated: retained.truncated },
                refusal_seen,
            ));
        }
        if let Some(marker) = &profile_refusal {
            for byte in &chunk[..count] {
                if *byte == b'\n' {
                    if !skip_refusal_line && refusal_bytes == marker.len() {
                        refusal_seen = true;
                    }
                    refusal_bytes = 0;
                    skip_refusal_line = false;
                } else if !skip_refusal_line {
                    if marker.get(refusal_bytes) == Some(byte) {
                        refusal_bytes += 1;
                    } else {
                        skip_refusal_line = true;
                    }
                }
            }
        }
        if ready.is_some() {
            for byte in &chunk[..count] {
                if skip_line {
                    if *byte == b'\n' {
                        skip_line = false;
                    }
                    continue;
                }
                let line = &ready.as_ref().ok_or(Error::SupervisorStopped)?.1;
                if *byte == line[ready_bytes] {
                    ready_bytes += 1;
                } else {
                    ready_bytes = 0;
                    skip_line = *byte != b'\n';
                }
                if ready_bytes == line.len() {
                    if let Some((sender, _)) = ready.take() {
                        sender.send_replace(true);
                    }
                    break;
                }
            }
        }
        retained.retain(&chunk[..count], OUTPUT_LIMIT);
        if let Some(live) = &live {
            live.send_replace(retained.clone());
        }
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
fn command(
    config: &SshLauncherConfig,
    receipt: &DaemonBootstrapReceipt,
    nonce: &str,
) -> Result<Command> {
    let resources = Path::new(receipt.executable_path()).parent().ok_or(invalid("resource"))?;
    safe_path(resources, "resource")?;
    let resources = resources.to_str().ok_or(invalid("resource"))?;
    let mut command = Command::new(&config.ssh_binary);
    command.args(HARDENED_SSH_ARGUMENTS);
    if let Some(host) = &config.pinned_host {
        add_pinned_host(
            &mut command,
            host,
            config.pinned_proxy_command.as_deref(),
            config.pinned_proxy_jump.as_deref(),
        );
    }
    add_port(&mut command, config.port);
    if let Some(user) = &config.user {
        command.arg("-l").arg(user);
    }
    let remote = format!(
        "{DAEMON_READY_NONCE_ENV}='{nonce}'; {RESOURCE_DIRECTORY_ENV}='{resources}'; \
         export {DAEMON_READY_NONCE_ENV} {RESOURCE_DIRECTORY_ENV}; unset {APPARMOR_REQUIRED_ENV}; \
         gitvane_profile_refusal() {{ printf '%s\\n' '{APPARMOR_REFUSAL_MARKER} {nonce}' >&2; exit {APPARMOR_REFUSAL_EXIT}; }}; \
         if [ -e {APPARMOR_ENABLED} ]; then \
           case \"$(cat {APPARMOR_ENABLED})\" in \
              Y) [ -r {APPARMOR_PROFILES} ] && grep -Fxq '{APPARMOR_PROFILE_LABEL}' {APPARMOR_PROFILES} && [ -x {APPARMOR_EXEC} ] || gitvane_profile_refusal; \
                 {APPARMOR_REQUIRED_ENV}='{APPARMOR_PROFILE_LABEL}'; export {APPARMOR_REQUIRED_ENV}; \
                 {RESOURCE_DIRECTORY_ENV}='{LINUX_RESOURCE_DIRECTORY}'; export {RESOURCE_DIRECTORY_ENV}; \
                 {APPARMOR_EXEC} -p {APPARMOR_PROFILE} -- '{}' --serve-owned '{}'; status=$?; \
                 if [ \"$status\" -eq 0 ]; then exit 0; fi; \
                 if [ -r {APPARMOR_PROFILES} ] && grep -Fxq '{APPARMOR_PROFILE_LABEL}' {APPARMOR_PROFILES}; then exit \"$status\"; fi; \
                 gitvane_profile_refusal ;; \
             N) ;; \
             *) gitvane_profile_refusal ;; \
           esac; \
         fi; \
         exec '{}' --serve-owned '{}'",
        receipt.executable_path(),
        receipt.runtime_directory(),
        receipt.executable_path(),
        receipt.runtime_directory()
    );
    command
        .arg("--")
        .arg(&config.host)
        .arg(remote)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}
fn validate(config: &SshLauncherConfig) -> Result<()> {
    if config.pinned_host.as_deref().is_some_and(|host| !valid_ssh_host(host)) {
        return Err(invalid("pinned_host"));
    }
    if !ssh_label(&config.host, HOST_BYTES) {
        return Err(invalid("host"));
    }
    if config.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
        return Err(invalid("user"));
    }
    if config.graceful_timeout.is_zero() || config.graceful_timeout > GRACE_LIMIT {
        return Err(invalid("graceful_timeout"));
    }
    crate::ssh_capture::trusted_anchor(&config.known_hosts).map_err(|_| invalid("known_hosts"))?;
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
    if !is_valid_ssh_absolute_path(value) {
        return Err(invalid(field));
    }
    Ok(())
}
fn invalid(field: &'static str) -> Error {
    Error::InvalidIntent { field }
}
fn io(phase: Phase, operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { phase, operation, source }
}
