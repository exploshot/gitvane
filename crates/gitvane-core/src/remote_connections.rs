use std::ffi::CString;
use std::future::Future;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::agent_run_setup::ResolvedResourceDirectory;
use providers_remote::{
    Cancellation, ClientCloneProgress, ClientInvalidations, ClientWorkerOutput,
    ConnectedDeployment, DaemonArtifactCatalog, DaemonDeploymentConsent, OwnedRemoteConnection,
    REMOTE_DIRECTORY_LISTING_LIMIT, REMOTE_HOST_SPECS_PROBE_LIMIT, RejectedDaemonArtifact,
    SshConnectConfig, SshDirectoryConfig, SshHostSpecsConfig, SshStagingConfig, TransportLimits,
    VerifiedDaemonArtifact, daemon_artifact_unavailability, daemon_deployment_consent_request,
    stage_remote_resources,
};
use shared_errors::{
    DaemonArtifactSearch, Error, ErrorClass, RemoteConnectError, ResourceDirectoryUnresolved,
    ResourceLocation, SshConfigError, SshDirectoryError, SshHostSpecsError,
};
use shared_types::remote_clone::{CloneCancelOutcome, CloneStartOutcome, RemoteCloneRequest};
use shared_types::remote_connect::{
    RemoteConnectIntent, RemoteConnectionCatalog, RemoteDirectoryListing, RemoteDirectoryRequest,
    RemoteLossCause, RemoteLossLimit, SshConfigHosts, duration_ms,
};
use shared_types::remote_consent::{
    RemoteDeploymentConsentRequest, RemoteDeploymentTarget, ResourceBundleStatus,
};
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};
use shared_types::remote_protocol::{
    ProtocolText, RemoteCloneJobId, RemoteGrantId, RpcErrorResponse, RpcFailureCode, RpcResponse,
};
use shared_types::remote_workers::{
    WorkerControlOperation, WorkerControlResult, WorkerProfileId, WorkerTaskId, WorkerTaskInput,
};
use workspace_runtime::clone_operation::{CloneOperation, CloneResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

use crate::remote_consent::DeploymentConsentService;
use crate::remote_loss::{ProcessEvidence, RemoteLossEvidence, classify_loss};
use crate::remote_workers::{RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerProfile};

const EXIT_SETTLE: Duration = Duration::from_millis(250);
const EXIT_POLL: Duration = Duration::from_millis(20);
const RESOLVE_KNOWN_HOSTS: &str = "resolve_known_hosts";
const REMOTE_CLONE_RESULT_MISMATCH: &str = "remote clone result mismatch";
const SSH_BINARY_NAME: &str = "ssh";
const SSH_SEARCH_PATH_UNSET: &str = "PATH is not set; cannot locate the ssh binary";
const SSH_BINARY_MISSING: &str = "no executable ssh binary found on PATH";
pub const SSH_CANDIDATE_INSPECTION_OPERATION: &str = "inspect ssh candidate";
pub(crate) const REMOTE_ENDPOINT_NOT_GRANTED: &str =
    "remote endpoint not granted by connected host";
const REMOTE_WORKER_RESULT_MISMATCH: &str = "remote worker result mismatch";
const REMOTE_RESULT_MISMATCH: &str = "remote result mismatch";

pub struct RemoteTransportConfig {
    pub known_hosts: Result<PathBuf, String>,
    pub artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    pub rejected_artifacts: Vec<RejectedDaemonArtifact>,
    pub artifact_search: DaemonArtifactSearch,
    pub resource_dir: Option<PathBuf>,
    pub client_version: ProtocolText,
    pub limits: TransportLimits,
    pub consent: Arc<dyn DaemonDeploymentConsent>,
}

impl RemoteTransportConfig {
    pub fn resolve(&self) -> Result<SshConnectConfig, RemoteConnectError> {
        if self.artifacts.is_empty() {
            return Err(daemon_artifact_unavailability(
                &self.rejected_artifacts,
                &self.artifact_search,
            )
            .into());
        }
        let known_hosts = self.known_hosts.clone().map_err(known_hosts_unavailable)?;
        Ok(SshConnectConfig {
            ssh_binary: discover_ssh_binary()?,
            known_hosts,
            artifacts: self.artifacts.clone(),
            rejected_artifacts: self.rejected_artifacts.clone(),
            client_version: self.client_version.clone(),
            limits: self.limits.clone(),
            consent: Arc::clone(&self.consent),
        })
    }
}

fn known_hosts_unavailable(message: String) -> RemoteConnectError {
    Error::RemoteCall { code: SSH_DIRECTORY_CODE, class: ErrorClass::Unavailable, message }.into()
}

pub struct ConsentedTransportInputs {
    pub database: Arc<store::SqlStore>,
    pub artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    pub rejected_artifacts: Vec<RejectedDaemonArtifact>,
    pub artifact_search: DaemonArtifactSearch,
    pub resource_dir: Option<PathBuf>,
    pub grantee: store::DurableGrantee,
    pub known_hosts: Result<PathBuf, String>,
    pub client_version: ProtocolText,
}

pub struct ConsentedTransport {
    pub consent: Arc<DeploymentConsentService>,
    pub config: RemoteTransportConfig,
}

pub const SSH_DIRECTORY_CODE: &str = "ssh_directory";
const DAEMON_ARTIFACT_RESOURCE_SUBDIR: &str = "daemon-bundles";

pub fn packaged_daemon_artifact_base(resource_dir: &Path) -> PathBuf {
    resource_dir.join(DAEMON_ARTIFACT_RESOURCE_SUBDIR)
}

pub fn load_packaged_daemon_catalog(
    resolution: Result<&ResolvedResourceDirectory, ResourceDirectoryUnresolved>,
) -> DaemonArtifactCatalog {
    match resolution {
        Ok(resolved) => providers_remote::load_daemon_artifact_catalog(
            &packaged_daemon_artifact_base(&resolved.path),
            resolved.source,
            env!("CARGO_PKG_VERSION"),
        ),
        Err(cause) => DaemonArtifactCatalog {
            search: DaemonArtifactSearch {
                location: ResourceLocation::Unresolved(cause),
                ..Default::default()
            },
            ..Default::default()
        },
    }
}

pub struct ReleaseTransportInputs {
    pub database: Arc<store::SqlStore>,
    pub artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    pub rejected_artifacts: Vec<RejectedDaemonArtifact>,
    pub artifact_search: DaemonArtifactSearch,
    pub resource_dir: Option<PathBuf>,
    pub grantee: store::DurableGrantee,
}

#[derive(Debug)]
pub enum ReleaseTransportError {
    ClientVersion(Error),
}

impl std::fmt::Display for ReleaseTransportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClientVersion(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ReleaseTransportError {}

impl From<ReleaseTransportError> for Error {
    fn from(error: ReleaseTransportError) -> Self {
        match error {
            ReleaseTransportError::ClientVersion(error) => error,
        }
    }
}

pub fn consented_release_transport(
    inputs: ReleaseTransportInputs,
) -> Result<ConsentedTransport, ReleaseTransportError> {
    Ok(consented_transport(ConsentedTransportInputs {
        database: inputs.database,
        artifacts: inputs.artifacts,
        rejected_artifacts: inputs.rejected_artifacts,
        artifact_search: inputs.artifact_search,
        resource_dir: inputs.resource_dir,
        grantee: inputs.grantee,
        known_hosts: providers_remote::user_known_hosts().map_err(|error| error.to_string()),
        client_version: ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned())
            .map_err(ReleaseTransportError::ClientVersion)?,
    }))
}

pub fn consented_transport(inputs: ConsentedTransportInputs) -> ConsentedTransport {
    let consent = Arc::new(
        DeploymentConsentService::new(
            inputs.database,
            inputs.artifacts.clone(),
            inputs.resource_dir.clone(),
            inputs.grantee,
        )
        .with_rejected_artifacts(inputs.rejected_artifacts.clone())
        .with_artifact_search(inputs.artifact_search.clone()),
    );
    let config = RemoteTransportConfig {
        known_hosts: inputs.known_hosts,
        artifacts: inputs.artifacts,
        rejected_artifacts: inputs.rejected_artifacts,
        artifact_search: inputs.artifact_search,
        resource_dir: inputs.resource_dir,
        client_version: inputs.client_version,
        limits: TransportLimits::default(),
        consent: Arc::clone(&consent) as Arc<dyn DaemonDeploymentConsent>,
    };
    ConsentedTransport { consent, config }
}

async fn stage_deployment_resources(
    ssh: SshConnectConfig,
    intent: &RemoteConnectIntent,
    connected_destination: &RemoteDeploymentTarget,
    deployment: ConnectedDeployment,
) -> Result<ResourceBundleStatus, RemoteConnectError> {
    let ConnectedDeployment { capabilities, artifact, resources } = deployment;
    let bundle = match resources {
        Ok(bundle) => bundle,
        Err(status) => return Ok(status),
    };
    let request = daemon_deployment_consent_request(connected_destination.clone(), &ssh.artifacts)?
        .for_discovered_host(
            capabilities.target(),
            capabilities.uid(),
            capabilities.runtime_base(),
        )?
        .with_host_keys(capabilities.host_keys().to_vec())?
        .with_resource_bundle_status(ResourceBundleStatus::Available)
        .with_resources(bundle.consent_resources())?;
    let consent = ssh.consent.authorize_again(&request)?;
    let deployment_intent = intent.with_destination(
        intent.host().to_owned(),
        connected_destination.user().ok_or(RemoteConnectError::ConsentUnreadable)?.to_owned(),
        connected_destination.port(),
    )?;
    let staging = SshStagingConfig {
        ssh_binary: ssh.ssh_binary,
        known_hosts: ssh.known_hosts,
        intent: deployment_intent,
        pinned_host: Some(connected_destination.host().to_owned()),
        pinned_proxy_command: connected_destination.proxy_command().map(str::to_owned),
        pinned_proxy_jump: connected_destination.proxy_jump().map(str::to_owned),
    };
    stage_remote_resources(staging, capabilities, artifact, bundle, &consent, None).await?;
    Ok(ResourceBundleStatus::Available)
}

pub struct HeadlessRemoteConnection {
    owned: OwnedRemoteConnection<RepositoryOperation, RepositoryResult>,
    resource_bundle_status: ResourceBundleStatus,
    consent: Arc<dyn DaemonDeploymentConsent>,
}

impl HeadlessRemoteConnection {
    pub fn resource_bundle_status(&self) -> ResourceBundleStatus {
        self.resource_bundle_status
    }

    pub fn with_resource_bundle_status(mut self, status: ResourceBundleStatus) -> Self {
        self.resource_bundle_status = status;
        self
    }

    pub fn catalog(&self) -> &RemoteConnectionCatalog {
        self.owned.catalog()
    }

    pub fn connected_destination(&self) -> &RemoteDeploymentTarget {
        self.owned.connected_destination()
    }

    pub async fn loss_cause(&self) -> Result<RemoteLossCause, RemoteConnectError> {
        let parts = self.owned.parts()?;
        let transport_judged = matches!(
            parts.client.loss_limit(),
            Some(limit) if limit != RemoteLossLimit::PeerClosed
        );
        if !transport_judged {
            let _settled_or_elapsed = tokio::time::timeout(EXIT_SETTLE, async {
                while parts.tunnel.is_running() && parts.daemon.is_running() {
                    tokio::time::sleep(EXIT_POLL).await;
                }
            })
            .await;
        }
        Ok(classify_loss(&RemoteLossEvidence {
            tunnel: ProcessEvidence {
                exited: !parts.tunnel.is_running(),
                exit_code: parts.tunnel.exit_code(),
                stderr: parts.tunnel.stderr_tail(),
            },
            launcher: ProcessEvidence {
                exited: !parts.daemon.is_running(),
                exit_code: parts.daemon.exit_code(),
                stderr: parts.daemon.stderr_tail(),
            },
            client_limit: parts.client.loss_limit(),
        }))
    }

    pub fn consent_request(&self) -> &RemoteDeploymentConsentRequest {
        self.owned.consent_request()
    }

    pub fn into_parts(
        self,
    ) -> Result<
        providers_remote::RemoteConnectionParts<RepositoryOperation, RepositoryResult>,
        RemoteConnectError,
    > {
        self.owned.into_parts()
    }

    pub fn take_worker_output(&mut self) -> Result<ClientWorkerOutput, RemoteConnectError> {
        self.owned.client_mut()?.take_worker_output().ok_or(RemoteConnectError::InvalidCatalog)
    }

    pub fn take_invalidations(&mut self) -> Result<ClientInvalidations, RemoteConnectError> {
        self.owned.client_mut()?.take_invalidations().ok_or(RemoteConnectError::InvalidCatalog)
    }

    pub fn take_clone_progress(&mut self) -> Result<ClientCloneProgress, RemoteConnectError> {
        self.owned.client_mut()?.take_clone_progress().ok_or(RemoteConnectError::InvalidCatalog)
    }

    pub async fn request_repository(
        &self,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        let grant = self
            .catalog()
            .repositories()
            .iter()
            .find(|repository| repository.endpoint() == endpoint)
            .ok_or(Error::RemoteTransport { reason: REMOTE_ENDPOINT_NOT_GRANTED })?
            .grant_id()
            .clone();
        self.request_grant(grant, operation, Cancellation::default()).await
    }

    pub async fn request_grant(
        &self,
        grant: RemoteGrantId,
        operation: RepositoryOperation,
        cancellation: Cancellation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        if matches!(
            operation,
            RepositoryOperation::WorkerControl(WorkerControlOperation::Launch { .. })
        ) {
            self.still_granted()
                .map_err(|refusal| Error::RemoteConnection { message: refusal.to_string() })?;
        }
        let response = self
            .owned
            .client()
            .map_err(|_| Error::RemotePeerClosed)?
            .request_cancellable(grant, operation.clone(), cancellation)
            .await?;
        matched(response, &operation)
    }

    pub fn still_granted(&self) -> Result<(), RemoteConnectError> {
        self.consent.still_granted(self.owned.consent_request())
    }

    pub fn admit_grant(&self, grant: RemoteGrantId) -> shared_errors::Result<()> {
        self.owned.client().map_err(|_| Error::RemotePeerClosed)?.admit_grant(grant)
    }

    pub fn release_grant(&self, grant: &RemoteGrantId) -> shared_errors::Result<()> {
        self.owned.client().map_err(|_| Error::RemotePeerClosed)?.release_grant(grant)
    }

    pub fn ended(&self) -> bool {
        !self.owned.client().is_ok_and(|client| !client.ended())
    }

    pub fn daemon_exit_report(&self) -> Result<String, RemoteConnectError> {
        self.owned.daemon_exit_report()
    }

    pub async fn request_host(
        &self,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        let client = self.owned.client().map_err(|_| Error::RemotePeerClosed)?;
        let response = client.request(client.host_grant().clone(), operation.clone()).await?;
        matched(response, &operation)
    }

    pub fn worker_origin(&self, endpoint: &str) -> shared_errors::Result<RemoteWorkerOrigin> {
        RemoteWorkerOrigin::for_endpoint(self.catalog(), endpoint)
    }

    pub async fn list_worker_profiles(
        &self,
        endpoint: &str,
    ) -> Result<Vec<RemoteWorkerProfile>, RemoteWorkerFailure> {
        list_worker_profiles_impl(|operation| self.request_repository(endpoint, operation)).await
    }

    pub async fn launch_worker(
        &self,
        endpoint: &str,
        profile_id: String,
        task_id: String,
        input: String,
    ) -> Result<RemoteWorkerLaunch, RemoteWorkerFailure> {
        let origin = self.worker_origin(endpoint).map_err(RemoteWorkerFailure::Operation)?;
        crate::remote_reopen::require_staged_resources(self.resource_bundle_status())
            .map_err(RemoteWorkerFailure::Operation)?;
        launch_worker_impl(profile_id, task_id, input, |operation| async move {
            Ok((self.request_repository(endpoint, operation).await?, origin))
        })
        .await
    }

    pub async fn shutdown(self) -> Result<(), RemoteConnectError> {
        self.owned.shutdown().await
    }

    pub async fn shutdown_complete(self) -> Result<(), RemoteConnectError> {
        self.owned.shutdown_complete().await
    }
}

pub enum RemoteWorkerFailure {
    Operation(Error),
    Rpc(Box<RpcErrorResponse>),
}

pub async fn list_worker_profiles_impl<F, Fut>(
    request_repository: F,
) -> Result<Vec<RemoteWorkerProfile>, RemoteWorkerFailure>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut: Future<Output = shared_errors::Result<RpcResponse<RepositoryResult>>>,
{
    let operation = RepositoryOperation::WorkerControl(WorkerControlOperation::ListProfiles {});
    let response =
        request_repository(operation.clone()).await.map_err(RemoteWorkerFailure::Operation)?;
    let response = matched(response, &operation).map_err(RemoteWorkerFailure::Operation)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::WorkerControl(WorkerControlResult::ProfilesListed { profiles }) => {
                Ok(profiles.profiles().iter().map(RemoteWorkerProfile::from).collect())
            }
            _ => Err(RemoteWorkerFailure::Operation(Error::RemoteTransport {
                reason: REMOTE_WORKER_RESULT_MISMATCH,
            })),
        },
        RpcResponse::Failure(failure) => Err(RemoteWorkerFailure::Rpc(Box::new(failure))),
    }
}

