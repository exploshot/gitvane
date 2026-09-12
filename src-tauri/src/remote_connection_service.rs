use super::{
    lock, merge, refused, ConnectResult, OwnedConnection, RemoteConnections, RemotePublication,
    RemoteWindow,
};
use providers_remote::{
    connect_owned_remote, Cancellation, DaemonDeploymentConsent, SshConnectConfig, TransportLimits,
    VerifiedDaemonArtifact,
};
use shared_errors::RemoteConnectError;
use shared_types::remote_connect::{RemoteConnectIntent, RemoteConnectionCatalog};
use shared_types::remote_protocol::ProtocolText;
use shared_types::{JobCancelRequest, JobId, JobProgress};
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::TransportOperation;

const MAX_WINDOWS: usize = 16;
const MAX_PENDING: usize = 16;
const SSH_BINARY_NAME: &str = "ssh";
const SSH_SEARCH_PATH_UNSET: &str = "PATH is not set; cannot locate the ssh binary";
const SSH_BINARY_MISSING: &str = "no executable ssh binary found on PATH";
const EXECUTABLE_PERMISSION_BITS: u32 = 0o111;
type PublicationFuture = Pin<Box<dyn Future<Output = ConnectResult<RemotePublication>> + Send>>;
pub(super) type Connector =
    Arc<dyn Fn(RemoteWindow, RemoteConnectIntent) -> PublicationFuture + Send + Sync>;
type Cleanup = JoinHandle<ConnectResult<()>>;

#[derive(Clone)]
pub struct RemoteConnectionService(Arc<Service>);
struct Service {
    identity: Arc<()>,
    registry: Arc<RemoteConnections>,
    runtime: Handle,
    connector: Connector,
    windows: Mutex<Vec<Arc<WindowScope>>>,
    closed: AtomicBool,
    observer: AsyncMutex<Option<Cleanup>>,
}
#[derive(Clone)]
pub struct RegisteredRemoteWindow(Arc<WindowScope>);
struct WindowScope {
    service: Arc<()>,
    label: String,
    owner: RemoteWindow,
    stop: Cancellation,
    attempts: Mutex<Vec<Arc<Attempt>>>,
    closing: AtomicBool,
    observer: AsyncMutex<Option<Cleanup>>,
}
impl WindowScope {
    fn retire(&self) {
        self.owner.closed.store(true, Ordering::Release);
        self.owner.close_outputs();
        self.stop.request();
    }
}
impl Drop for WindowScope {
    fn drop(&mut self) {
        self.retire();
    }
}
struct Attempt {
    worker: AsyncMutex<Option<Cleanup>>,
}
impl Attempt {
    async fn observe(&self) -> ConnectResult<()> {
        let mut retained = self.worker.lock().await;
        let Some(worker) = retained.as_mut() else {
            return Ok(());
        };
        let result = worker.await;
        *retained = None;
        result.map_err(|_| RemoteConnectError::SupervisorStopped)?
    }
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

pub struct RemoteTransportConfig {
    pub known_hosts: PathBuf,
    pub artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    pub client_version: ProtocolText,
    pub limits: TransportLimits,
    pub consent: Arc<dyn DaemonDeploymentConsent>,
}
impl RemoteTransportConfig {
    fn resolve(&self) -> ConnectResult<SshConnectConfig> {
        if self.artifacts.is_empty() {
            return Err(shared_errors::Error::RemoteDaemonArtifactUnavailable.into());
        }
        Ok(SshConnectConfig {
            ssh_binary: discover_ssh_binary()?,
            known_hosts: self.known_hosts.clone(),
            artifacts: self.artifacts.clone(),
            client_version: self.client_version.clone(),
            limits: self.limits.clone(),
            consent: Arc::clone(&self.consent),
        })
    }
}

pub(super) fn discover_ssh_binary() -> shared_errors::Result<PathBuf> {
    let search_path = std::env::var_os("PATH").ok_or_else(|| shared_errors::Error::Validation {
        reason: SSH_SEARCH_PATH_UNSET.to_owned(),
    })?;
    std::env::split_paths(&search_path)
        .map(|directory| directory.join(SSH_BINARY_NAME))
        .find(|candidate| is_executable_file(candidate))
        .ok_or_else(|| shared_errors::Error::Validation { reason: SSH_BINARY_MISSING.to_owned() })
}

fn is_executable_file(candidate: &Path) -> bool {
    candidate.metadata().is_ok_and(|metadata| {
        metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_PERMISSION_BITS != 0
    })
}

impl RemoteConnectionService {
    pub fn new(
        runtime: Handle,
        registry: Arc<RemoteConnections>,
        config: RemoteTransportConfig,
    ) -> Self {
        let owned_registry = Arc::clone(&registry);
        let owned_runtime = runtime.clone();
        let owned_config = Arc::new(config);
        let connector: Connector = Arc::new(move |owner, intent| {
            let config = Arc::clone(&owned_config);
            let registry = Arc::clone(&owned_registry);
            let runtime = owned_runtime.clone();
            Box::pin(async move {
                let owned = connect_owned_remote::<RepositoryOperation, RepositoryResult>(
                    config.resolve()?,
                    intent,
                )
                .await?;
                let parts = owned.into_parts()?;
                registry
                    .prepare(
                        &runtime,
                        &owner,
                        OwnedConnection {
                            client: parts.client,
                            tunnel: parts.tunnel,
                            daemon: parts.daemon,
                        },
                    )
                    .await
            })
        });
        Self::with_connector(runtime, registry, connector)
    }

