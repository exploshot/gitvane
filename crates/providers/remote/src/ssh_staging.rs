use crate::remote_consent::DeploymentConsentToken;
use crate::ssh_invocation::{quote, HARDENED_SSH_ARGUMENTS};
use crate::{Cancellation, SshLauncherConfig, VerifiedDaemonArtifact};
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::daemon_bootstrap::{
    decode_bootstrap_request, DaemonBootstrapFrame, DaemonBootstrapRequest,
    DAEMON_BOOTSTRAP_SCHEMA_VERSION,
};
use shared_types::daemon_probe::DaemonProbeIdentity;
use shared_types::remote_connect::RemoteConnectIntent;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

type Result<T> = std::result::Result<T, Error>;
const OPERATION_LIMIT: Duration = Duration::from_secs(30);
const PIPE_LIMIT: Duration = Duration::from_secs(5);
const OBSERVER_LIMIT: Duration = Duration::from_secs(80);
const OUTPUT_LIMIT: usize = 8192;
const READ_CHUNK: usize = 1024;
const PATH_LIMIT: usize = 4096;
const POLICY: &str = include_str!("staging_policy.sh");
const DISCOVER: &str = include_str!("staging_discover.sh");
const UPLOAD: &str = include_str!("staging_upload.sh");
const CLEANUP: &str = include_str!("staging_cleanup.sh");
const PREPARE: &str = include_str!("staging_prepare.sh");
const OWNER_GRACE: Duration = Duration::from_secs(5);
const HOST_HEADER: &str = "GITVANE_HOST_V1";
const STAGE_HEADER: &str = "GITVANE_STAGE_V1";
const COLLISION_EXIT: i32 = 124;

#[derive(Clone)]
pub struct SshStagingConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub intent: RemoteConnectIntent,
}
#[derive(Clone, PartialEq, Eq)]
struct Trust {
    executable: PathBuf,
    known_hosts: PathBuf,
    host: String,
    user: Option<String>,
    port: u16,
}
pub struct SshHostCapabilities {
    trust: Trust,
    target: DaemonArtifactTarget,
    uid: u32,
    home: String,
    runtime: String,
}
impl SshHostCapabilities {
    pub fn target(&self) -> DaemonArtifactTarget {
        self.target
    }
    pub fn managed_home(&self) -> &str {
        &self.home
    }
    pub fn runtime_base(&self) -> &str {
        &self.runtime
    }
    fn arguments(&self) -> Vec<String> {
        vec![
            self.target.arch().to_owned(),
            self.uid.to_string(),
            self.home.clone(),
            self.runtime.clone(),
        ]
    }
}
struct Lease {
    capabilities: SshHostCapabilities,
    directory: String,
    directory_identity: String,
    file_identity: String,
    artifact: Arc<VerifiedDaemonArtifact>,
    runtime_handle: tokio::runtime::Handle,
}
pub struct StagedDaemon {
    lease: Option<Lease>,
}
impl StagedDaemon {
    pub fn executable_path(&self) -> Result<String> {
        let lease = self.lease.as_ref().ok_or(Error::SupervisorStopped)?;
        Ok(format!("{}/gitvane-daemon", lease.directory))
    }
    pub fn artifact(&self) -> Result<&VerifiedDaemonArtifact> {
        Ok(&self.lease.as_ref().ok_or(Error::SupervisorStopped)?.artifact)
    }
    pub async fn cleanup(mut self) -> Result<()> {
        let lease = self.lease.take().ok_or(Error::SupervisorStopped)?;
        let task = lease.runtime_handle.clone().spawn(cleanup_lease(lease));
        observe(task, Phase::Shutdown).await
    }
}
impl Drop for StagedDaemon {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            lease.runtime_handle.clone().spawn(cleanup_lease(lease));
        }
    }
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