pub async fn launch_worker_impl<F, Fut>(
    profile_id: String,
    task_id: String,
    input: String,
    request_repository: F,
) -> Result<RemoteWorkerLaunch, RemoteWorkerFailure>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut:
        Future<Output = shared_errors::Result<(RpcResponse<RepositoryResult>, RemoteWorkerOrigin)>>,
{
    let operation = RepositoryOperation::WorkerControl(WorkerControlOperation::Launch {
        profile_id: WorkerProfileId::try_from(profile_id)
            .map_err(RemoteWorkerFailure::Operation)?,
        task_id: WorkerTaskId::try_from(task_id).map_err(RemoteWorkerFailure::Operation)?,
        input: WorkerTaskInput::try_from(input).map_err(RemoteWorkerFailure::Operation)?,
    });
    let (response, origin) =
        request_repository(operation.clone()).await.map_err(RemoteWorkerFailure::Operation)?;
    let response = matched(response, &operation).map_err(RemoteWorkerFailure::Operation)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::WorkerControl(WorkerControlResult::Launched {
                profile_id,
                task_id,
                lease_id,
            }) => Ok(RemoteWorkerLaunch {
                origin,
                profile_id: String::from(profile_id),
                task_id: String::from(task_id),
                lease_id: lease_id.as_str().to_owned(),
            }),
            _ => Err(RemoteWorkerFailure::Operation(Error::RemoteTransport {
                reason: REMOTE_WORKER_RESULT_MISMATCH,
            })),
        },
        RpcResponse::Failure(failure) => Err(RemoteWorkerFailure::Rpc(Box::new(failure))),
    }
}