    pub(super) fn with_connector(
        runtime: Handle,
        registry: Arc<RemoteConnections>,
        connector: Connector,
    ) -> Self {
        Self(Arc::new(Service {
            identity: Arc::new(()),
            registry,
            runtime,
            connector,
            windows: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            observer: AsyncMutex::new(None),
        }))
    }

    pub async fn register_window(
        &self,
        window: tauri::Window,
    ) -> ConnectResult<RegisteredRemoteWindow> {
        let label = window.label().to_owned();
        self.release_window(&label).await?;
        let registered = self.scope(label, RemoteWindow::new(window.clone()));
        let weak_service = Arc::downgrade(&self.0);
        let weak_scope = Arc::downgrade(&registered.0);
        window.on_window_event(move |event| {
            if let Some(scope) = weak_scope.upgrade() {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    scope.retire();
                    if let Some(service) = weak_service.upgrade() {
                        RemoteConnectionService(service).destroyed(scope);
                    }
                }
            }
        });
        self.insert(registered).await
    }

    fn destroyed(&self, scope: Arc<WindowScope>) {
        scope.retire();
        let registry = Arc::clone(&self.0.registry);
        let runtime = self.0.runtime.clone();
        self.0.runtime.spawn(async move { begin_close(&runtime, registry, &scope).await });
    }

    pub(super) fn scope(&self, label: String, owner: RemoteWindow) -> RegisteredRemoteWindow {
        RegisteredRemoteWindow(Arc::new(WindowScope {
            service: Arc::clone(&self.0.identity),
            label,
            owner,
            stop: Cancellation::default(),
            attempts: Mutex::new(Vec::new()),
            closing: AtomicBool::new(false),
            observer: AsyncMutex::new(None),
        }))
    }

    async fn reap_windows(&self) -> ConnectResult<()> {
        let retired: Vec<_> =
            lock(&self.0.windows)?.iter().filter(|scope| scope.stop.requested()).cloned().collect();
        for scope in retired {
            begin_close(&self.0.runtime, Arc::clone(&self.0.registry), &scope).await;
            let outcome = observe_close(&scope).await;
            let removed = lock(&self.0.windows)
                .map(|mut windows| windows.retain(|current| !Arc::ptr_eq(current, &scope)));
            merge(outcome, removed)?;
        }
        Ok(())
    }

    pub(super) async fn insert(
        &self,
        registered: RegisteredRemoteWindow,
    ) -> ConnectResult<RegisteredRemoteWindow> {
        self.reap_windows().await?;
        let mut windows = lock(&self.0.windows)?;
        if self.0.closed.load(Ordering::Acquire) || registered.0.stop.requested() {
            return Err(refused("remote service or window closed"));
        }
        if windows.len() >= MAX_WINDOWS
            || windows.iter().any(|scope| scope.label == registered.0.label)
        {
            return Err(refused("remote window already registered or capacity reached"));
        }
        windows.push(Arc::clone(&registered.0));
        Ok(registered)
    }