pub async fn discover_ssh_host(
    config: &SshStagingConfig,
    _consent: &DeploymentConsentToken,
) -> Result<SshHostCapabilities> {
    tokio::runtime::Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    let trust = validate(config)?;
    let config = config.clone();
    let stop = Cancellation::default();
    let _cancel = CancelOnDrop(stop.clone());
    let task = tokio::spawn(async move {
        let capture = execute(&trust, DISCOVER, &[], Input::Empty, stop, Phase::Capability).await?;
        capture.status?;
        decode_host_capabilities(&capture.stdout, &config)
    });
    observe(task, Phase::Capability).await
}

pub async fn stage_daemon(
    config: SshStagingConfig,
    capabilities: SshHostCapabilities,
    artifact: Arc<VerifiedDaemonArtifact>,
    _consent: &DeploymentConsentToken,
) -> Result<StagedDaemon> {
    tokio::runtime::Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    if validate(&config)? != capabilities.trust {
        return Err(invalid("capability_destination"));
    }
    if artifact.manifest().target() != capabilities.target {
        return Err(shared_errors::DaemonArtifactError::TargetMismatch.into());
    }
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| {
        io(Phase::Upload, "staging_nonce", std::io::Error::from(std::io::ErrorKind::Other))
    })?;
    let nonce: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let directory = format!("{}/.gitvane-stage-{nonce}", capabilities.home);
    path(&directory)?;
    let stop = Cancellation::default();
    let _cancel = CancelOnDrop(stop.clone());
    let (sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let result = upload(capabilities, directory, artifact, stop).await;
        deliver_staged(sender, result).await
    });
    tokio::time::timeout(OBSERVER_LIMIT, receiver)
        .await
        .map_err(|_| Error::Timeout { phase: Phase::Upload })?
        .map_err(|_| Error::SupervisorStopped)?
}

async fn upload(
    capabilities: SshHostCapabilities,
    directory: String,
    artifact: Arc<VerifiedDaemonArtifact>,
    stop: Cancellation,
) -> Result<StagedDaemon> {
    let mut arguments = capabilities.arguments();
    arguments.extend([
        directory.clone(),
        artifact.manifest().byte_length().to_string(),
        artifact.manifest().sha256().to_owned(),
    ]);
    let capture = execute(
        &capabilities.trust,
        UPLOAD,
        &arguments,
        Input::Artifact(Arc::clone(&artifact)),
        stop,
        Phase::Upload,
    )
    .await
    .map_err(|primary| combine(primary, uncertain("staging_process_unconfirmed")))?;
    let parsed = decode_stage(&capture.stdout);
    let (directory_identity, file_identity, identity) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            if matches!(capture.status, Err(Error::Exited { code: Some(COLLISION_EXIT), .. })) {
                return Err(Error::Exited { phase: Phase::Upload, code: Some(COLLISION_EXIT) });
            }
            let primary = match capture.status {
                Err(error) => error,
                Ok(()) => error,
            };
            return Err(combine(primary, uncertain("unconfirmed_staging_identity")));
        }
    };
    let lease = Lease {
        capabilities,
        directory,
        directory_identity,
        file_identity,
        artifact,
        runtime_handle: tokio::runtime::Handle::try_current()
            .map_err(|_| Error::SupervisorStopped)?,
    };
    let status = capture.status.and_then(|()| {
        let identity = identity?;
        let manifest = lease.artifact.manifest();
        if !identity.is_valid()
            || identity.binary_version != manifest.binary_version()
            || identity.protocol_version != manifest.protocol_version()
            || identity.os != manifest.target().os()
            || identity.arch != manifest.target().arch()
        {
            return Err(Error::VersionMismatch);
        }
        Ok(())
    });
    match status {
        Ok(()) => Ok(StagedDaemon { lease: Some(lease) }),
        Err(primary) => match cleanup_lease(lease).await {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(combine(primary, cleanup)),
        },
    }
}