pub fn matched(
    response: RpcResponse<RepositoryResult>,
    operation: &RepositoryOperation,
) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
    if let RpcResponse::Success(success) = &response
        && !success.result.matches(operation)
    {
        return Err(Error::RemoteTransport { reason: REMOTE_RESULT_MISMATCH });
    }
    Ok(response)
}

pub async fn connect_headless_with_resources(
    config: SshConnectConfig,
    intent: RemoteConnectIntent,
    resource_dir: Option<PathBuf>,
) -> Result<HeadlessRemoteConnection, RemoteConnectError> {
    let consent = Arc::clone(&config.consent);
    let owned = match resource_dir {
        Some(directory) => {
            providers_remote::connect_owned_remote_with_resources::<
                RepositoryOperation,
                RepositoryResult,
            >(config, intent, directory)
            .await?
        }
        None => {
            providers_remote::connect_owned_remote::<RepositoryOperation, RepositoryResult>(
                config, intent,
            )
            .await?
        }
    };
    Ok(HeadlessRemoteConnection {
        owned,
        resource_bundle_status: ResourceBundleStatus::Unknown,
        consent,
    })
}

pub async fn connect_headless_staged(
    config: &RemoteTransportConfig,
    intent: RemoteConnectIntent,
) -> Result<HeadlessRemoteConnection, RemoteConnectError> {
    let mut connection = connect_headless_with_resources(
        config.resolve()?,
        intent.clone(),
        config.resource_dir.clone(),
    )
    .await?;
    let started = Instant::now();
    let staged = async {
        let deployment = connection.owned.take_deployment()?;
        stage_deployment_resources(
            config.resolve()?,
            &intent,
            connection.connected_destination(),
            deployment,
        )
        .await
    }
    .await;
    trace_provisioning(intent.host(), started, &staged);
    let (connection, status) =
        settle_staged_connection(connection, staged, HeadlessRemoteConnection::shutdown).await?;
    Ok(connection.with_resource_bundle_status(status))
}

