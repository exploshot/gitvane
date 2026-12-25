use crate::remote_consent::DaemonDeploymentConsent;
use crate::ssh_connect_trace::ConnectTrace;
use crate::ssh_tail::loss_tail;
use crate::{
    Cancellation, OwnedRemoteDaemon, RejectedDaemonArtifact, RemoteClient, SshHostCapabilities,
    SshStagingConfig, SshTunnel, SshTunnelConfig, TransportLimits, VerifiedDaemonArtifact,
    VerifiedResourceBundle, discover_ssh_host_for_consent, prepare_and_launch,
    resolve_ssh_deployment_target, select_daemon_artifact, stage_daemon,
};
use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::remote_connect::{RemoteConnectIntent, RemoteConnectionCatalog};
use shared_types::remote_consent::{
    MAX_REMOTE_CONSENT_ARTIFACTS, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
    ResourceBundleStatus,
};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RpcOperation,
};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
const NONCE_BYTES: usize = 16;
const EXIT_CODE_UNKNOWN: &str = "unknown";
pub(crate) const ATTEMPT_LIMIT: Duration = Duration::from_secs(1800);
pub(crate) const TUNNEL_START: Duration = Duration::from_secs(30);
pub(crate) const AUTH_LIMIT: Duration = Duration::from_secs(30);
const CLIENT_GRACE: Duration = Duration::from_secs(5);
pub(crate) const CLEANUP_OBSERVATION: Duration = Duration::from_secs(45);
type Result<T> = std::result::Result<T, Error>;

pub struct SshConnectConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    pub rejected_artifacts: Vec<RejectedDaemonArtifact>,
    pub client_version: ProtocolText,
    pub limits: TransportLimits,
    pub consent: Arc<dyn DaemonDeploymentConsent>,
}
pub struct RemoteConnectionParts<P, R> {
    pub client: RemoteClient<P, R>,
    pub tunnel: SshTunnel,
    pub daemon: OwnedRemoteDaemon,
}
pub struct OwnedRemoteConnection<P, R>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    parts: Option<RemoteConnectionParts<P, R>>,
    catalog: RemoteConnectionCatalog,
    connected_destination: RemoteDeploymentTarget,
    consent_request: RemoteDeploymentConsentRequest,
    runtime: Handle,
    deployment: Option<ConnectedDeployment>,
}
pub struct ConnectedDeployment {
    pub capabilities: SshHostCapabilities,
    pub artifact: Arc<VerifiedDaemonArtifact>,
    pub resources: std::result::Result<VerifiedResourceBundle, ResourceBundleStatus>,
}
impl<P, R> OwnedRemoteConnection<P, R>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    pub fn catalog(&self) -> &RemoteConnectionCatalog {
        &self.catalog
    }
    pub fn consent_request(&self) -> &RemoteDeploymentConsentRequest {
        &self.consent_request
    }
    pub fn take_deployment(&mut self) -> Result<ConnectedDeployment> {
        self.deployment.take().ok_or(Error::SupervisorStopped)
    }
    pub fn connected_destination(&self) -> &RemoteDeploymentTarget {
        &self.connected_destination
    }
    pub fn daemon_exit_report(&self) -> Result<String> {
        let daemon = &self.parts.as_ref().ok_or(Error::SupervisorStopped)?.daemon;
        let tail = daemon.stderr_tail();
        let exit_code = match daemon.exit_code() {
            Some(code) => code.to_string(),
            None => EXIT_CODE_UNKNOWN.to_owned(),
        };
        let mut report = format!("daemon running: {}, exit code: {exit_code}", daemon.is_running());
        if let Some(sanitized) = loss_tail(&tail) {
            report.push_str(", stderr: ");
            report.push_str(sanitized.text.trim());
        }
        Ok(report)
    }
    pub fn parts(&self) -> Result<&RemoteConnectionParts<P, R>> {
        self.parts.as_ref().ok_or(Error::SupervisorStopped)
    }
    pub fn client(&self) -> Result<&RemoteClient<P, R>> {
        Ok(&self.parts.as_ref().ok_or(Error::SupervisorStopped)?.client)
    }
    pub fn client_mut(&mut self) -> Result<&mut RemoteClient<P, R>> {
        Ok(&mut self.parts.as_mut().ok_or(Error::SupervisorStopped)?.client)
    }
    pub fn into_parts(mut self) -> Result<RemoteConnectionParts<P, R>> {
        self.parts.take().ok_or(Error::SupervisorStopped)
    }
    pub async fn shutdown(mut self) -> Result<()> {
        let parts = self.parts.take().ok_or(Error::SupervisorStopped)?;
        let task = self.runtime.spawn(cleanup(parts, Ok(())));
        tokio::time::timeout(CLEANUP_OBSERVATION, task)
            .await
            .map_err(|_| Error::Timeout { phase: Phase::Shutdown, budget: CLEANUP_OBSERVATION })?
            .map_err(|_| Error::SupervisorStopped)?
    }

    pub async fn shutdown_complete(mut self) -> Result<()> {
        let parts = self.parts.take().ok_or(Error::SupervisorStopped)?;
        self.runtime.spawn(cleanup(parts, Ok(()))).await.map_err(|_| Error::SupervisorStopped)?
    }
}
impl<P, R> Drop for OwnedRemoteConnection<P, R>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    fn drop(&mut self) {
        if let Some(parts) = self.parts.take() {
            self.runtime.spawn(cleanup(parts, Ok(())));
        }
    }
}
struct StopOnDrop(Cancellation);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