async fn cleanup_lease(lease: Lease) -> Result<()> {
    let mut arguments = lease.capabilities.arguments();
    arguments.extend([lease.directory, lease.directory_identity, lease.file_identity]);
    let capture = execute(
        &lease.capabilities.trust,
        CLEANUP,
        &arguments,
        Input::Empty,
        Cancellation::default(),
        Phase::Shutdown,
    )
    .await?;
    capture.status?;
    if !capture.stdout.is_empty() {
        return Err(uncertain("unexpected_cleanup_output"));
    }
    Ok(())
}

pub fn decode_host_capabilities(
    bytes: &[u8],
    config: &SshStagingConfig,
) -> Result<SshHostCapabilities> {
    decode_capabilities(bytes, validate(config)?)
}

fn decode_capabilities(bytes: &[u8], trust: Trust) -> Result<SshHostCapabilities> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::UnsupportedHost)?;
    let fields: Vec<_> = text.split('\n').collect();
    if fields.len() != 6 || fields[0] != HOST_HEADER || !fields[5].is_empty() {
        return Err(Error::UnsupportedHost);
    }
    let target = match fields[1] {
        "aarch64" => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        "x86_64" => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        _ => return Err(Error::UnsupportedHost),
    };
    let uid = fields[2].parse::<u32>().map_err(|_| Error::UnsupportedHost)?;
    if uid.to_string() != fields[2] || fields[4] != format!("/tmp/gv-{uid}") {
        return Err(Error::UnsupportedHost);
    }
    path(fields[3])?;
    path(fields[4])?;
    Ok(SshHostCapabilities {
        trust,
        target,
        uid,
        home: fields[3].to_owned(),
        runtime: fields[4].to_owned(),
    })
}
pub fn decode_stage(bytes: &[u8]) -> Result<(String, String, Result<DaemonProbeIdentity>)> {
    let mut lines = bytes.splitn(4, |byte| *byte == b'\n');
    if lines.next() != Some(STAGE_HEADER.as_bytes()) {
        return Err(uncertain("staging_header"));
    }
    let directory =
        std::str::from_utf8(lines.next().ok_or_else(|| uncertain("staging_directory_identity"))?)
            .map_err(|_| uncertain("staging_directory_identity"))?;
    let file = std::str::from_utf8(lines.next().ok_or_else(|| uncertain("staging_file_identity"))?)
        .map_err(|_| uncertain("staging_file_identity"))?;
    for identity in [directory, file] {
        let parts: Vec<_> = identity.split(':').collect();
        if parts.len() != 2
            || parts.iter().any(|part| {
                part.is_empty()
                    || !part.bytes().all(|byte| byte.is_ascii_digit())
                    || part.parse::<u64>().is_err()
            })
        {
            return Err(uncertain("staging_identity"));
        }
    }
    let probe = lines
        .next()
        .ok_or_else(invalid_probe)
        .and_then(|bytes| serde_json::from_slice(bytes).map_err(|_| invalid_probe()));
    Ok((directory.to_owned(), file.to_owned(), probe))
}