fn trace_provisioning(
    host: &str,
    started: Instant,
    staged: &Result<ResourceBundleStatus, RemoteConnectError>,
) {
    let elapsed_ms = duration_ms(started.elapsed());
    match staged {
        Ok(status) => tracing::info!(
            host = %host,
            status = ?status,
            elapsed_ms,
            "remote resource provisioning finished"
        ),
        Err(error) => tracing::warn!(
            host = %host,
            elapsed_ms,
            code = error.typed_code_class().0,
            cause = %error,
            "remote resource provisioning failed"
        ),
    }
}

pub async fn settle_staged_connection<C, S, F>(
    connection: C,
    staged: Result<ResourceBundleStatus, RemoteConnectError>,
    shutdown: S,
) -> Result<(C, ResourceBundleStatus), RemoteConnectError>
where
    S: FnOnce(C) -> F,
    F: Future<Output = Result<(), RemoteConnectError>>,
{
    match staged {
        Ok(status) => Ok((connection, status)),
        Err(primary) => match shutdown(connection).await {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(RemoteConnectError::CleanupFailed {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
        },
    }
}

pub fn discover_ssh_binary() -> shared_errors::Result<PathBuf> {
    let search_path = std::env::var_os("PATH")
        .ok_or_else(|| Error::Validation { reason: SSH_SEARCH_PATH_UNSET.to_owned() })?;
    discover_ssh_binary_in(&search_path)
}

pub fn discover_ssh_binary_in(search_path: &std::ffi::OsStr) -> shared_errors::Result<PathBuf> {
    discover_ssh_binary_from_candidates(
        std::env::split_paths(search_path).map(|directory| directory.join(SSH_BINARY_NAME)),
        is_executable_file,
    )
}

pub fn discover_ssh_binary_from_candidates(
    candidates: impl IntoIterator<Item = PathBuf>,
    mut is_executable: impl FnMut(&Path) -> std::io::Result<bool>,
) -> shared_errors::Result<PathBuf> {
    for candidate in candidates {
        match is_executable(&candidate) {
            Ok(true) => return Ok(candidate),
            Ok(false) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Repo {
                    operation: SSH_CANDIDATE_INSPECTION_OPERATION,
                    path: Some(candidate),
                    detail: error.to_string(),
                });
            }
        }
    }
    Err(Error::Validation { reason: SSH_BINARY_MISSING.to_owned() })
}

