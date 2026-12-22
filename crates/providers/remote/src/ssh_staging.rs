use crate::remote_consent::DeploymentConsentToken;
use crate::resource_bundle::{VerifiedResourceBundle, VerifiedResourceFile};
use crate::ssh_capture;
use crate::ssh_invocation::{add_hardened_arguments, add_pinned_host, add_port, quote};
use crate::ssh_launcher::{
    LINUX_RESOURCE_DIRECTORY, LINUX_RESOURCE_PATHS, LaunchRefusal, RESOURCE_REFUSAL_EXIT,
    RESOURCE_REFUSAL_MARKER, classify_launch_error,
};
use crate::{Cancellation, SshLauncherConfig, VerifiedDaemonArtifact};
use futures_util::stream::{self, StreamExt, TryStreamExt};
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::daemon_bootstrap::{
    DAEMON_BOOTSTRAP_SCHEMA_VERSION, DaemonBootstrapFrame, DaemonBootstrapRequest,
    decode_bootstrap_request,
};
use shared_types::daemon_probe::DaemonProbeIdentity;
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_connect::{duration_ms, valid_ssh_host};
use shared_types::remote_consent::{
    LINUX_RUNTIME_ROOT, MACOS_RUNTIME_ROOT, RemoteDeploymentTarget, valid_host_key_fingerprint,
};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

type Result<T> = std::result::Result<T, Error>;
pub(crate) const OPERATION_LIMIT: Duration = Duration::from_secs(30);
pub(crate) const PREPARATION_LIMIT: Duration = Duration::from_secs(90);
const PIPE_LIMIT: Duration = Duration::from_secs(5);
const OBSERVER_LIMIT: Duration = Duration::from_secs(80);
const UPLOAD_MIN_BYTES_PER_SECOND: u64 = 256 * 1024;
const OUTPUT_LIMIT: usize = 8192;
const HOST_KEY_REPORT_OPTIONS: [&str; 6] =
    ["-o", "VisualHostKey=yes", "-o", "FingerprintHash=sha256", "-o", "LogLevel=INFO"];