struct Capture {
    stdout: Vec<u8>,
    status: Result<()>,
}
#[derive(Default)]
struct Bytes {
    bytes: Vec<u8>,
    overflow: bool,
}
async fn drain(
    mut stream: impl AsyncRead + Unpin,
    retained: Arc<tokio::sync::Mutex<Bytes>>,
) -> std::io::Result<()> {
    let mut chunk = [0; READ_CHUNK];
    loop {
        let count = stream.read(&mut chunk).await?;
        if count == 0 {
            return Ok(());
        }
        let mut captured = retained.lock().await;
        let keep = count.min(OUTPUT_LIMIT - captured.bytes.len());
        captured.bytes.extend_from_slice(&chunk[..keep]);
        captured.overflow |= keep != count;
    }
}
async fn execute(
    trust: &Trust,
    script: &str,
    arguments: &[String],
    payload: Input,
    stop: Cancellation,
    phase: Phase,
) -> Result<Capture> {
    let mut child = command(trust, script, arguments)?
        .spawn()
        .map_err(|error| io(phase, "spawn_ssh", error))?;
    let input = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (Some(mut input), Some(stdout), Some(stderr)) = (input, stdout, stderr) else {
        child.kill().await.map_err(|error| io(phase, "reap_missing_pipe", error))?;
        return Err(Error::SupervisorStopped);
    };
    let retained_stdout = Arc::new(tokio::sync::Mutex::new(Bytes::default()));
    let retained_stderr = Arc::new(tokio::sync::Mutex::new(Bytes::default()));
    let stdout = tokio::spawn(drain(stdout, Arc::clone(&retained_stdout)));
    let stderr = tokio::spawn(drain(stderr, Arc::clone(&retained_stderr)));
    let mut writer = tokio::spawn(async move {
        let mut payload = payload;
        match &mut payload {
            Input::Empty => {}
            Input::Artifact(artifact) => input.write_all(artifact.bytes()).await?,
            Input::Bootstrap(frame) => input.write_all(frame.as_bytes()).await?,
            #[cfg(feature = "bootstrap-write-test-support")]
            Input::BootstrapWithGate(frame, gate) => {
                let split =
                    frame.as_bytes().len() - shared_types::daemon_bootstrap::BOOTSTRAP_TOKEN_BYTES;
                input.write_all(&frame.as_bytes()[..split]).await?;
                gate.reached.add_permits(1);
                let _release = gate
                    .release
                    .acquire()
                    .await
                    .map_err(|_| std::io::Error::other("bootstrap write gate closed"))?;
                input.write_all(&frame.as_bytes()[split..]).await?;
            }
        }
        input.shutdown().await
    });
    let mut writer_done = false;
    let deadline = tokio::time::sleep(OPERATION_LIMIT);
    tokio::pin!(deadline);
    let mut child_observed = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => { child_observed = status.is_ok(); break status.map_err(|error| io(phase, "wait_ssh", error)).and_then(|status| {
                if status.success() { Ok(()) } else { Err(Error::Exited { phase, code: status.code() }) }
            }); },
            _ = stop.cancelled() => break Err(Error::Cancelled),
            _ = &mut deadline => break Err(Error::Timeout { phase }),
            result = &mut writer, if !writer_done => {
                writer_done = true;
                match result {
                    Ok(Ok(())) => {},
                    Ok(Err(error)) => break Err(io(phase, "upload_stdin", error)),
                    Err(_) => break Err(Error::SupervisorStopped),
                }
            },
        }
    };
    let mut status = if !child_observed {
        let kill = child.start_kill();
        let reaped = child.wait().await;
        match (kill, reaped) {
            (_, Err(error)) => Err(combine(
                status.err().ok_or(Error::SupervisorStopped)?,
                io(phase, "reap_ssh", error),
            )),
            (Err(error), Ok(_)) if error.kind() != std::io::ErrorKind::InvalidInput => {
                Err(combine(
                    status.err().ok_or(Error::SupervisorStopped)?,
                    io(phase, "kill_ssh", error),
                ))
            }
            _ => status,
        }
    } else {
        status
    };
    if !writer_done {
        writer.abort();
        match writer.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => status = Err(append_error(status, io(phase, "upload_stdin", error))),
            Err(error) if error.is_cancelled() => {
                if matches!(phase, Phase::Preparation) {
                    status = Err(append_error(
                        status,
                        io(phase, "frame_incomplete", std::io::ErrorKind::UnexpectedEof.into()),
                    ));
                }
            }
            Err(_) => status = Err(append_error(status, Error::SupervisorStopped)),
        }
    }
    let out = join_reader(stdout, phase).await;
    let err = join_reader(stderr, phase).await;
    for result in [out, err] {
        if let Err(error) = result {
            status = Err(append_error(status, error));
        }
    }
    let mut output = retained_stdout.lock().await;
    let diagnostic = retained_stderr.lock().await;
    if output.overflow || diagnostic.overflow {
        status = Err(append_error(status, Error::OutputTooLarge { phase }));
    }
    Ok(Capture { stdout: std::mem::take(&mut output.bytes), status })
}
async fn join_reader(mut task: JoinHandle<std::io::Result<()>>, phase: Phase) -> Result<()> {
    match tokio::time::timeout(PIPE_LIMIT, &mut task).await {
        Ok(Ok(Ok(()))) => Ok(()),
        Ok(Ok(Err(error))) => Err(io(phase, "read_output", error)),
        Ok(Err(_)) => Err(Error::SupervisorStopped),
        Err(_) => {
            task.abort();
            match task.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return Err(combine(Error::Timeout { phase }, io(phase, "read_output", error)))
                }
                Err(error) if error.is_cancelled() => {}
                Err(_) => return Err(combine(Error::Timeout { phase }, Error::SupervisorStopped)),
            }
            Err(Error::Timeout { phase })
        }
    }
}

