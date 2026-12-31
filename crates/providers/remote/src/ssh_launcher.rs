use crate::Cancellation;
use crate::ssh_invocation::{add_hardened_arguments, add_pinned_host, add_port};
use crate::ssh_spawn::spawn_with_retry;
use crate::ssh_tail::SshStderrTail;
use shared_errors::{
    AppArmorCause, RESOURCE_DIRECTORY_ENV, RemoteConnectError as Error, RemoteConnectPhase as Phase,
};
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
pub(crate) const LINUX_RESOURCE_DIRECTORY: &str = "/usr/lib/GitVane";
pub(crate) const LINUX_RESOURCE_PATHS: [(&str, &str); 5] = [
    (".", LINUX_RESOURCE_DIRECTORY),
    ("sidecars", "/usr/lib/GitVane/sidecars"),
    ("sidecars/cloud-hypervisor", "/usr/lib/GitVane/sidecars/cloud-hypervisor"),
    ("sidecars/virtiofsd", "/usr/lib/GitVane/sidecars/virtiofsd"),
    ("sidecars/manifest.json", "/usr/lib/GitVane/sidecars/manifest.json"),
];
pub(crate) const RESOURCE_REFUSAL_MARKER: &str = "GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE";
pub(crate) const RESOURCE_REFUSAL_EXIT: i32 = 94;
const ROOT_UID: u32 = 0;
const NON_ROOT_WRITE_MODE: u32 = 0o022;
const SINGLE_LINK: u32 = 1;
const LAUNCH_PATH: &str = "/run/current-system/sw/bin:/usr/bin:/bin";
const APPARMOR_ENABLED: &str = "/sys/module/apparmor/parameters/enabled";
const APPARMOR_PROFILES: &str = "/sys/kernel/security/apparmor/profiles";
const APPARMOR_PROFILE: &str = "gitvane";
pub const APPARMOR_PROFILE_LABEL: &str = "gitvane (enforce)";
const APPARMOR_EXEC: &str = "/usr/bin/aa-exec";
const APPARMOR_STACKED_LABEL: &str = "gitvane//&unconfined (enforce)";
pub const APPARMOR_REQUIRED_ENV: &str = "GITVANE_REQUIRED_APPARMOR_PROFILE";
pub const APPARMOR_REFUSAL_MARKER: &str = "GITVANE_APPARMOR_PROFILE_UNAVAILABLE";
pub const APPARMOR_REFUSAL_EXIT: i32 = 93;
pub const APPARMOR_EXEC_MISSING_MARKER: &str = "GITVANE_APPARMOR_EXEC_MISSING";
pub const APPARMOR_EXEC_MISSING_EXIT: i32 = 96;
pub const OWNED_DATA_BUSY_MARKER: &str = "GITVANE_OWNED_REMOTE_DATA_BUSY";
pub const OWNED_DATA_BUSY_EXIT: i32 = 95;
pub const DAEMON_READY_NONCE_ENV: &str = "GITVANE_READY_NONCE";
pub const DAEMON_READY_NONCE_HEX_BYTES: usize = 32;
const DAEMON_READY_NONCE_BYTES: usize = DAEMON_READY_NONCE_HEX_BYTES / 2;
pub const DAEMON_READY_LINE: &[u8] = b"GitVane daemon ready\n";
type Result<T> = std::result::Result<T, Error>;