    fn authority(&self, window: &RegisteredRemoteWindow) -> ConnectResult<()> {
        if !Arc::ptr_eq(&window.0.service, &self.0.identity) {
            return Err(refused("remote window belongs to another service"));
        }
        Ok(())
    }

    pub async fn connect(
        &self,
        window: &RegisteredRemoteWindow,
        intent: RemoteConnectIntent,
    ) -> ConnectResult<RemoteConnectionCatalog> {
        self.authority(window)?;
        self.reap_attempts(window).await?;
        let stop = Cancellation::default();
        let _cancel = CancelOnDrop(stop.clone());
        let (sender, receiver) = oneshot::channel();
        {
            let mut attempts = lock(&window.0.attempts)?;
            if self.0.closed.load(Ordering::Acquire) || window.0.stop.requested() {
                return Err(refused("remote window closed"));
            }
            if attempts.len() >= MAX_PENDING {
                return Err(refused("remote attempt capacity reached"));
            }
            let factory = Arc::clone(&self.0.connector);
            let owner = window.0.owner.clone();
            let window_stop = window.0.stop.clone();
            let worker = self.0.runtime.spawn(async move {
                let result = if stop.requested() || window_stop.requested() {
                    Err(RemoteConnectError::Cancelled)
                } else {
                    let result = factory(owner, intent).await;
                    match result {
                        Ok(publication) if stop.requested() || window_stop.requested() => {
                            drop(publication);
                            Err(RemoteConnectError::Cancelled)
                        }
                        result => result,
                    }
                };
                match sender.send(result) {
                    Ok(()) => Ok(()),
                    Err(Ok(publication)) => {
                        drop(publication);
                        Err(RemoteConnectError::Cancelled)
                    }
                    Err(Err(error)) => Err(error),
                }
            });
            attempts.push(Arc::new(Attempt { worker: AsyncMutex::new(Some(worker)) }));
        }
        receiver.await.map_err(|_| RemoteConnectError::SupervisorStopped)??.commit()
    }

    async fn reap_attempts(&self, window: &RegisteredRemoteWindow) -> ConnectResult<()> {
        let attempts = lock(&window.0.attempts)?.clone();
        for attempt in attempts {
            let finished = {
                let worker = attempt.worker.lock().await;
                worker.as_ref().is_none_or(JoinHandle::is_finished)
            };
            if finished {
                let outcome = attempt.observe().await;
                let removed = lock(&window.0.attempts)
                    .map(|mut attempts| attempts.retain(|current| !Arc::ptr_eq(current, &attempt)));
                merge(outcome, removed)?;
            }
        }
        Ok(())
    }

    pub async fn request(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<shared_types::remote_protocol::RpcResponse<RepositoryResult>> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        self.0.registry.request(&window.0.owner, endpoint, operation).await
    }

    pub async fn request_bound(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<(
        shared_types::remote_protocol::RpcResponse<RepositoryResult>,
        super::workers::RemoteWorkerOrigin,
    )> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        self.0.registry.request_bound(&window.0.owner, endpoint, operation).await
    }