const HOST_KEY_REPORT_PREFIX: &str = "Host key fingerprint is";
const HOST_KEY_REPORT_SEPARATORS: [char; 2] = [':', ' '];
const READ_CHUNK: usize = 1024;
const PATH_LIMIT: usize = 4096;
const POLICY: &str = include_str!("staging_policy.sh");
const GIT_MISSING_EXIT: i32 = 71;
const GIT_PROBE_OPERATION: &str = "probe_git";
const GIT_MISSING_TEXT: &str = "Git is not installed on the remote host. GitVane needs git there.";
const DISCOVER: &str = include_str!("staging_discover.sh");
const UPLOAD: &str = include_str!("staging_upload.sh");
const CLEANUP: &str = include_str!("staging_cleanup.sh");
const PREPARE: &str = include_str!("staging_prepare.sh");
const RESOURCE: &str = include_str!("staging_resource.sh");
const DISCARD_PREPARED: &str = include_str!("staging_discard_prepared.sh");
const RESOURCE_LIMIT: Duration = Duration::from_secs(600);
const OWNER_GRACE: Duration = Duration::from_secs(5);
const HOST_HEADER: &str = "GITVANE_HOST_V2";
const HOST_FIELDS: usize = 7;
const STAGE_HEADER: &str = "GITVANE_STAGE_V1";
const DAEMON_HEADER: &str = "GITVANE_DAEMON_V1";
const INSTALL_BIN: &str = ".gitvane/bin";
const DAEMON_INSTALLED: &str = "installed";
const DAEMON_UPLOADED: &str = "uploaded";
const COLLISION_EXIT: i32 = 124;
const POLICY_REFUSAL_EXIT: i32 = 125;
pub const STAGING_UPLOAD_CONCURRENCY: usize = 3;
const OUTCOME_MARKER: &str = "GITVANE_RESOURCE_OUTCOME";
#[derive(Clone)]
pub struct SshStagingConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub intent: RemoteConnectIntent,
    pub pinned_host: Option<String>,
    pub pinned_proxy_command: Option<String>,
    pub pinned_proxy_jump: Option<String>,
}
#[derive(Clone, PartialEq, Eq)]
struct Trust {
    executable: PathBuf,
    known_hosts: PathBuf,
    host: String,
    user: Option<String>,
    port: u16,
    pinned_host: Option<String>,
    pinned_proxy_command: Option<String>,
    pinned_proxy_jump: Option<String>,
}
#[derive(Clone)]
pub struct SshHostCapabilities {
    trust: Trust,
    target: DaemonArtifactTarget,
    uid: u32,
    home: String,
    runtime: String,
    installed: Option<InstalledDaemon>,
    host_keys: Vec<String>,
}
#[derive(Clone)]
struct InstalledDaemon {
    digest: String,
    directory_identity: String,
    file_identity: String,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    Staged,
    Installed,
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
    pub fn uid(&self) -> u32 {
        self.uid
    }
    pub fn host_keys(&self) -> &[String] {
        &self.host_keys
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
    placement: Placement,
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
    pub(crate) fn ensure_resource_consent(
        &self,
        bundle: &VerifiedResourceBundle,
        consent: &DeploymentConsentToken,
    ) -> Result<()> {
        let lease = self.lease.as_ref().ok_or(Error::SupervisorStopped)?;
        ensure_consent_target(consent, &lease.capabilities.trust)?;
        consent.ensure_artifact(&lease.artifact)?;
        consent.ensure_resources(bundle)
    }
    pub(crate) async fn stage_resources(
        &self,
        bundle: VerifiedResourceBundle,
        stop: Cancellation,
    ) -> Result<()> {
        let lease = self.lease.as_ref().ok_or(Error::SupervisorStopped)?;
        stage_resource_files(
            &lease.capabilities,
            lease.artifact.manifest().sha256(),
            bundle,
            stop,
            None,
        )
        .await
    }
    pub(crate) async fn discard_prepared(&self, runtime_directory: &str) -> Result<()> {
        let lease = self.lease.as_ref().ok_or(Error::SupervisorStopped)?;
        path(runtime_directory)?;
        let mut arguments = lease.capabilities.arguments();
        arguments.push(runtime_directory.to_owned());
        let capture = execute(
            &lease.capabilities.trust,
            DISCARD_PREPARED,
            &arguments,
            Input::Empty,
            Cancellation::default(),
            Phase::Shutdown,
        )
        .await?;
        capture.status?;
        if !capture.stdout.is_empty() {
            return Err(uncertain("unexpected_prepared_cleanup_output"));
        }
        Ok(())
    }
    pub async fn cleanup(mut self) -> Result<()> {
        let lease = self.lease.take().ok_or(Error::SupervisorStopped)?;
        let task = lease.runtime_handle.clone().spawn(cleanup_lease(lease));
        observe(task, Phase::Shutdown).await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StagedFiles {
    pub staged: u32,
    pub total: u32,
}

pub type ResourceStagedObserver = Arc<dyn Fn(StagedFiles) + Send + Sync>;

pub async fn stage_remote_resources(
    config: SshStagingConfig,
    capabilities: SshHostCapabilities,
    artifact: Arc<VerifiedDaemonArtifact>,
    bundle: VerifiedResourceBundle,
    consent: &DeploymentConsentToken,
    observer: Option<&ResourceStagedObserver>,
) -> Result<()> {
    if validate(&config)? != capabilities.trust {
        return Err(invalid("capability_destination"));
    }
    if artifact.manifest().target() != capabilities.target {
        return Err(shared_errors::DaemonArtifactError::TargetMismatch.into());
    }
    ensure_consent_target(consent, &capabilities.trust)?;
    consent.ensure_artifact(&artifact)?;
    consent.ensure_resources(&bundle)?;
    stage_resource_files(
        &capabilities,
        artifact.manifest().sha256(),
        bundle,
        Cancellation::default(),
        observer,
    )
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResourceOutcome {
    Installed,
    Present,
    Absent,
    Stored,
}

impl ResourceOutcome {
    fn parse(stdout: &[u8], nonce: &str) -> Result<Self> {
        let line = std::str::from_utf8(stdout).map_err(|_| Error::ResourceBundleUnavailable)?;
        let word = line
            .strip_prefix(&format!("{OUTCOME_MARKER} {nonce} "))
            .and_then(|rest| rest.strip_suffix('\n'))
            .ok_or(Error::ResourceBundleUnavailable)?;
        match word {
            "installed" => Ok(Self::Installed),
            "present" => Ok(Self::Present),
            "absent" => Ok(Self::Absent),
            "stored" => Ok(Self::Stored),
            _ => Err(Error::ResourceBundleUnavailable),
        }
    }
}

async fn stage_resource_files(
    capabilities: &SshHostCapabilities,
    artifact_digest: &str,
    bundle: VerifiedResourceBundle,
    stop: Cancellation,
    observer: Option<&ResourceStagedObserver>,
) -> Result<()> {
    let files = bundle.into_files();
    let total = u32::try_from(files.len()).map_err(|_| Error::ResourceBundleUnavailable)?;
    let mut staged = 0_u32;
    report_staged(observer, StagedFiles { staged, total });
    stream::iter(files)
        .map(|resource| stage_resource_file(capabilities, artifact_digest, resource, &stop))
        .buffer_unordered(STAGING_UPLOAD_CONCURRENCY)
        .try_for_each(|_outcome| {
            staged = staged.saturating_add(1);
            report_staged(observer, StagedFiles { staged, total });
            async { Ok(()) }
        })
        .await
}

fn report_staged(observer: Option<&ResourceStagedObserver>, files: StagedFiles) {
    if let Some(observer) = observer {
        observer(files);
    }
}

async fn stage_resource_file(
    capabilities: &SshHostCapabilities,
    artifact_digest: &str,
    resource: VerifiedResourceFile,
    stop: &Cancellation,
) -> Result<ResourceOutcome> {
    let probe = run_resource_script(
        capabilities,
        artifact_digest,
        &resource,
        ResourceMode::Probe,
        Input::Empty,
        stop,
    )
    .await?;
    if probe != ResourceOutcome::Absent {
        return Ok(probe);
    }
    let file =
        resource.file.try_clone().map_err(|error| io(Phase::Upload, "clone_resource", error))?;
    run_resource_script(
        capabilities,
        artifact_digest,
        &resource,
        ResourceMode::Upload,
        Input::File(file),
        stop,
    )
    .await
}

#[derive(Clone, Copy)]
enum ResourceMode {
    Probe,
    Upload,
}

async fn run_resource_script(
    capabilities: &SshHostCapabilities,
    artifact_digest: &str,
    resource: &VerifiedResourceFile,
    mode: ResourceMode,
    payload: Input,
    stop: &Cancellation,
) -> Result<ResourceOutcome> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|_| Error::ResourceBundleUnavailable)?;
    let nonce: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let refusal_marker = format!("{RESOURCE_REFUSAL_MARKER} {nonce}");
    let probe_only = u8::from(matches!(mode, ResourceMode::Probe));
    let script = format!(
        "system_sidecar_root='{LINUX_RESOURCE_DIRECTORY}'\n\
         resource_refusal_marker='{refusal_marker}'\n\
         outcome_marker='{OUTCOME_MARKER} {nonce}'\n\
         probe_only={probe_only}\n\
         resource_refusal_exit={RESOURCE_REFUSAL_EXIT}\n{RESOURCE}"
    );
    let mut arguments = capabilities.arguments();
    arguments.extend([
        artifact_digest.to_owned(),
        resource.name.to_owned(),
        resource.length.to_string(),
        resource.digest.clone(),
        nonce.clone(),
    ]);
    let capture =
        execute(&capabilities.trust, &script, &arguments, payload, stop.clone(), Phase::Upload)
            .await?;
    let status = capture.status.map_err(|error| {
        let refusal = LINUX_RESOURCE_PATHS.into_iter().find_map(|(name, path)| {
            let refusal = LaunchRefusal::Resources { name, path };
            (capture.stdout == format!("{}\n", refusal.marker(&nonce)).as_bytes())
                .then_some(refusal)
        });
        classify_launch_error(error, refusal)
    });
    match status {
        Err(Error::Exited { code: Some(POLICY_REFUSAL_EXIT), .. }) => {
            Err(Error::ResourceBundleUnavailable)
        }
        Err(error) => Err(error),
        Ok(()) => ResourceOutcome::parse(&capture.stdout, &nonce),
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
    consent: &DeploymentConsentToken,
) -> Result<SshHostCapabilities> {
    let trust = validate(config)?;
    ensure_consent_target(consent, &trust)?;
    discover_with_trust(trust, Vec::new()).await
}

pub async fn discover_ssh_host_for_consent(
    target: &RemoteDeploymentTarget,
    resolved: &RemoteDeploymentTarget,
    ssh_binary: PathBuf,
    known_hosts: PathBuf,
    artifacts: &[Arc<VerifiedDaemonArtifact>],
) -> Result<SshHostCapabilities> {
    let trust = Trust {
        executable: ssh_binary,
        known_hosts,
        host: target.host().to_owned(),
        user: resolved.user().map(str::to_owned),
        port: resolved.port(),
        pinned_host: Some(resolved.host().to_owned()),
        pinned_proxy_command: resolved.proxy_command().map(str::to_owned),
        pinned_proxy_jump: resolved.proxy_jump().map(str::to_owned),
    };
    validate_pinned_host(&trust)?;
    validate_trust_paths(&trust)?;
    let installed = artifacts
        .iter()
        .flat_map(|artifact| {
            let manifest = artifact.manifest();
            let target = manifest.target();
            [
                format!("{}:{}", target.os(), target.arch()),
                manifest.sha256().to_owned(),
                manifest.byte_length().to_string(),
            ]
        })
        .collect();
    discover_with_trust(trust, installed).await
}

async fn discover_with_trust(trust: Trust, arguments: Vec<String>) -> Result<SshHostCapabilities> {
    tokio::runtime::Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    let stop = Cancellation::default();
    let _cancel = CancelOnDrop(stop.clone());
    let task = tokio::spawn(async move {
        let capture =
            execute(&trust, DISCOVER, &arguments, Input::Empty, stop, Phase::Capability).await?;
        match capture.status {
            Err(Error::Exited { code: Some(GIT_MISSING_EXIT), .. }) => {
                return Err(Error::Io {
                    phase: Phase::Capability,
                    operation: GIT_PROBE_OPERATION,
                    source: std::io::Error::new(std::io::ErrorKind::NotFound, GIT_MISSING_TEXT),
                });
            }
            status => status?,
        }
        let mut capabilities = decode_capabilities(&capture.stdout, trust)?;
        capabilities.host_keys = capture.host_keys;
        Ok(capabilities)
    });
    observe(task, Phase::Capability).await
}

pub async fn stage_daemon(
    config: SshStagingConfig,
    mut capabilities: SshHostCapabilities,
    artifact: Arc<VerifiedDaemonArtifact>,
    consent: &DeploymentConsentToken,
) -> Result<StagedDaemon> {
    let started = Instant::now();
    let runtime_handle =
        tokio::runtime::Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    if validate(&config)? != capabilities.trust {
        return Err(invalid("capability_destination"));
    }
    ensure_consent_target(consent, &capabilities.trust)?;
    if artifact.manifest().target() != capabilities.target {
        return Err(shared_errors::DaemonArtifactError::TargetMismatch.into());
    }
    consent.ensure_artifact(&artifact)?;
    let host = capabilities.trust.host.clone();
    if let Some(installed) =
        capabilities.installed.take().filter(|found| found.digest == artifact.manifest().sha256())
    {
        let directory = format!("{}/{INSTALL_BIN}/{}", capabilities.home, installed.digest);
        path(&directory)?;
        staging_finished(&host, DAEMON_INSTALLED, started);
        return Ok(StagedDaemon {
            lease: Some(Lease {
                capabilities,
                directory,
                directory_identity: installed.directory_identity,
                file_identity: installed.file_identity,
                artifact,
                runtime_handle,
                placement: Placement::Installed,
            }),
        });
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
    let observer_limit = OBSERVER_LIMIT + upload_allowance(&artifact);
    tokio::spawn(async move {
        let result = upload(capabilities, directory, artifact, stop).await;
        deliver_staged(sender, result).await
    });
    let staged = tokio::time::timeout(observer_limit, receiver)
        .await
        .map_err(|_| Error::Timeout { phase: Phase::Upload, budget: observer_limit })?
        .map_err(|_| Error::SupervisorStopped)?;
    staged.inspect(|_| staging_finished(&host, DAEMON_UPLOADED, started))
}

fn staging_finished(host: &str, daemon: &'static str, started: Instant) {
    tracing::info!(
        host = %host,
        daemon,
        elapsed_ms = duration_ms(started.elapsed()),
        "remote daemon staging finished"
    );
}

fn upload_allowance(artifact: &VerifiedDaemonArtifact) -> Duration {
    Duration::from_secs(artifact.manifest().byte_length() / UPLOAD_MIN_BYTES_PER_SECOND)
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
    .map_err(|primary| {
        combine(
            primary,
            Error::StagingCleanup {
                path: directory.clone(),
                source: Box::new(uncertain("staging_process_unconfirmed")),
            },
        )
    })?;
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
            return Err(combine(
                primary,
                Error::StagingCleanup {
                    path: directory,
                    source: Box::new(uncertain("unconfirmed_staging_identity")),
                },
            ));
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
        placement: Placement::Staged,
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
    let path = lease.directory.clone();
    cleanup_lease_inner(lease)
        .await
        .map_err(|source| Error::StagingCleanup { path, source: Box::new(source) })
}

async fn cleanup_lease_inner(lease: Lease) -> Result<()> {
    if lease.placement == Placement::Installed {
        return Ok(());
    }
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
    let lines: Vec<_> = text.split('\n').collect();
    let (fields, rest) = lines.split_at_checked(HOST_FIELDS - 1).ok_or(Error::UnsupportedHost)?;
    if fields[0] != HOST_HEADER {
        return Err(Error::UnsupportedHost);
    }
    let installed = match rest {
        [""] => None,
        [header, digest, directory_identity, file_identity, ""]
            if *header == DAEMON_HEADER
                && valid_identity(directory_identity)
                && valid_identity(file_identity) =>
        {
            Some(InstalledDaemon {
                digest: (*digest).to_owned(),
                directory_identity: (*directory_identity).to_owned(),
                file_identity: (*file_identity).to_owned(),
            })
        }
        _ => return Err(Error::UnsupportedHost),
    };
    let (target, runtime_root) = match (fields[1], fields[2]) {
        ("linux", "aarch64") => (DaemonArtifactTarget::Aarch64UnknownLinuxMusl, LINUX_RUNTIME_ROOT),
        ("linux", "x86_64") => (DaemonArtifactTarget::X86_64UnknownLinuxMusl, LINUX_RUNTIME_ROOT),
        ("macos", "aarch64") => (DaemonArtifactTarget::Aarch64AppleDarwin, MACOS_RUNTIME_ROOT),
        _ => return Err(Error::UnsupportedHost),
    };
    let uid = fields[3].parse::<u32>().map_err(|_| Error::UnsupportedHost)?;
    let expected_runtime = format!("{runtime_root}/gv-{uid}");
    if uid.to_string() != fields[3] || fields[5] != expected_runtime {
        return Err(Error::UnsupportedHost);
    }
    path(fields[4])?;
    path(fields[5])?;
    Ok(SshHostCapabilities {
        trust,
        target,
        uid,
        home: fields[4].to_owned(),
        runtime: fields[5].to_owned(),
        installed,
        host_keys: Vec::new(),
    })
}
fn reported_host_keys(ssh_log: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(ssh_log);
    let mut reports = text
        .lines()
        .filter_map(|line| line.trim_end_matches('\r').strip_prefix(HOST_KEY_REPORT_PREFIX))
        .map(|report| report.trim_start_matches(HOST_KEY_REPORT_SEPARATORS))
        .filter(|fingerprint| valid_host_key_fingerprint(fingerprint));
    match (reports.next(), reports.next()) {
        (Some(fingerprint), None) => vec![fingerprint.to_owned()],
        _ => Vec::new(),
    }
}
async fn read_ssh_log(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let budget = OUTPUT_LIMIT as u64 + 1;
    tokio::fs::File::open(path).await?.take(budget).read_to_end(&mut bytes).await?;
    Ok(bytes)
}
fn valid_identity(identity: &str) -> bool {
    let parts: Vec<_> = identity.split(':').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            part.bytes().all(|byte| byte.is_ascii_digit()) && part.parse::<u64>().is_ok()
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
    if !valid_identity(directory) || !valid_identity(file) {
        return Err(uncertain("staging_identity"));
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
    host_keys: Vec<String>,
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
    let limit = if matches!(&payload, Input::File(_)) {
        RESOURCE_LIMIT
    } else if let Input::Artifact(artifact) = &payload {
        OPERATION_LIMIT + upload_allowance(artifact)
    } else if phase == Phase::Preparation {
        PREPARATION_LIMIT
    } else {
        OPERATION_LIMIT
    };
    let ssh_log =
        tempfile::NamedTempFile::new().map_err(|error| io(phase, "create_ssh_log", error))?;
    let mut command = command(trust, script, arguments, ssh_log.path())?;
    let mut child = crate::ssh_spawn::spawn_with_retry_async(|| command.spawn())
        .await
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
            Input::File(file) => {
                let mut file = tokio::fs::File::from_std(file.try_clone()?);
                tokio::io::copy(&mut file, &mut input).await?;
            }
        }
        input.shutdown().await
    });
    let mut writer_done = false;
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let mut child_observed = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => { child_observed = status.is_ok(); break status.map_err(|error| io(phase, "wait_ssh", error)).and_then(|status| {
                if status.success() { Ok(()) } else { Err(Error::Exited { phase, code: status.code() }) }
            }); },
            _ = stop.cancelled() => break Err(Error::Cancelled),
            _ = &mut deadline => break Err(Error::Timeout { phase, budget: limit }),
            result = &mut writer, if !writer_done => {
                writer_done = true;
                match result {
                    Ok(Ok(())) => {},
                    Ok(Err(error)) => break Err(io(phase, ssh_capture::SSH_STDIN_OPERATION, error)),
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
            Ok(Err(error)) => {
                status =
                    Err(append_error(status, io(phase, ssh_capture::SSH_STDIN_OPERATION, error)))
            }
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
    let report =
        read_ssh_log(ssh_log.path()).await.map_err(|error| io(phase, "read_ssh_log", error))?;
    let mut output = retained_stdout.lock().await;
    let diagnostic = retained_stderr.lock().await;
    if output.overflow || diagnostic.overflow || report.len() > OUTPUT_LIMIT {
        status = Err(append_error(status, Error::OutputTooLarge { phase }));
    }
    let diagnostics = [report.as_slice(), diagnostic.bytes.as_slice()].concat();
    status =
        status.map_err(|error| crate::ssh_capture::classify_connect_error(error, &diagnostics));
    let host_keys = reported_host_keys(&report);
    Ok(Capture { stdout: std::mem::take(&mut output.bytes), status, host_keys })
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
                    return Err(combine(
                        Error::Timeout { phase, budget: PIPE_LIMIT },
                        io(phase, "read_output", error),
                    ));
                }
                Err(error) if error.is_cancelled() => {}
                Err(_) => {
                    return Err(combine(
                        Error::Timeout { phase, budget: PIPE_LIMIT },
                        Error::SupervisorStopped,
                    ));
                }
            }
            Err(Error::Timeout { phase, budget: PIPE_LIMIT })
        }
    }
}