pub fn runs_under_required_profile(label: &str) -> bool {
    [APPARMOR_PROFILE_LABEL, APPARMOR_STACKED_LABEL].contains(&label.trim_end())
}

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
    Refused(LaunchRefusal),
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
        let mut refusals = vec![
            RefusalMarker::new(LaunchRefusal::Profile, &nonce),
            RefusalMarker::new(LaunchRefusal::ExecMissing, &nonce),
            RefusalMarker::new(LaunchRefusal::OwnedDataBusy, &nonce),
        ];
        refusals.extend(LINUX_RESOURCE_PATHS.map(|(name, path)| {
            RefusalMarker::new(LaunchRefusal::Resources { name, path }, &nonce)
        }));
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
            refusals,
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
            State::Running | State::Refused(_) | State::Failed => None,
        }
    }
    pub fn stderr_tail(&self) -> SshStderrTail {
        self.stderr.borrow().clone()
    }
    pub async fn wait_for_exit(&mut self) -> Result<Option<i32>> {
        loop {
            match self.state.borrow().clone() {
                State::Exited(code) => return Ok(code),
                State::Refused(refusal) => return Err(refusal.error()),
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
                State::Refused(refusal) => return Err(refusal.error()),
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
            Err(_) => Err(Error::Timeout { phase: Phase::Shutdown, budget: self.shutdown_limit }),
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
#[derive(Clone, Copy)]
pub(crate) enum LaunchRefusal {
    Profile,
    ExecMissing,
    OwnedDataBusy,
    Resources { name: &'static str, path: &'static str },
}
impl LaunchRefusal {
    fn exit_code(self) -> i32 {
        match self {
            Self::Profile => APPARMOR_REFUSAL_EXIT,
            Self::ExecMissing => APPARMOR_EXEC_MISSING_EXIT,
            Self::OwnedDataBusy => OWNED_DATA_BUSY_EXIT,
            Self::Resources { .. } => RESOURCE_REFUSAL_EXIT,
        }
    }
    fn error(self) -> Error {
        match self {
            Self::Profile => Error::AppArmorProfileUnavailable {
                profile: APPARMOR_PROFILE,
                cause: AppArmorCause::ProfileNotLoaded,
            },
            Self::ExecMissing => Error::AppArmorProfileUnavailable {
                profile: APPARMOR_PROFILE,
                cause: AppArmorCause::ExecMissing,
            },
            Self::OwnedDataBusy => Error::Protocol(shared_errors::Error::OwnedRemoteDataBusy),
            Self::Resources { path, .. } => Error::ResourceDirectoryUnavailable { path },
        }
    }
    pub(crate) fn marker(self, nonce: &str) -> String {
        match self {
            Self::Profile => format!("{APPARMOR_REFUSAL_MARKER} {nonce}"),
            Self::ExecMissing => format!("{APPARMOR_EXEC_MISSING_MARKER} {nonce}"),
            Self::OwnedDataBusy => format!("{OWNED_DATA_BUSY_MARKER} {nonce}"),
            Self::Resources { name, .. } => format!("{RESOURCE_REFUSAL_MARKER} {nonce} {name}"),
        }
    }
}
struct RefusalMarker {
    refusal: LaunchRefusal,
    marker: Vec<u8>,
    matched: usize,
    skip_line: bool,
    seen: bool,
}
impl RefusalMarker {
    fn new(refusal: LaunchRefusal, nonce: &str) -> Self {
        Self {
            refusal,
            marker: refusal.marker(nonce).into_bytes(),
            matched: 0,
            skip_line: false,
            seen: false,
        }
    }
    fn read(&mut self, bytes: &[u8]) {
        for byte in bytes {
            if *byte == b'\n' {
                self.seen |= !self.skip_line && self.matched == self.marker.len();
                self.matched = 0;
                self.skip_line = false;
            } else if !self.skip_line {
                if self.marker.get(self.matched) == Some(byte) {
                    self.matched += 1;
                } else {
                    self.skip_line = true;
                }
            }
        }
    }
    fn finish(self) -> Option<LaunchRefusal> {
        (self.seen || (!self.skip_line && self.matched == self.marker.len()))
            .then_some(self.refusal)
    }
}
type Reader = (Stream, Result<(SshLauncherOutput, Vec<LaunchRefusal>)>);
async fn supervise(
    mut child: tokio::process::Child,
    stop: Cancellation,
    state: watch::Sender<State>,
    readiness: (watch::Sender<bool>, Vec<u8>),
    refusals: Vec<RefusalMarker>,
    stderr_tail: watch::Sender<SshStderrTail>,
    grace: Duration,
) -> Result<SshLauncherExit> {
    let mut failure = None;
    let mut readers = JoinSet::<Reader>::new();
    let mut stdout = None;
    let mut stderr = None;
    let mut refusals_seen = Vec::new();
    let input = child.stdin.take();
    match child.stdout.take() {
        Some(pipe) => {
            readers.spawn(async move {
                (Stream::Stdout, read_output(pipe, None, Some(readiness), Vec::new()).await)
            });
        }
        None => append(&mut failure, Error::SupervisorStopped),
    }
    match child.stderr.take() {
        Some(pipe) => {
            readers.spawn(async move {
                (Stream::Stderr, read_output(pipe, Some(stderr_tail), None, refusals).await)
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
                        &mut refusals_seen,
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
                append(&mut failure, Error::Timeout { phase: Phase::Shutdown, budget: grace });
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
            collect(readers.join_next().await, &mut stdout, &mut stderr, &mut refusals_seen)?;
        }
        Ok(())
    })
    .await;
    match drained {
        Ok(Ok(())) => {}
        Ok(Err(error)) => append(&mut failure, error),
        Err(_) => {
            append(&mut failure, Error::Timeout { phase: Phase::Shutdown, budget: PIPE_LIMIT })
        }
    }
    readers.abort_all();
    while readers.join_next().await.is_some() {}
    let refusal = refusals_seen.into_iter().find(|refusal| code == Some(refusal.exit_code()));
    state.send_replace(if let Some(refusal) = refusal {
        State::Refused(refusal)
    } else if wait_failed {
        State::Failed
    } else {
        State::Exited(code)
    });
    if let Some(error) = failure {
        let error = classify_launch_error(error, refusal);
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
pub(crate) fn classify_launch_error(error: Error, refusal: Option<LaunchRefusal>) -> Error {
    let Some(refusal) = refusal else { return error };
    match error {
        Error::Exited { code: Some(code), .. } if code == refusal.exit_code() => refusal.error(),
        Error::CleanupFailed { primary, cleanup } => Error::CleanupFailed {
            primary: Box::new(classify_launch_error(*primary, Some(refusal))),
            cleanup,
        },
        other => other,
    }
}
fn collect(
    completed: Option<std::result::Result<Reader, tokio::task::JoinError>>,
    stdout: &mut Option<SshLauncherOutput>,
    stderr: &mut Option<SshLauncherOutput>,
    refusals_seen: &mut Vec<LaunchRefusal>,
) -> Result<()> {
    let (stream, result) =
        completed.ok_or(Error::SupervisorStopped)?.map_err(|_| Error::SupervisorStopped)?;
    let (output, seen) = result?;
    match stream {
        Stream::Stdout => {
            *stdout = Some(output);
        }
        Stream::Stderr => {
            *stderr = Some(output);
            *refusals_seen = seen;
        }
    }
    Ok(())
}
async fn read_output(
    mut pipe: impl AsyncRead + Unpin,
    live: Option<watch::Sender<SshStderrTail>>,
    mut ready: Option<(watch::Sender<bool>, Vec<u8>)>,
    mut refusals: Vec<RefusalMarker>,
) -> Result<(SshLauncherOutput, Vec<LaunchRefusal>)> {
    let mut retained = SshStderrTail::default();
    let mut chunk = [0; READ_CHUNK];
    let mut ready_bytes = 0;
    let mut skip_line = false;
    loop {
        let count = pipe
            .read(&mut chunk)
            .await
            .map_err(|error| io(Phase::Launch, "read_launcher_output", error))?;
        if count == 0 {
            return Ok((
                SshLauncherOutput { bytes: retained.bytes, truncated: retained.truncated },
                refusals.into_iter().filter_map(RefusalMarker::finish).collect(),
            ));
        }
        for refusal in &mut refusals {
            refusal.read(&chunk[..count]);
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
    let mut command = Command::from(shared_types::child_environment::command(&config.ssh_binary));
    add_hardened_arguments(&mut command);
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
    let resource_names = LINUX_RESOURCE_PATHS.map(|(name, _)| name).join(" ");
    let executable = receipt.executable_path();
    let runtime = receipt.runtime_directory();
    let remote = format!(
        "{DAEMON_READY_NONCE_ENV}='{nonce}'; {RESOURCE_DIRECTORY_ENV}='{resources}'; \
         PATH='{LAUNCH_PATH}'; export PATH; \
         export {DAEMON_READY_NONCE_ENV} {RESOURCE_DIRECTORY_ENV}; unset {APPARMOR_REQUIRED_ENV}; \
         resource_name=.; gitvane_resource_refusal() {{ printf '%s %s\\n' '{RESOURCE_REFUSAL_MARKER} {nonce}' \"$resource_name\" >&2; exit {RESOURCE_REFUSAL_EXIT}; }}; \
         platform=$(uname -s) || gitvane_resource_refusal; \
         case \"$platform\" in \
           Linux) if [ ! -e '{LINUX_RESOURCE_DIRECTORY}' ] && [ ! -L '{LINUX_RESOURCE_DIRECTORY}' ]; then \
               exec '{executable}' --serve-owned '{runtime}'; \
             fi; \
             {RESOURCE_DIRECTORY_ENV}='{LINUX_RESOURCE_DIRECTORY}'; \
             root_uid={ROOT_UID}; non_root_write_mode={NON_ROOT_WRITE_MODE}; single_link={SINGLE_LINK}; \
             for resource_name in {resource_names}; do \
               resource_path=\"${RESOURCE_DIRECTORY_ENV}\"; \
               if [ \"$resource_name\" != . ]; then resource_path=\"$resource_path/$resource_name\"; fi; \
               [ ! -L \"$resource_path\" ] || gitvane_resource_refusal; \
               case \"$resource_name\" in \
                 .|sidecars) [ -d \"$resource_path\" ] || gitvane_resource_refusal ;; \
                 *) [ -f \"$resource_path\" ] && [ -r \"$resource_path\" ] || gitvane_resource_refusal; \
                    links=$(stat -c '%h' -- \"$resource_path\" 2>/dev/null) || gitvane_resource_refusal; \
                    [ \"$links\" = \"$single_link\" ] || gitvane_resource_refusal ;; \
               esac; \
               owner=$(stat -c '%u' -- \"$resource_path\" 2>/dev/null) || gitvane_resource_refusal; \
               mode=$(stat -c '%a' -- \"$resource_path\" 2>/dev/null) || gitvane_resource_refusal; \
               case \"$mode\" in ''|*[!0-7]*|?????*) gitvane_resource_refusal ;; esac; \
               [ \"$owner\" = \"$root_uid\" ] && [ \"$((0$mode & non_root_write_mode))\" -eq 0 ] || gitvane_resource_refusal; \
               case \"$resource_name\" in sidecars/cloud-hypervisor|sidecars/virtiofsd) [ -x \"$resource_path\" ] || gitvane_resource_refusal ;; esac; \
             done ;; \
           Darwin) ;; \
           *) gitvane_resource_refusal ;; \
         esac; \
         gitvane_profile_refusal() {{ printf '%s\\n' '{APPARMOR_REFUSAL_MARKER} {nonce}' >&2; exit {APPARMOR_REFUSAL_EXIT}; }}; \
         gitvane_exec_refusal() {{ printf '%s\\n' '{APPARMOR_EXEC_MISSING_MARKER} {nonce}' >&2; exit {APPARMOR_EXEC_MISSING_EXIT}; }}; \
         if [ -e {APPARMOR_ENABLED} ]; then \
           case \"$(cat {APPARMOR_ENABLED})\" in \
              Y) [ -r {APPARMOR_PROFILES} ] && grep -Fxq '{APPARMOR_PROFILE_LABEL}' {APPARMOR_PROFILES} || gitvane_profile_refusal; \
                 [ -x {APPARMOR_EXEC} ] || gitvane_exec_refusal; \
                 {APPARMOR_REQUIRED_ENV}='{APPARMOR_PROFILE_LABEL}'; export {APPARMOR_REQUIRED_ENV}; \
                 {APPARMOR_EXEC} -p {APPARMOR_PROFILE} -- '{executable}' --serve-owned '{runtime}'; status=$?; \
                 if [ \"$status\" -eq 0 ]; then exit 0; fi; \
                 if [ -r {APPARMOR_PROFILES} ] && grep -Fxq '{APPARMOR_PROFILE_LABEL}' {APPARMOR_PROFILES}; then exit \"$status\"; fi; \
                 gitvane_profile_refusal ;; \
             N) ;; \
             *) gitvane_profile_refusal ;; \
           esac; \
         fi; \
         exec '{executable}' --serve-owned '{runtime}'"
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