fn is_executable_file(candidate: &Path) -> std::io::Result<bool> {
    let metadata = match candidate.metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    let candidate = CString::new(candidate.as_os_str().as_bytes())
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let access_result = unsafe {
        libc::faccessat(libc::AT_FDCWD, candidate.as_ptr(), libc::X_OK, libc::AT_EACCESS)
    };
    if access_result == 0 {
        return Ok(true);
    }
    executable_access_failure(std::io::Error::last_os_error())
}

pub fn executable_access_failure(error: std::io::Error) -> std::io::Result<bool> {
    match error.raw_os_error() {
        Some(code) if code == libc::EACCES || code == libc::ENOENT => Ok(false),
        _ => Err(error),
    }
}

pub enum SshConfigListingFailure {
    Task,
    Config(SshConfigError),
}

pub async fn list_ssh_config_hosts_impl() -> Result<SshConfigHosts, SshConfigListingFailure> {
    tokio::task::spawn_blocking(providers_remote::list_ssh_config_hosts)
        .await
        .map_err(|_| SshConfigListingFailure::Task)?
        .map_err(SshConfigListingFailure::Config)
}

pub enum SshProbeFailure<E> {
    Setup(Error),
    Probe(E),
}

pub async fn list_remote_directory_impl<F>(
    request: &RemoteDirectoryRequest,
    discover_ssh_binary: F,
) -> Result<RemoteDirectoryListing, SshProbeFailure<SshDirectoryError>>
where
    F: FnOnce() -> shared_errors::Result<PathBuf>,
{
    let known_hosts = providers_remote::user_known_hosts().map_err(SshProbeFailure::Probe)?;
    let config = SshDirectoryConfig {
        ssh_binary: discover_ssh_binary().map_err(SshProbeFailure::Setup)?,
        known_hosts,
        timeout: REMOTE_DIRECTORY_LISTING_LIMIT,
    };
    providers_remote::list_remote_directory(config, request).await.map_err(SshProbeFailure::Probe)
}