async fn observe<T>(task: JoinHandle<Result<T>>, phase: Phase) -> Result<T> {
    tokio::time::timeout(OBSERVER_LIMIT, task)
        .await
        .map_err(|_| Error::Timeout { phase, budget: OBSERVER_LIMIT })?
        .map_err(|_| Error::SupervisorStopped)?
}
fn validate(config: &SshStagingConfig) -> Result<Trust> {
    let trust = Trust {
        executable: config.ssh_binary.clone(),
        known_hosts: config.known_hosts.clone(),
        host: config.intent.host().to_owned(),
        user: config.intent.user().map(str::to_owned),
        port: config.intent.port(),
        pinned_host: config.pinned_host.clone(),
        pinned_proxy_command: config.pinned_proxy_command.clone(),
        pinned_proxy_jump: config.pinned_proxy_jump.clone(),
    };
    validate_pinned_host(&trust)?;
    validate_trust_paths(&trust)?;
    Ok(trust)
}
fn ensure_consent_target(consent: &DeploymentConsentToken, trust: &Trust) -> Result<()> {
    let host = match trust.pinned_host.as_deref() {
        Some(host) => host,
        None => &trust.host,
    };
    consent.ensure_target(
        host,
        trust.user.as_deref(),
        trust.port,
        trust.pinned_proxy_command.as_deref(),
        trust.pinned_proxy_jump.as_deref(),
    )
}
fn validate_pinned_host(trust: &Trust) -> Result<()> {
    if trust.pinned_host.as_deref().is_some_and(|host| !valid_ssh_host(host)) {
        return Err(invalid("pinned_host"));
    }
    Ok(())
}
fn validate_trust_paths(trust: &Trust) -> Result<()> {
    ssh_capture::trusted_anchor(&trust.known_hosts).map_err(|_| invalid("known_hosts"))?;
    path(trust.executable.to_str().ok_or_else(|| invalid("local_path"))?)?;
    let metadata = trust
        .executable
        .metadata()
        .map_err(|error| io(Phase::Capability, "inspect_trust_path", error))?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(invalid("trust_path"));
    }
    Ok(())
}
fn command(
    trust: &Trust,
    body: &str,
    arguments: &[String],
    ssh_log: &std::path::Path,
) -> Result<Command> {
    let script = format!("{POLICY}\n{body}");
    let mut remote = format!("sh -c {} sh", quote(&script));
    for argument in arguments {
        remote.push(' ');
        remote.push_str(&quote(argument));
    }
    let mut command = Command::new(&trust.executable);
    add_hardened_arguments(&mut command);
    command.args(HOST_KEY_REPORT_OPTIONS).arg("-E").arg(ssh_log);
    if let Some(host) = &trust.pinned_host {
        add_pinned_host(
            &mut command,
            host,
            trust.pinned_proxy_command.as_deref(),
            trust.pinned_proxy_jump.as_deref(),
        );
    }
    add_port(&mut command, trust.port);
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
    File(std::fs::File),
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
            pinned_host: trust.pinned_host.clone(),
            pinned_proxy_command: trust.pinned_proxy_command.clone(),
            pinned_proxy_jump: trust.pinned_proxy_jump.clone(),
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
