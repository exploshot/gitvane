use super::{
    ConnectResult, Emit, OwnedConnection, RemoteConnections, RemotePublication, RemoteWindow,
    StagingJob, lock, merge, recover, refused,
};
pub use gitvane_core::remote_connections::RemoteTransportConfig;
pub(crate) use gitvane_core::remote_connections::discover_ssh_binary;
use gitvane_core::remote_reconnect::{
    Intents, ReconnectIntake, ReconnectOutcome, SessionKey, drain_reconnects, drive_reconnect,
};
use gitvane_core::resource_staging::{
    ResourceStagingEvent, ResourceStagingJob, ResourceStagingSink,
};
use providers_remote::{Cancellation, ResourceStagedObserver};
use shared_errors::RemoteConnectError;
use shared_types::remote_connect::{
    RemoteConnectIntent, RemoteConnectionCatalog, RemoteRepositoryEvent,
};
use shared_types::remote_consent::{RemoteDeploymentTarget, ResourceBundleStatus};
use shared_types::{JobCancelRequest, JobId, JobProgress};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio::task::JoinHandle;
use workspace_runtime::recent_repositories::RemoteRecentLocation;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::TransportOperation;

const MAX_WINDOWS: usize = 16;
const MAX_PENDING: usize = 16;
const AUTHORITY_REFUSED: &str = "remote window authority refused";
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(30);
type PublicationFuture = Pin<Box<dyn Future<Output = ConnectResult<RemotePublication>> + Send>>;
pub(super) type Connector =
    Arc<dyn Fn(RemoteWindow, RemoteConnectIntent) -> PublicationFuture + Send + Sync>;
type StagingFuture = Pin<Box<dyn Future<Output = ConnectResult<ResourceBundleStatus>> + Send>>;
pub(super) type Stager = Arc<
    dyn Fn(
            Arc<RemoteTransportConfig>,
            RemoteConnectIntent,
            RemoteDeploymentTarget,
            ResourceStagedObserver,
        ) -> StagingFuture
        + Send
        + Sync,
>;
struct PreparedStaging {
    host: String,
    config: Arc<RemoteTransportConfig>,
    intent: RemoteConnectIntent,
    destination: RemoteDeploymentTarget,
    registration: Arc<StagingJob>,
}
type Cleanup = JoinHandle<ConnectResult<()>>;

#[derive(Clone)]
pub struct RemoteConnectionService(Arc<Service>);
struct Service {
    identity: Arc<()>,
    registry: Arc<RemoteConnections>,
    runtime: Handle,
    connector: Connector,
    stager: Stager,
    config: Option<Arc<RemoteTransportConfig>>,
    windows: Mutex<Vec<Arc<WindowScope>>>,
    closed: AtomicBool,
    observer: AsyncMutex<Option<Cleanup>>,
}
#[derive(Clone)]
pub struct RegisteredRemoteWindow(Arc<WindowScope>);
impl RegisteredRemoteWindow {
    pub fn retire(&self) {
        self.0.retire();
    }