pub async fn effective_ssh_user_impl<F>(
    target: RemoteDeploymentTarget,
    discover_ssh_binary: F,
) -> Result<String, SshProbeFailure<RemoteConnectError>>
where
    F: FnOnce() -> shared_errors::Result<PathBuf>,
{
    let ssh_binary = discover_ssh_binary().map_err(SshProbeFailure::Setup)?;
    let resolved = tokio::task::spawn_blocking(move || {
        providers_remote::resolve_ssh_deployment_target(&ssh_binary, &target)
    })
    .await
    .map_err(|_| SshProbeFailure::Probe(RemoteConnectError::SupervisorStopped))?
    .map_err(SshProbeFailure::Probe)?;
    resolved
        .user()
        .map(str::to_owned)
        .ok_or(SshProbeFailure::Probe(RemoteConnectError::ConsentUnreadable))
}

pub async fn remote_host_specs_impl<F>(
    request: &RemoteHostSpecsRequest,
    discover_ssh_binary: F,
) -> Result<RemoteHostSpecs, SshProbeFailure<SshHostSpecsError>>
where
    F: FnOnce() -> shared_errors::Result<PathBuf>,
{
    let known_hosts = providers_remote::user_known_hosts().map_err(|error| {
        SshProbeFailure::Probe(match error {
            SshDirectoryError::HostTrustUnusable { reason } => {
                SshHostSpecsError::HostTrustUnusable { reason }
            }
            other => SshHostSpecsError::Io {
                operation: RESOLVE_KNOWN_HOSTS,
                source: std::sync::Arc::new(std::io::Error::other(other.to_string())),
            },
        })
    })?;
    let config = SshHostSpecsConfig {
        ssh_binary: discover_ssh_binary().map_err(SshProbeFailure::Setup)?,
        known_hosts,
        timeout: REMOTE_HOST_SPECS_PROBE_LIMIT,
    };
    providers_remote::probe_host_specs(config, request).await.map_err(SshProbeFailure::Probe)
}