pub async fn connect_owned_remote<P, R>(
    config: SshConnectConfig,
    intent: RemoteConnectIntent,
) -> Result<OwnedRemoteConnection<P, R>>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    connect_owned_remote_inner(config, intent, None).await
}

pub async fn connect_owned_remote_with_resources<P, R>(
    config: SshConnectConfig,
    intent: RemoteConnectIntent,
    resource_dir: PathBuf,
) -> Result<OwnedRemoteConnection<P, R>>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    connect_owned_remote_inner(config, intent, Some(resource_dir)).await
}

async fn connect_owned_remote_inner<P, R>(
    config: SshConnectConfig,
    intent: RemoteConnectIntent,
    resource_dir: Option<PathBuf>,
) -> Result<OwnedRemoteConnection<P, R>>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    let runtime = Handle::try_current().map_err(|_| Error::SupervisorStopped)?;
    let stop = Cancellation::default();
    let _guard = StopOnDrop(stop.clone());
    let (sender, receiver) = oneshot::channel();
    let trace = ConnectTrace::new(intent.host());
    let worker_trace = trace.clone();
    runtime.spawn(async move {
        let result = connect::<P, R>(config, intent, resource_dir, stop, worker_trace).await;
        match sender.send(result) {
            Ok(()) => Ok(()),
            Err(Ok(owned)) => owned.shutdown().await,
            Err(Err(error)) => Err(error),
        }
    });
    tokio::time::timeout(ATTEMPT_LIMIT, receiver)
        .await
        .map_err(|_| trace.attempt_timeout(ATTEMPT_LIMIT))?
        .map_err(|_| Error::SupervisorStopped)?
}
async fn connect<P, R>(
    config: SshConnectConfig,
    intent: RemoteConnectIntent,
    resource_dir: Option<PathBuf>,
    stop: Cancellation,
    trace: ConnectTrace,
) -> Result<OwnedRemoteConnection<P, R>>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    validate_artifacts(&config.artifacts)?;
    config.limits.validate()?;
    let target = RemoteDeploymentTarget::new(
        intent.host().to_owned(),
        intent.user().map(str::to_owned),
        intent.port(),
    )?;
    let ssh_binary = config.ssh_binary.clone();
    let resolution_target = target.clone();
    let resolved = trace
        .step(Phase::Capability, async {
            tokio::task::spawn_blocking(move || {
                resolve_ssh_deployment_target(&ssh_binary, &resolution_target)
            })
            .await
            .map_err(|_| Error::ConsentUnreadable)?
        })
        .await?;
    let deployment_intent = intent.with_destination(
        intent.host().to_owned(),
        resolved.user().ok_or(Error::ConsentUnreadable)?.to_owned(),
        resolved.port(),
    )?;
    let staging = SshStagingConfig {
        ssh_binary: config.ssh_binary.clone(),
        known_hosts: config.known_hosts.clone(),
        intent: deployment_intent.clone(),
        pinned_host: Some(resolved.host().to_owned()),
        pinned_proxy_command: resolved.proxy_command().map(str::to_owned),
        pinned_proxy_jump: resolved.proxy_jump().map(str::to_owned),
    };
    let capabilities = trace
        .step(
            Phase::Capability,
            discover_ssh_host_for_consent(
                &target,
                &resolved,
                config.ssh_binary.clone(),
                config.known_hosts.clone(),
                &config.artifacts,
            ),
        )
        .await?;
    cancelled(&stop)?;
    let artifact = select_daemon_artifact(
        &config.artifacts,
        &config.rejected_artifacts,
        capabilities.target(),
    )?;
    let resources = match resource_dir {
        Some(directory) => {
            let target = capabilities.target();
            tokio::task::spawn_blocking(move || VerifiedResourceBundle::inspect(&directory, target))
                .await
                .map_err(|_| Error::SupervisorStopped)?
        }
        None => Err(ResourceBundleStatus::Missing),
    };
    let resource_bundle_status = match &resources {
        Ok(_) => ResourceBundleStatus::Available,
        Err(status) => *status,
    };
    let deployment = ConnectedDeployment {
        capabilities: capabilities.clone(),
        artifact: Arc::clone(&artifact),
        resources,
    };
    let request = crate::daemon_deployment_consent_request(resolved.clone(), &config.artifacts)?
        .for_discovered_host(
            capabilities.target(),
            capabilities.uid(),
            capabilities.runtime_base(),
        )?
        .with_host_keys(capabilities.host_keys().to_vec())?
        .with_resource_bundle_status(resource_bundle_status);
    let consent_token = config.consent.authorize(&request)?;
    let (consent, used) = (Arc::clone(&config.consent), request.clone());
    tokio::task::spawn_blocking(move || consent.consume_one_connection(&used))
        .await
        .map_err(|_| Error::ConsentUnreadable)??;
    let staged = trace
        .step(Phase::Upload, stage_daemon(staging, capabilities, artifact, &consent_token))
        .await?;
    if stop.requested() {
        return match staged.cleanup().await {
            Ok(()) => Err(Error::Cancelled),
            Err(cleanup) => Err(combine(Error::Cancelled, cleanup)),
        };
    }
    let daemon = trace
        .step(Phase::Preparation, prepare_and_launch(staged, deployment_intent.clone()))
        .await?;
    if stop.requested() {
        return Err(stop_daemon(daemon, Error::Cancelled).await);
    }
    let tunnel_config = SshTunnelConfig {
        ssh_binary: config.ssh_binary,
        known_hosts: config.known_hosts,
        host: intent.host().to_owned(),
        user: deployment_intent.user().map(str::to_owned),
        port: deployment_intent.port(),
        pinned_host: Some(resolved.host().to_owned()),
        pinned_proxy_command: resolved.proxy_command().map(str::to_owned),
        pinned_proxy_jump: resolved.proxy_jump().map(str::to_owned),
        remote_socket: PathBuf::from(daemon.socket_path()),
        startup_timeout: TUNNEL_START,
    };
    let tunnel_span = trace.begin(Phase::Tunnel);
    let (tunnel, stream) = match SshTunnel::open_owned(tunnel_config).await {
        Ok(pair) => {
            tunnel_span.succeed();
            pair
        }
        Err(primary) => return Err(stop_daemon(daemon, tunnel_span.fail(primary)).await),
    };
    let hello = match hello(config.client_version) {
        Ok(hello) => hello,
        Err(primary) => {
            drop(stream);
            return Err(cleanup_without_client(tunnel, daemon, primary).await);
        }
    };
    if stop.requested() {
        drop(stream);
        return Err(cleanup_without_client(tunnel, daemon, Error::Cancelled).await);
    }
    let handshake_span = trace.begin(Phase::Authentication);
    let result = tokio::time::timeout(
        AUTH_LIMIT,
        RemoteClient::connect_private_stream(stream, daemon.secret(), hello, config.limits),
    )
    .await;
    let client: RemoteClient<P, R> = match result {
        Ok(Ok(client)) => {
            handshake_span.succeed();
            client
        }
        Ok(Err(primary)) => {
            let primary = handshake_span.fail(primary.into());
            return Err(cleanup_without_client(tunnel, daemon, primary).await);
        }
        Err(_) => {
            let primary = handshake_span
                .fail(Error::Timeout { phase: Phase::Authentication, budget: AUTH_LIMIT });
            return Err(cleanup_without_client(tunnel, daemon, primary).await);
        }
    };
    let catalog_span = trace.begin(Phase::Catalog);
    let catalog = ProtocolText::try_from(daemon.expected_version().to_owned())
        .map_err(Error::Protocol)
        .and_then(|version| {
            RemoteConnectionCatalog::from_authenticated(
                client.welcome(),
                client.repository_grants(),
                &version,
            )
        })
        .and_then(|catalog| {
            let binding = catalog.repositories().first().ok_or(Error::InvalidCatalog)?;
            if binding.label() != intent.repository().label()
                || binding.repository_path() != intent.repository().path()
            {
                return Err(Error::InvalidCatalog);
            }
            Ok(catalog)
        });
    let parts = RemoteConnectionParts { client, tunnel, daemon };
    let catalog = match catalog {
        Ok(catalog) => {
            catalog_span.succeed();
            catalog
        }
        Err(primary) => {
            let primary = catalog_span.fail(primary);
            return cleanup(parts, Err(primary)).await.and_then(|()| Err(Error::InvalidCatalog));
        }
    };
    if stop.requested() {
        return cleanup(parts, Err(Error::Cancelled)).await.and_then(|()| Err(Error::Cancelled));
    }
    Ok(OwnedRemoteConnection {
        parts: Some(parts),
        catalog: catalog.with_resource_bundle_status(resource_bundle_status),
        connected_destination: resolved,
        consent_request: request,
        runtime: Handle::current(),
        deployment: Some(deployment),
    })
}
fn validate_artifacts(artifacts: &[Arc<VerifiedDaemonArtifact>]) -> Result<()> {
    if artifacts.is_empty() || artifacts.len() > MAX_REMOTE_CONSENT_ARTIFACTS {
        return Err(Error::InvalidIntent { field: "artifacts" });
    }
    for (index, artifact) in artifacts.iter().enumerate() {
        if artifacts[..index]
            .iter()
            .any(|previous| previous.manifest().target() == artifact.manifest().target())
        {
            return Err(Error::InvalidIntent { field: "artifacts" });
        }
    }
    Ok(())
}
fn hello(client_version: ProtocolText) -> Result<ClientHello> {
    let mut bytes = [0; NONCE_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| Error::Io {
        phase: Phase::Authentication,
        operation: "handshake_randomness",
        source: std::io::ErrorKind::Other.into(),
    })?;
    let nonce: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from(nonce)?,
        client_version,
    })
}
fn cancelled(stop: &Cancellation) -> Result<()> {
    if stop.requested() { Err(Error::Cancelled) } else { Ok(()) }
}
async fn stop_daemon(daemon: OwnedRemoteDaemon, primary: Error) -> Error {
    match daemon.shutdown().await {
        Ok(_) => primary,
        Err(cleanup) => combine(primary, cleanup),
    }
}
async fn cleanup_without_client(
    tunnel: SshTunnel,
    daemon: OwnedRemoteDaemon,
    primary: Error,
) -> Error {
    let primary = match daemon.shutdown().await {
        Ok(_) => primary,
        Err(cleanup) => combine(primary, cleanup),
    };
    match tunnel.shutdown().await {
        Ok(_) => primary,
        Err(cleanup) => combine(primary, cleanup.into()),
    }
}
async fn cleanup<P, R>(parts: RemoteConnectionParts<P, R>, mut outcome: Result<()>) -> Result<()>
where
    P: RpcOperation + Clone + Serialize + Send + 'static,
    R: DeserializeOwned + Send + 'static,
{
    let RemoteConnectionParts { client, tunnel, daemon } = parts;
    let joined = tokio::time::timeout(CLIENT_GRACE, client.shutdown()).await;
    let retry = joined.is_err();
    outcome = merge(
        outcome,
        match joined {
            Ok(result) => settle_closed_peer(result),
            Err(_) => Err(Error::Timeout { phase: Phase::Shutdown, budget: CLIENT_GRACE }),
        },
    );
    outcome = merge(outcome, daemon.shutdown().await.map(|_| ()));
    outcome = merge(outcome, tunnel.shutdown().await.map(|_| ()).map_err(Error::Tunnel));
    if retry {
        outcome = merge(outcome, bounded_shutdown_retry(client.shutdown(), CLIENT_GRACE).await);
    }
    outcome
}

pub async fn bounded_shutdown_retry<F>(retry: F, limit: Duration) -> Result<()>
where
    F: Future<Output = shared_errors::Result<()>>,
{
    tokio::time::timeout(limit, retry)
        .await
        .map_err(|_| Error::Timeout { phase: Phase::Shutdown, budget: limit })
        .and_then(settle_closed_peer)
}
fn settle_closed_peer(result: shared_errors::Result<()>) -> Result<()> {
    match result {
        Err(shared_errors::Error::RemotePeerClosed) => Ok(()),
        other => other.map_err(Error::Protocol),
    }
}
fn merge(primary: Result<()>, next: Result<()>) -> Result<()> {
    match (primary, next) {
        (Ok(()), next) => next,
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(combine(primary, cleanup)),
    }
}
fn combine(primary: Error, cleanup: Error) -> Error {
    Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(cleanup) }
}