async fn observe<T>(task: JoinHandle<Result<T>>, phase: Phase) -> Result<T> {
    tokio::time::timeout(OBSERVER_LIMIT, task)
        .await
        .map_err(|_| Error::Timeout { phase })?
        .map_err(|_| Error::SupervisorStopped)?
}
fn validate(config: &SshStagingConfig) -> Result<Trust> {
    for (file, executable) in [(&config.ssh_binary, true), (&config.known_hosts, false)] {
        path(file.to_str().ok_or_else(|| invalid("local_path"))?)?;
        let metadata =
            file.metadata().map_err(|error| io(Phase::Capability, "inspect_trust_path", error))?;
        if !metadata.is_file() || (executable && metadata.permissions().mode() & 0o111 == 0) {
            return Err(invalid("trust_path"));
        }
    }
    Ok(Trust {
        executable: config.ssh_binary.clone(),
        known_hosts: config.known_hosts.clone(),
        host: config.intent.host().to_owned(),
        user: config.intent.user().map(str::to_owned),
        port: config.intent.port(),
    })
}
fn command(trust: &Trust, body: &str, arguments: &[String]) -> Result<Command> {
    let known_hosts = trust.known_hosts.to_str().ok_or_else(|| invalid("known_hosts"))?;
    let script = format!("{POLICY}\n{body}");
    let mut remote = format!("sh -c {} sh", quote(&script));
    for argument in arguments {
        remote.push(' ');
        remote.push_str(&quote(argument));
    }
    let mut command = Command::new(&trust.executable);
    command.args(HARDENED_SSH_ARGUMENTS);
    command
        .arg("-o")
        .arg(format!("UserKnownHostsFile={known_hosts}"))
        .arg("-p")
        .arg(trust.port.to_string());
    if let Some(user) = &trust.user {
        command.arg("-l").arg(user);
    }
    command
        .arg("--")
        .arg(&trust.host)
        .arg(remote)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}
fn path(value: &str) -> Result<()> {
    if value.len() > PATH_LIMIT
        || !value.starts_with('/')
        || value.len() < 2
        || !value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
        || value[1..].split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(invalid("path"));
    }
    Ok(())
}
fn invalid(field: &'static str) -> Error {
    Error::InvalidIntent { field }
}
fn io(phase: Phase, operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { phase, operation, source }
}
fn uncertain(operation: &'static str) -> Error {
    io(Phase::Shutdown, operation, std::io::Error::other("remote staging cleanup is unconfirmed"))
}
fn combine(primary: Error, cleanup: Error) -> Error {
    Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(cleanup) }
}

pub fn append_error(primary: Result<()>, error: Error) -> Error {
    match primary {
        Ok(()) => error,
        Err(primary) => combine(primary, error),
    }
}