#[derive(Debug)]
pub enum RemoteCloneFailure {
    Operation(Error),
    Rpc(Box<RpcErrorResponse>),
}

pub fn remote_code(code: RpcFailureCode) -> (&'static str, ErrorClass) {
    match code {
        RpcFailureCode::InvalidRequest => ("remote_invalid_request", ErrorClass::InvalidInput),
        RpcFailureCode::MethodNotFound => ("remote_method_not_found", ErrorClass::InvalidInput),
        RpcFailureCode::InvalidParameters => {
            ("remote_invalid_parameters", ErrorClass::InvalidInput)
        }
        RpcFailureCode::ExecutionFailed => ("remote_execution_failed", ErrorClass::Internal),
        RpcFailureCode::Unauthorized => ("remote_unauthorized", ErrorClass::Refused),
        RpcFailureCode::OutcomeUnknown => ("remote_outcome_unknown", ErrorClass::Transport),
        RpcFailureCode::WorktreeOccupiedByAgent => {
            ("remote_worktree_occupied_by_agent", ErrorClass::Busy)
        }
        RpcFailureCode::RevertMainlineInvalid => {
            ("revert_mainline_invalid", ErrorClass::InvalidInput)
        }
        RpcFailureCode::RevertMainlineRequired => ("revert_mainline_required", ErrorClass::Refused),
        RpcFailureCode::HostCredentialUnavailable => {
            ("remote_host_credential_unavailable", ErrorClass::Credential)
        }
        RpcFailureCode::GitExit => ("git_exit", ErrorClass::Internal),
    }
}