    pub(super) fn subscribe_worker_output(
        &self,
        window: &RegisteredRemoteWindow,
        send: super::workers::SendOutput,
    ) -> shared_errors::Result<super::workers::RemoteWorkerSubscription> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        window.0.owner.subscribe_output(send)
    }

    pub(super) fn acknowledge_worker_output(
        &self,
        window: &RegisteredRemoteWindow,
        subscription: u64,
        delivered: u64,
    ) -> shared_errors::Result<()> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        window.0.owner.acknowledge_output(subscription, delivered)
    }

    pub async fn request_host(
        &self,
        window: &RegisteredRemoteWindow,
        session_id: &str,
        incarnation: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<shared_types::remote_protocol::RpcResponse<RepositoryResult>> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        self.0.registry.request_host(&window.0.owner, session_id, incarnation, operation).await
    }

    pub(crate) async fn request_job(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        job: JobId,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<shared_types::remote_protocol::RpcResponse<RepositoryResult>> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        self.0.registry.request_job(&window.0.owner, endpoint, job, operation).await
    }

    pub(crate) async fn request_transport(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        job: Option<JobId>,
        operation: TransportOperation,
    ) -> shared_errors::Result<super::TransportReply> {
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        self.0.registry.request_transport(&window.0.owner, endpoint, job, operation).await
    }

    pub(crate) fn poll_job(
        &self,
        window: Option<&RegisteredRemoteWindow>,
        job: &JobId,
    ) -> shared_errors::Result<Option<JobProgress>> {
        let owner = self.owner(window)?;
        self.0.registry.poll_job(owner, job)
    }

    pub(crate) fn cancel_job(
        &self,
        window: Option<&RegisteredRemoteWindow>,
        request: &JobCancelRequest,
    ) -> shared_errors::Result<Option<JobProgress>> {
        let owner = self.owner(window)?;
        self.0.registry.cancel_job(owner, request)
    }

    pub(crate) fn reserve_local_job(
        &self,
        job: &JobId,
    ) -> shared_errors::Result<super::LocalJobReservation> {
        self.0.registry.reserve_local_job(job)
    }

    fn owner<'a>(
        &self,
        window: Option<&'a RegisteredRemoteWindow>,
    ) -> shared_errors::Result<Option<&'a RemoteWindow>> {
        let Some(window) = window else {
            return Ok(None);
        };
        self.authority(window).map_err(|_| super::transport("remote window authority refused"))?;
        Ok(Some(&window.0.owner))
    }

    pub async fn close_window(&self, window: &RegisteredRemoteWindow) -> ConnectResult<()> {
        self.authority(window)?;
        window.0.retire();
        begin_close(&self.0.runtime, Arc::clone(&self.0.registry), &window.0).await;
        let result = observe_close(&window.0).await;
        let removed = lock(&self.0.windows)
            .map(|mut windows| windows.retain(|scope| !Arc::ptr_eq(scope, &window.0)));
        merge(result, removed)
    }

    pub async fn release_window(&self, label: &str) -> ConnectResult<()> {
        let scope = lock(&self.0.windows)?.iter().find(|scope| scope.label == label).cloned();
        let Some(scope) = scope else {
            return Ok(());
        };
        scope.retire();
        begin_close(&self.0.runtime, Arc::clone(&self.0.registry), &scope).await;
        let result = observe_close(&scope).await;
        let removed = lock(&self.0.windows)
            .map(|mut windows| windows.retain(|current| !Arc::ptr_eq(current, &scope)));
        merge(result, removed)
    }

    pub async fn shutdown(&self) -> ConnectResult<()> {
        self.0.closed.store(true, Ordering::Release);
        let windows = lock(&self.0.windows)?.clone();
        for window in &windows {
            window.retire();
        }
        let mut observer = self.0.observer.lock().await;
        if observer.is_none() {
            let registry = Arc::clone(&self.0.registry);
            let runtime = self.0.runtime.clone();
            *observer = Some(runtime.clone().spawn(async move {
                let mut result = Ok(());
                for window in windows {
                    begin_close(&runtime, Arc::clone(&registry), &window).await;
                    result = merge(result, observe_close(&window).await);
                }
                merge(result, registry.shutdown().await)
            }));
        }
        let worker = observer.as_mut().ok_or(RemoteConnectError::SupervisorStopped)?;
        let result = worker.await;
        *observer = None;
        result.map_err(|_| RemoteConnectError::SupervisorStopped)?
    }
}

async fn begin_close(runtime: &Handle, registry: Arc<RemoteConnections>, scope: &WindowScope) {
    let mut observer = scope.observer.lock().await;
    if scope.closing.swap(true, Ordering::AcqRel) {
        return;
    }
    let attempts = lock(&scope.attempts).map(|attempts| attempts.clone());
    let owner = scope.owner.clone();
    *observer = Some(runtime.spawn(async move {
        let mut result = Ok(());
        match attempts {
            Ok(attempts) => {
                for attempt in attempts {
                    result = merge(result, attempt.observe().await);
                }
            }
            Err(error) => result = Err(error),
        }
        merge(result, registry.close_window(&owner).await)
    }));
}
async fn observe_close(scope: &WindowScope) -> ConnectResult<()> {
    let mut retained = scope.observer.lock().await;
    let Some(worker) = retained.as_mut() else {
        return Ok(());
    };
    let result = worker.await;
    *retained = None;
    result.map_err(|_| RemoteConnectError::SupervisorStopped)?
}

#[cfg(test)]
#[path = "../tests/private/remote_connection_service.rs"]
mod tests;