    pub(super) fn is_retired(&self) -> bool {
        self.0.owner.closed.load(Ordering::Acquire)
    }
}
struct WindowScope {
    service: Arc<()>,
    label: String,
    owner: RemoteWindow,
    reconnect_emit: Emit,
    stop: Cancellation,
    attempts: Mutex<Vec<Arc<Attempt>>>,
    intents: Intents,
    staging: Mutex<HashMap<SessionKey, ResourceStagingJob>>,
    closing: AtomicBool,
    observer: AsyncMutex<Option<Cleanup>>,
}
impl WindowScope {
    fn retire(&self) {
        self.owner.closed.store(true, Ordering::Release);
        self.owner.close_outputs();
        self.stop.request();
        recover(&self.intents).clear();
        recover(&self.staging).clear();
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

    async fn reap(&self) -> ConnectResult<()> {
        let mut retained = self.worker.lock().await;
        let Some(worker) = retained.as_mut() else {
            return Ok(());
        };
        let result = worker.await;
        *retained = None;
        match result.map_err(|_| RemoteConnectError::SupervisorStopped)? {
            Ok(()) => Ok(()),
            Err(error) if matches!(error.without_diagnostics(), RemoteConnectError::Cancelled) => {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

impl RemoteConnectionService {
    pub(crate) fn admit_repository(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
    ) -> shared_errors::Result<()> {
        self.authorize(window)?;
        self.0.registry.admit_repository(&window.0.owner, endpoint)
    }
    pub fn new(
        runtime: Handle,
        registry: Arc<RemoteConnections>,
        config: RemoteTransportConfig,
    ) -> Self {
        let owned_registry = Arc::clone(&registry);
        let owned_runtime = runtime.clone();
        let owned_config = Arc::new(config);
        let provision_config = Arc::clone(&owned_config);
        let connector: Connector = Arc::new(move |owner, intent| {
            let config = Arc::clone(&owned_config);
            let registry = Arc::clone(&owned_registry);
            let runtime = owned_runtime.clone();
            Box::pin(async move {
                let owned = gitvane_core::remote_connections::connect_headless_with_resources(
                    config.resolve()?,
                    intent,
                    config.resource_dir.clone(),
                )
                .await?;
                let resource_bundle_status = owned.catalog().resource_bundle_status();
                let connected_destination = owned.connected_destination().clone();
                let parts = owned.into_parts()?;
                registry
                    .prepare_with_resource_status(
                        &runtime,
                        &owner,
                        OwnedConnection {
                            client: parts.client,
                            tunnel: parts.tunnel,
                            daemon: parts.daemon,
                        },
                        resource_bundle_status,
                        Some(connected_destination),
                    )
                    .await
            })
        });
        Self::with_connector_and_config(runtime, registry, connector, Some(provision_config))
    }

    #[cfg(test)]
    pub(super) fn with_connector(
        runtime: Handle,
        registry: Arc<RemoteConnections>,
        connector: Connector,
    ) -> Self {
        Self::with_connector_and_config(runtime, registry, connector, None)
    }

    pub(super) fn with_connector_and_config(
        runtime: Handle,
        registry: Arc<RemoteConnections>,
        connector: Connector,
        config: Option<Arc<RemoteTransportConfig>>,
    ) -> Self {
        let stager: Stager = Arc::new(|config, intent, destination, observer| {
            Box::pin(async move {
                gitvane_core::remote_connections::provision_remote_resources(
                    &config,
                    &intent,
                    &destination,
                    Some(&observer),
                )
                .await
            })
        });
        Self::with_stager(runtime, registry, connector, config, stager)
    }

    pub(super) fn with_stager(
        runtime: Handle,
        registry: Arc<RemoteConnections>,
        connector: Connector,
        config: Option<Arc<RemoteTransportConfig>>,
        stager: Stager,
    ) -> Self {
        Self(Arc::new(Service {
            identity: Arc::new(()),
            registry,
            runtime,
            connector,
            stager,
            config,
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
        let registered = self.scope(label, RemoteWindow::new(window.clone()));
        let weak_service = Arc::downgrade(&self.0);
        let weak_scope = Arc::downgrade(&registered.0);
        window.on_window_event(move |event| {
            if let Some(scope) = weak_scope.upgrade()
                && matches!(event, tauri::WindowEvent::Destroyed)
            {
                scope.retire();
                if let Some(service) = weak_service.upgrade() {
                    RemoteConnectionService(service).destroyed(scope);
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
        let stop = Cancellation::default();
        let intents: Intents = Arc::default();
        let (intake, receiver) = ReconnectIntake::new(Arc::clone(&intents), stop.clone());
        let queue = intake.weak_queue();
        let mut owner = owner;
        let emit = Arc::clone(&owner.emit);
        let reconnect_emit = Arc::clone(&emit);
        owner.emit =
            Arc::new(move |event: RemoteRepositoryEvent| intake.route(event, &*emit, &*emit));
        let registered = RegisteredRemoteWindow(Arc::new(WindowScope {
            service: Arc::clone(&self.0.identity),
            label,
            owner,
            reconnect_emit,
            stop,
            attempts: Mutex::new(Vec::new()),
            intents,
            staging: Mutex::new(HashMap::new()),
            closing: AtomicBool::new(false),
            observer: AsyncMutex::new(None),
        }));
        let weak = Arc::downgrade(&registered.0);
        let weak_service = Arc::downgrade(&self.0);
        self.0.runtime.spawn(drain_reconnects(receiver, queue, move |event, intent| {
            let (weak, weak_service) = (weak.clone(), weak_service.clone());
            async move {
                let Some(scope) = weak.upgrade() else { return ControlFlow::Break(()) };
                let Some(service) = weak_service.upgrade() else { return ControlFlow::Break(()) };
                if let Err(error) =
                    RemoteConnectionService(service).reconnect(scope, event, intent).await
                {
                    eprintln!("remote reconnect failed: {error}");
                }
                ControlFlow::Continue(())
            }
        }));
        registered
    }

    async fn reconnect(
        &self,
        scope: Arc<WindowScope>,
        event: RemoteRepositoryEvent,
        intent: RemoteConnectIntent,
    ) -> ConnectResult<()> {
        let observed = tokio::time::timeout(
            SHUTDOWN_DEADLINE,
            self.0.registry.observe_retired(
                event.session_id().as_str(),
                event.incarnation().as_str(),
                observed_launcher_exit,
            ),
        )
        .await;
        match observed {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => return (scope.reconnect_emit)(event),
            Ok(Err(error)) => {
                return merge(Err(error), (scope.reconnect_emit)(event));
            }
            Err(_) => {
                return merge(
                    Err(RemoteConnectError::Timeout {
                        phase: shared_errors::RemoteConnectPhase::Shutdown,
                        budget: SHUTDOWN_DEADLINE,
                    }),
                    (scope.reconnect_emit)(event),
                );
            }
        }
        let registered = RegisteredRemoteWindow(Arc::clone(&scope));
        let outcome = drive_reconnect(
            &scope.stop,
            || self.0.closed.load(Ordering::Acquire),
            || self.connect(&registered, intent.clone()),
        )
        .await;
        let session_id = event.session_id().as_str().to_owned();
        let incarnation = event.incarnation().as_str().to_owned();
        match outcome {
            ReconnectOutcome::Stopped => Ok(()),
            ReconnectOutcome::Connected(catalog) => {
                let discharged = self.0.registry.discharge_retired(&session_id, &incarnation);
                merge(discharged, (scope.owner.emit)(event.reconnected(catalog)))
            }
            ReconnectOutcome::Failed(error) => {
                let outcome = match (scope.reconnect_emit)(event) {
                    Ok(()) => self.0.registry.discharge_retired(&session_id, &incarnation),
                    Err(emit_error) => Err(emit_error),
                };
                merge(Err(error), outcome)
            }
            ReconnectOutcome::Exhausted => match (scope.reconnect_emit)(event) {
                Ok(()) => self.0.registry.discharge_retired(&session_id, &incarnation),
                Err(error) => Err(error),
            },
        }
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

    fn authorize(&self, window: &RegisteredRemoteWindow) -> shared_errors::Result<()> {
        self.authority(window).map_err(|_| super::transport(AUTHORITY_REFUSED))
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
        let retained_intent = intent.clone();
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
        let publication = receiver.await.map_err(|_| RemoteConnectError::SupervisorStopped)??;
        let catalog = publication.catalog();
        let key =
            (catalog.session_id().as_str().to_owned(), catalog.incarnation().as_str().to_owned());
        {
            let mut intents = lock(&window.0.intents)?;
            if intents.contains_key(&key) {
                return Err(refused("remote session identity already registered"));
            }
            intents.insert(key.clone(), retained_intent.clone());
        }
        let staging = match (publication.connected_destination(), self.0.config.is_some()) {
            (Some(destination), true) => {
                match self.prepare_staging(window, &key, retained_intent, destination) {
                    Ok(prepared) => Some(prepared),
                    Err(error) => {
                        lock(&window.0.intents)?.remove(&key);
                        return Err(error);
                    }
                }
            }
            _ => None,
        };
        match publication.commit() {
            Ok(catalog) => {
                if let Some(prepared) = staging {
                    self.start_staging(&mut recover(&window.0.staging), &key, prepared);
                }
                Ok(catalog)
            }
            Err(error) => {
                lock(&window.0.intents)?.remove(&key);
                Err(error)
            }
        }
    }

    async fn reap_attempts(&self, window: &RegisteredRemoteWindow) -> ConnectResult<()> {
        let attempts = lock(&window.0.attempts)?.clone();
        for attempt in attempts {
            let finished = {
                let worker = attempt.worker.lock().await;
                worker.as_ref().is_none_or(JoinHandle::is_finished)
            };
            if finished {
                let outcome = attempt.reap().await;
                let removed = lock(&window.0.attempts)
                    .map(|mut attempts| attempts.retain(|current| !Arc::ptr_eq(current, &attempt)));
                merge(outcome, removed)?;
            }
        }
        Ok(())
    }

    pub fn live_endpoints(
        &self,
        window: &RegisteredRemoteWindow,
    ) -> shared_errors::Result<HashSet<String>> {
        self.authorize(window)?;
        self.0.registry.live_endpoints(&window.0.owner)
    }

    pub fn unreachable_locations(
        &self,
        window: &RegisteredRemoteWindow,
    ) -> shared_errors::Result<HashSet<RemoteRecentLocation>> {
        self.authorize(window)?;
        self.0.registry.unreachable_locations(&window.0.owner)
    }

    pub async fn request(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<shared_types::remote_protocol::RpcResponse<RepositoryResult>> {
        self.authorize(window)?;
        self.0.registry.request(&window.0.owner, endpoint, operation).await
    }

    fn prepare_staging(
        &self,
        window: &RegisteredRemoteWindow,
        key: &SessionKey,
        intent: RemoteConnectIntent,
        connected_destination: RemoteDeploymentTarget,
    ) -> ConnectResult<PreparedStaging> {
        let config = Arc::clone(
            self.0.config.as_ref().ok_or(RemoteConnectError::ResourceBundleUnavailable)?,
        );
        let registration = Arc::new(self.0.registry.register_staging_job(&window.0.owner, key)?);
        Ok(PreparedStaging {
            host: intent.host().to_owned(),
            config,
            intent,
            destination: connected_destination,
            registration,
        })
    }

    fn start_staging(
        &self,
        jobs: &mut HashMap<SessionKey, ResourceStagingJob>,
        key: &SessionKey,
        prepared: PreparedStaging,
    ) -> ResourceStagingJob {
        let PreparedStaging { host, config, intent, destination, registration } = prepared;
        let stager = Arc::clone(&self.0.stager);
        let progress = Arc::clone(&registration);
        let sink: ResourceStagingSink = Arc::new(move |event| match event {
            ResourceStagingEvent::Progress(files) => progress.report(files),
            ResourceStagingEvent::Completed(_)
            | ResourceStagingEvent::Failed { .. }
            | ResourceStagingEvent::Cancelled => {}
        });
        let settled_host = host.clone();
        let job = ResourceStagingJob::spawn(&self.0.runtime, host, sink, move |observer| {
            let staging = stager(config, intent, destination, observer);
            async move {
                let outcome = tokio::select! {
                    biased;
                    () = registration.interrupted() => Err(RemoteConnectError::Cancelled),
                    outcome = staging => outcome,
                };
                match registration.settle(&settled_host, &outcome) {
                    Ok(()) => outcome,
                    Err(error) => outcome.and(Err(error)),
                }
            }
        });
        jobs.insert(key.clone(), job.clone());
        job
    }

    fn stage_resources(
        &self,
        window: &RegisteredRemoteWindow,
        key: &SessionKey,
        intent: RemoteConnectIntent,
        connected_destination: RemoteDeploymentTarget,
    ) -> ConnectResult<ResourceStagingJob> {
        let mut jobs = lock(&window.0.staging)?;
        if let Some(job) = jobs.get(key)
            && job.reusable()
        {
            return Ok(job.clone());
        }
        let prepared = self.prepare_staging(window, key, intent, connected_destination)?;
        Ok(self.start_staging(&mut jobs, key, prepared))
    }

    pub async fn provision_worker_resources(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
    ) -> ConnectResult<ResourceBundleStatus> {
        self.authority(window)?;
        let key = self
            .0
            .registry
            .session_key_for_endpoint(&window.0.owner, endpoint)
            .map_err(|_| RemoteConnectError::InvalidCatalog)?;
        self.0.config.as_ref().ok_or(RemoteConnectError::ResourceBundleUnavailable)?;
        let intent = {
            let intents = lock(&window.0.intents)?;
            lock(&window.0.staging)?.retain(|session, _| intents.contains_key(session));
            intents.get(&key).cloned().ok_or(RemoteConnectError::InvalidCatalog)?
        };
        let connected_destination = self
            .0
            .registry
            .connected_destination_for_endpoint(&window.0.owner, endpoint)
            .map_err(|_| RemoteConnectError::InvalidCatalog)?;
        let job = self.stage_resources(window, &key, intent, connected_destination)?;
        let staged = job.wait().await?;
        let current = self
            .0
            .registry
            .session_key_for_endpoint(&window.0.owner, endpoint)
            .map_err(|_| RemoteConnectError::InvalidCatalog)?;
        if current != key {
            return Err(RemoteConnectError::InvalidCatalog);
        }
        Ok(staged)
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
        self.authorize(window)?;
        self.0.registry.request_bound(&window.0.owner, endpoint, operation).await
    }

    pub(super) fn subscribe_worker_output(
        &self,
        window: &RegisteredRemoteWindow,
        send: super::workers::SendOutput,
    ) -> shared_errors::Result<super::workers::RemoteWorkerSubscription> {
        self.authorize(window)?;
        window.0.owner.subscribe_output(send)
    }

    pub(super) fn acknowledge_worker_output(
        &self,
        window: &RegisteredRemoteWindow,
        subscription: u64,
        delivered: u64,
    ) -> shared_errors::Result<()> {
        self.authorize(window)?;
        window.0.owner.acknowledge_output(subscription, delivered)
    }

    pub async fn request_host(
        &self,
        window: &RegisteredRemoteWindow,
        session_id: &str,
        incarnation: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<shared_types::remote_protocol::RpcResponse<RepositoryResult>> {
        self.authorize(window)?;
        self.0.registry.request_host(&window.0.owner, session_id, incarnation, operation).await
    }

    pub(crate) async fn request_job(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        job: JobId,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<shared_types::remote_protocol::RpcResponse<RepositoryResult>> {
        self.authorize(window)?;
        self.0.registry.request_job(&window.0.owner, endpoint, job, operation).await
    }

    pub(crate) async fn request_transport(
        &self,
        window: &RegisteredRemoteWindow,
        endpoint: &str,
        job: Option<JobId>,
        operation: TransportOperation,
    ) -> shared_errors::Result<super::TransportReply> {
        self.authorize(window)?;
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
        self.authorize(window)?;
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
        let result = match tokio::time::timeout(SHUTDOWN_DEADLINE, &mut *worker).await {
            Ok(result) => result,
            Err(_) => {
                return Err(RemoteConnectError::Timeout {
                    phase: shared_errors::RemoteConnectPhase::Shutdown,
                    budget: SHUTDOWN_DEADLINE,
                });
            }
        };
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
    let result = match tokio::time::timeout(SHUTDOWN_DEADLINE, &mut *worker).await {
        Ok(result) => result,
        Err(_) => {
            return Err(RemoteConnectError::Timeout {
                phase: shared_errors::RemoteConnectPhase::Shutdown,
                budget: SHUTDOWN_DEADLINE,
            });
        }
    };
    *retained = None;
    result.map_err(|_| RemoteConnectError::SupervisorStopped)?
}

fn observed_launcher_exit(error: &RemoteConnectError) -> bool {
    match error.without_diagnostics() {
        RemoteConnectError::LauncherExited => true,
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            observed_launcher_exit(primary)
                && matches!(
                    cleanup.without_diagnostics(),
                    RemoteConnectError::Exited {
                        phase: shared_errors::RemoteConnectPhase::Launch,
                        ..
                    }
                )
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "../tests/private/remote_connection_service.rs"]
mod tests;