pub async fn start_remote_clone_impl<F, Fut>(
    request: RemoteCloneRequest,
    request_host: F,
) -> Result<CloneStartOutcome, RemoteCloneFailure>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut: Future<Output = shared_errors::Result<RpcResponse<RepositoryResult>>>,
{
    request.ensure_network_transport().map_err(RemoteCloneFailure::Operation)?;
    let operation = RepositoryOperation::HostClone(CloneOperation::Start(request));
    let response = request_host(operation).await.map_err(RemoteCloneFailure::Operation)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::HostClone(CloneResult::Start(outcome)) => Ok(outcome),
            _ => Err(RemoteCloneFailure::Operation(Error::RemoteTransport {
                reason: REMOTE_CLONE_RESULT_MISMATCH,
            })),
        },
        RpcResponse::Failure(failure) => Err(RemoteCloneFailure::Rpc(Box::new(failure))),
    }
}

pub async fn cancel_remote_clone_impl<F, Fut>(
    job_id: String,
    request_host: F,
) -> Result<CloneCancelOutcome, RemoteCloneFailure>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut: Future<Output = shared_errors::Result<RpcResponse<RepositoryResult>>>,
{
    let job_id = RemoteCloneJobId::try_from(job_id).map_err(RemoteCloneFailure::Operation)?;
    let operation = RepositoryOperation::HostClone(CloneOperation::Cancel(job_id));
    let response = request_host(operation).await.map_err(RemoteCloneFailure::Operation)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::HostClone(CloneResult::Cancel(outcome)) => Ok(outcome),
            _ => Err(RemoteCloneFailure::Operation(Error::RemoteTransport {
                reason: REMOTE_CLONE_RESULT_MISMATCH,
            })),
        },
        RpcResponse::Failure(failure) => Err(RemoteCloneFailure::Rpc(Box::new(failure))),
    }
}