pub async fn deliver_staged(
    sender: oneshot::Sender<Result<StagedDaemon>>,
    result: Result<StagedDaemon>,
) -> Result<()> {
    match sender.send(result) {
        Ok(()) => Ok(()),
        Err(Ok(staged)) => staged.cleanup().await,
        Err(Err(error)) => Err(error),
    }
}

fn invalid_probe() -> Error {
    io(
        Phase::Upload,
        "staging_probe",
        std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid daemon probe identity"),
    )
}

pub(crate) enum Input {
    Empty,
    Artifact(Arc<VerifiedDaemonArtifact>),
    Bootstrap(DaemonBootstrapFrame),
    #[cfg(feature = "bootstrap-write-test-support")]
    BootstrapWithGate(DaemonBootstrapFrame, Arc<BootstrapWriteGate>),
}
#[cfg(feature = "bootstrap-write-test-support")]
pub struct BootstrapWriteGate {
    pub reached: tokio::sync::Semaphore,
    pub release: tokio::sync::Semaphore,
}
#[cfg(feature = "bootstrap-write-test-support")]
impl BootstrapWriteGate {
    pub fn new() -> Self {
        Self { reached: tokio::sync::Semaphore::new(0), release: tokio::sync::Semaphore::new(0) }
    }
}
#[cfg(feature = "bootstrap-write-test-support")]
impl Default for BootstrapWriteGate {
    fn default() -> Self {
        Self::new()
    }
}
impl StagedDaemon {
    pub(crate) fn bootstrap_request(
        &self,
        intent: &RemoteConnectIntent,
        session: &str,
    ) -> Result<DaemonBootstrapRequest> {
        let lease = self.lease.as_ref().ok_or(Error::SupervisorStopped)?;
        let trust = &lease.capabilities.trust;
        if intent.host() != trust.host
            || intent.user() != trust.user.as_deref()
            || intent.port() != trust.port
        {
            return Err(invalid("preparation_destination"));
        }
        let manifest = lease.artifact.manifest();
        let manifest_json = serde_json::to_string(manifest)
            .map_err(|_| shared_errors::DaemonBootstrapError::InvalidMessage)?;
        let wire = serde_json::json!({"schemaVersion":DAEMON_BOOTSTRAP_SCHEMA_VERSION,"managedHome":lease.capabilities.home,
            "runtimeBase":lease.capabilities.runtime,"sessionId":session,"artifactManifestJson":manifest_json,
            "repositories":[{"label":intent.repository().label(),"path":intent.repository().path()}]});
        let bytes = serde_json::to_vec(&wire)
            .map_err(|_| shared_errors::DaemonBootstrapError::InvalidMessage)?;
        Ok(decode_bootstrap_request(&bytes, manifest.binary_version())?)
    }
    pub(crate) fn launch_config(&self) -> Result<SshLauncherConfig> {
        let trust = &self.lease.as_ref().ok_or(Error::SupervisorStopped)?.capabilities.trust;
        Ok(SshLauncherConfig {
            ssh_binary: trust.executable.clone(),
            known_hosts: trust.known_hosts.clone(),
            host: trust.host.clone(),
            user: trust.user.clone(),
            port: trust.port,
            graceful_timeout: OWNER_GRACE,
        })
    }
    pub(crate) async fn prepare(&self, payload: Input, stop: Cancellation) -> Result<Vec<u8>> {
        let lease = self.lease.as_ref().ok_or(Error::SupervisorStopped)?;
        let mut arguments = lease.capabilities.arguments();
        arguments.extend([
            lease.directory.clone(),
            lease.directory_identity.clone(),
            lease.file_identity.clone(),
        ]);
        let capture = execute(
            &lease.capabilities.trust,
            PREPARE,
            &arguments,
            payload,
            stop,
            Phase::Preparation,
        )
        .await?;
        capture.status?;
        Ok(capture.stdout)
    }
}
