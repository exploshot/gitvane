use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use gitvane_core::remote_connections::{
    self as core, RemoteCloneFailure, SshConfigListingFailure, SshProbeFailure,
};
use gitvane_core::remote_loss::{
    ProcessEvidence, RemoteLossEvidence, RemoteLossLog, classify_loss,
};
use gitvane_core::remote_repository_events::RepositoryEventHub;
use providers_remote::{
    Cancellation, ClientCloneProgress, ClientInvalidations, ClientWorkerOutput, OwnedRemoteDaemon,
    RemoteClient, SshTunnel, StagedFiles,
};
use shared_errors::{
    Error, MessageAudience, RemoteConnectError as ConnectError, RemoteConnectPhase, SshConfigError,
    SshDirectoryError, SshHostSpecsError,
};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneProgressFrame, CloneStartOutcome, REMOTE_CLONE_PROGRESS_EVENT,
    RemoteCloneRequest,
};
use shared_types::remote_connect::{
    REMOTE_REPOSITORY_EVENT, RemoteConnectFailure, RemoteConnectIntent, RemoteConnectionCatalog,
    RemoteDirectoryListing, RemoteDirectoryRequest, RemoteDisconnectReason, RemoteLossCause,
    RemoteLossLimit, RemoteRepositoryEvent, SshConfigHosts, resource_staging_query_key,
};
use shared_types::remote_consent::{RemoteDeploymentTarget, ResourceBundleStatus};
use shared_types::remote_events::RepositoryInvalidation;
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};
use shared_types::remote_leases::LeaseControlOperation;
use shared_types::remote_protocol::{
    ProtocolText, RemoteGrantId, RpcErrorResponse, RpcFailureCode, RpcResponse,
};
use shared_types::remote_workers::WorkerControlOperation;
use shared_types::{
    JobCancelRequest, JobId, JobProgress, PullStatus, RepositoryEndpoint, parse_repository_endpoint,
};
use tauri::ipc::Channel;
use tauri::{Emitter, State};
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio::task::JoinHandle;
use workspace_runtime::flow_remote::FlowOperation;
use workspace_runtime::local_check_remote::LocalCheckOperation;
use workspace_runtime::recent_repositories::RemoteRecentLocation;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use crate::error::{IpcError, IpcErrorCode};
use crate::unreachable_recents::UnreachableRecents;

const MAX_CONNECTIONS: usize = 16;
const MAX_RETAINED_CLEANUP_ERRORS: usize = MAX_CONNECTIONS;
const CLIENT_GRACE: Duration = Duration::from_secs(5);
const EXIT_SETTLE: Duration = Duration::from_millis(250);
const EXIT_POLL: Duration = Duration::from_millis(20);
const STATE_UNAVAILABLE: &str = "remote state unavailable";
const OUTCOME_UNKNOWN: &str = "remote mutation outcome unknown; it was not retried";
const REGISTRY_CLOSED: &str = "remote registry closed";
const READ_JOB_ONLY: &str = "remote read jobs accept only repository reads";
const TRANSPORT_JOB: &str = "remote pulls require a job identity; fetch and push accept none";
const HOST_CREDENTIAL_UNAVAILABLE: &str = "remote host credentials are unavailable";
const INVALID_JOB_FAILURE_CODE: &str = "remote job failure code is invalid";
type ConnectResult<T> = std::result::Result<T, ConnectError>;
type Client = RemoteClient<RepositoryOperation, RepositoryResult>;
type Emit = Arc<dyn Fn(RemoteRepositoryEvent) -> ConnectResult<()> + Send + Sync>;
type EmitCloneProgress = Arc<dyn Fn(CloneProgressFrame) -> ConnectResult<()> + Send + Sync>;
type Streams = workers::Streams<ClientInvalidations, ClientCloneProgress>;
type Delivery = workers::Delivery<RepositoryInvalidation, CloneProgressFrame>;
#[cfg(not(test))]
type DaemonOwner = OwnedRemoteDaemon;
#[cfg(test)]
type DaemonOwner = tests::DaemonOwner;

#[derive(Clone)]
pub struct RemoteWindow {
    identity: Arc<()>,
    closed: Arc<AtomicBool>,
    emit: Emit,
    emit_clone_progress: EmitCloneProgress,
    outputs: Arc<Mutex<workers::OutputOwner>>,
}
impl RemoteWindow {
    pub fn new(window: tauri::Window) -> Self {
        let progress_window = window.clone();
        let events = RepositoryEventHub::default();
        events.subscribe_for_life(Arc::new(move |event| {
            window.emit(REMOTE_REPOSITORY_EVENT, event.clone()).map_err(|source| ConnectError::Io {
                phase: RemoteConnectPhase::Shutdown,
                operation: "emit_remote_repository_event",
                source: std::io::Error::other(source),
            })
        }));
        Self {
            identity: Arc::new(()),
            closed: Arc::new(AtomicBool::new(false)),
            emit: Arc::new(move |event| events.publish(&event)),
            emit_clone_progress: Arc::new(move |frame| {
                progress_window.emit(REMOTE_CLONE_PROGRESS_EVENT, frame).map_err(|source| {
                    ConnectError::Io {
                        phase: RemoteConnectPhase::Shutdown,
                        operation: "emit_remote_clone_progress_event",
                        source: std::io::Error::other(source),
                    }
                })
            }),
            outputs: Arc::default(),
        }
    }
    fn subscribe_output(
        &self,
        send: workers::SendOutput,
    ) -> shared_errors::Result<workers::RemoteWorkerSubscription> {
        if self.closed.load(Ordering::Acquire) {
            return Err(transport(REGISTRY_CLOSED));
        }
        self.outputs.lock().map_err(|_| transport(STATE_UNAVAILABLE))?.subscribe_channel(send)
    }
    fn acknowledge_output(&self, subscription: u64, delivered: u64) -> shared_errors::Result<()> {
        let mut outputs = self.outputs.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        outputs.acknowledge(subscription, delivered)
    }
    fn output_ready(&self) -> shared_errors::Result<()> {
        self.outputs.lock().map_err(|_| transport(STATE_UNAVAILABLE))?.ready()
    }
    fn close_outputs(&self) {
        recover(&self.outputs).close();
    }
}

pub struct OwnedConnection {
    pub client: Client,
    pub tunnel: SshTunnel,
    pub daemon: OwnedRemoteDaemon,
}
struct Session {
    client: Arc<Client>,
    catalog: RemoteConnectionCatalog,
    connected_destination: Option<RemoteDeploymentTarget>,
    owner: RemoteWindow,
    active: AtomicBool,
    published: AtomicBool,
    alive: AtomicBool,
    stop: Cancellation,
    activation: Notify,
    loss_log: Arc<RemoteLossLog>,
    worker: AsyncMutex<Option<JoinHandle<ConnectResult<()>>>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.request();
    }
}
impl Session {
    fn recent_location(&self) -> Option<RemoteRecentLocation> {
        let destination = self.connected_destination.as_ref()?;
        let repository = self.catalog.repositories().first()?;
        Some(RemoteRecentLocation::new(
            destination.host(),
            destination.user(),
            destination.port(),
            repository.repository_path(),
        ))
    }
    fn request_stop(&self) {
        self.active.store(false, Ordering::Release);
        self.stop.request();
    }
    async fn observe(&self) -> ConnectResult<()> {
        let mut retained = self.worker.lock().await;
        let worker = retained.as_mut().ok_or_else(|| refused("remote cleanup already observed"))?;
        let result = worker.await;
        *retained = None;
        result.map_err(|_| ConnectError::SupervisorStopped)?
    }
}
#[derive(Clone)]
struct Binding {
    session: Arc<Session>,
    grant: RemoteGrantId,
}
enum EndpointGrant {
    Current(Binding),
    Retired,
    Foreign,
    Unknown,
}
#[derive(Default)]
struct Connections {
    sessions: HashMap<(String, String), Arc<Session>>,
    retired_sessions: HashMap<(String, String), Vec<Weak<()>>>,
    endpoints: HashMap<String, Binding>,
    retired_endpoints: HashMap<String, Vec<Weak<()>>>,
    unreachable: UnreachableRecents,
    jobs: read_jobs::ReadJobs,
    closed: bool,
}
impl Connections {
    fn grant(&self, owner: &RemoteWindow, endpoint: &str) -> EndpointGrant {
        if let Some(binding) = self.endpoints.get(endpoint)
            && Arc::ptr_eq(&owner.identity, &binding.session.owner.identity)
        {
            return EndpointGrant::Current(binding.clone());
        }
        if was_granted(self.retired_endpoints.get(endpoint).map(Vec::as_slice), &owner.identity) {
            return EndpointGrant::Retired;
        }
        if self.endpoints.contains_key(endpoint) {
            return EndpointGrant::Foreign;
        }
        EndpointGrant::Unknown
    }
    fn bound(&self, owner: &RemoteWindow, endpoint: &str) -> shared_errors::Result<Binding> {
        match self.grant(owner, endpoint) {
            EndpointGrant::Current(binding)
                if !self.closed
                    && !owner.closed.load(Ordering::Acquire)
                    && binding.session.active.load(Ordering::Acquire) =>
            {
                Ok(binding)
            }
            EndpointGrant::Current(_) | EndpointGrant::Retired => Err(Error::RemotePeerClosed),
            EndpointGrant::Foreign | EndpointGrant::Unknown => {
                Err(Error::RepositoryNotInSession { path: None })
            }
        }
    }
    fn admit_repository(&self, owner: &RemoteWindow, endpoint: &str) -> shared_errors::Result<()> {
        self.read_binding(owner, endpoint).map(|_| ())
    }
    fn live_endpoints(&self, owner: &RemoteWindow) -> HashSet<String> {
        self.endpoints
            .keys()
            .filter(|endpoint| self.bound(owner, endpoint).is_ok())
            .cloned()
            .collect()
    }
    fn unreachable_locations(&self, owner: &RemoteWindow) -> HashSet<RemoteRecentLocation> {
        self.unreachable.locations(&owner.identity)
    }
    fn live_locations(&self, owner: &Arc<()>) -> HashSet<RemoteRecentLocation> {
        self.sessions
            .values()
            .filter(|session| {
                Arc::ptr_eq(&session.owner.identity, owner)
                    && session.published.load(Ordering::Acquire)
                    && session.alive.load(Ordering::Acquire)
            })
            .filter_map(|session| session.recent_location())
            .collect()
    }
    fn remember_unreachable(&mut self, session: &Session) {
        let Some(location) = session.recent_location() else {
            return;
        };
        let live = self.live_locations(&session.owner.identity);
        self.unreachable.remember(&session.owner.identity, location, &live);
    }
    fn read_binding(&self, owner: &RemoteWindow, endpoint: &str) -> shared_errors::Result<Binding> {
        if let EndpointGrant::Current(binding) = self.grant(owner, endpoint)
            && !binding.session.published.load(Ordering::Acquire)
        {
            return Err(Error::RemoteSessionUnavailable);
        }
        self.bound(owner, endpoint)
    }
    fn non_read_binding(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
    ) -> shared_errors::Result<Binding> {
        self.read_binding(owner, endpoint).map_err(|error| match error {
            Error::RemotePeerClosed => Error::RemoteSessionUnavailable,
            other => other,
        })
    }
    fn fence(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
        session: &Arc<Session>,
    ) -> shared_errors::Result<()> {
        let binding = self.bound(owner, endpoint)?;
        if !Arc::ptr_eq(&binding.session, session) {
            return Err(Error::RemotePeerClosed);
        }
        Ok(())
    }
    fn retire_endpoints(&mut self, session: &Arc<Session>) {
        let key = session_key(&session.catalog);
        if session.published.load(Ordering::Acquire)
            && self.sessions.get(&key).is_some_and(|current| Arc::ptr_eq(current, session))
        {
            remember_grant(self.retired_sessions.entry(key).or_default(), &session.owner.identity);
        }
        self.endpoints.retain(|endpoint, binding| {
            if !Arc::ptr_eq(&binding.session, session) {
                return true;
            }
            if session.published.load(Ordering::Acquire) {
                remember_grant(
                    self.retired_endpoints.entry(endpoint.clone()).or_default(),
                    &session.owner.identity,
                );
            }
            false
        });
    }
}
fn was_granted(owners: Option<&[Weak<()>]>, owner: &Arc<()>) -> bool {
    owners.is_some_and(|owners| {
        owners.iter().any(|identity| {
            identity.upgrade().is_some_and(|identity| Arc::ptr_eq(&identity, owner))
        })
    })
}
fn remember_grant(owners: &mut Vec<Weak<()>>, owner: &Arc<()>) {
    owners.retain(|identity| identity.strong_count() > 0);
    if !owners.iter().any(|identity| identity.ptr_eq(&Arc::downgrade(owner))) {
        owners.push(Arc::downgrade(owner));
    }
}
struct ConnectedResources {
    resource_bundle_status: ResourceBundleStatus,
    connected_destination: Option<RemoteDeploymentTarget>,
}

#[derive(Default)]
pub struct RemoteConnections {
    state: Arc<Mutex<Connections>>,
    observer: AsyncMutex<Option<JoinHandle<ConnectResult<()>>>>,
    unreported: Mutex<HashMap<(String, String), ConnectError>>,
    loss_log: Arc<RemoteLossLog>,
}

pub struct RemotePublication {
    state: Weak<Mutex<Connections>>,
    session: Arc<Session>,
    committed: bool,
}
impl RemotePublication {
    pub fn catalog(&self) -> &RemoteConnectionCatalog {
        &self.session.catalog
    }
    pub fn connected_destination(&self) -> Option<RemoteDeploymentTarget> {
        self.session.connected_destination.clone()
    }
    pub fn commit(mut self) -> ConnectResult<RemoteConnectionCatalog> {
        let state = self.state.upgrade().ok_or(ConnectError::SupervisorStopped)?;
        let mut state = lock(&state)?;
        let key = session_key(&self.session.catalog);
        let current =
            state.sessions.get(&key).ok_or_else(|| refused("remote candidate retired"))?;
        if state.closed
            || self.session.owner.closed.load(Ordering::Acquire)
            || !Arc::ptr_eq(current, &self.session)
            || !self.session.alive.load(Ordering::Acquire)
            || self.session.stop.requested()
        {
            return Err(refused("remote candidate retired"));
        }
        self.session.published.store(true, Ordering::Release);
        self.session.active.store(true, Ordering::Release);
        if let Some(location) = self.session.recent_location() {
            state.unreachable.forget(&self.session.owner.identity, &location);
        }
        self.session.activation.notify_one();
        self.committed = true;
        Ok(self.session.catalog.clone())
    }
}
impl Drop for RemotePublication {
    fn drop(&mut self) {
        if !self.committed {
            self.session.request_stop();
        }
    }
}

impl RemoteConnections {
    pub(crate) fn live_endpoints(
        &self,
        owner: &RemoteWindow,
    ) -> shared_errors::Result<HashSet<String>> {
        Ok(self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?.live_endpoints(owner))
    }
    pub(crate) fn unreachable_locations(
        &self,
        owner: &RemoteWindow,
    ) -> shared_errors::Result<HashSet<RemoteRecentLocation>> {
        Ok(self
            .state
            .lock()
            .map_err(|_| transport(STATE_UNAVAILABLE))?
            .unreachable_locations(owner))
    }
    pub(crate) fn admit_repository(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
    ) -> shared_errors::Result<()> {
        remote_only(endpoint)?;
        self.state
            .lock()
            .map_err(|_| transport(STATE_UNAVAILABLE))?
            .admit_repository(owner, endpoint)
    }
    pub fn with_loss_log(loss_log: Arc<RemoteLossLog>) -> Self {
        Self { loss_log, ..Self::default() }
    }

    pub async fn prepare(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        owned: OwnedConnection,
    ) -> ConnectResult<RemotePublication> {
        self.prepare_with_resource_status(
            runtime,
            owner,
            owned,
            ResourceBundleStatus::Unknown,
            None,
        )
        .await
    }

    pub async fn prepare_with_resource_status(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        owned: OwnedConnection,
        resource_bundle_status: ResourceBundleStatus,
        connected_destination: Option<RemoteDeploymentTarget>,
    ) -> ConnectResult<RemotePublication> {
        let OwnedConnection { client, tunnel, daemon } = owned;
        #[cfg(test)]
        let daemon = DaemonOwner::Prepared(daemon);
        self.prepare_owned(
            runtime,
            owner,
            client,
            tunnel,
            daemon,
            ConnectedResources { resource_bundle_status, connected_destination },
        )
        .await
    }

    async fn prepare_owned(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        mut client: Client,
        tunnel: SshTunnel,
        daemon: DaemonOwner,
        resources: ConnectedResources,
    ) -> ConnectResult<RemotePublication> {
        let ConnectedResources { resource_bundle_status, connected_destination } = resources;
        let catalog = ProtocolText::try_from(daemon.expected_version().to_owned())
            .map_err(ConnectError::Protocol)
            .and_then(|version| {
                RemoteConnectionCatalog::from_authenticated(
                    client.welcome(),
                    client.repository_grants(),
                    &version,
                )
            });
        let invalidations = client.take_invalidations();
        let progress = client.take_clone_progress();
        let outputs = client.take_worker_output();
        let client = Arc::new(client);
        let (catalog, streams, outputs) = match (catalog, invalidations, progress, outputs) {
            (Ok(catalog), Some(invalidations), Some(progress), Some(outputs)) => (
                catalog.with_resource_bundle_status(resource_bundle_status),
                Streams::new(invalidations, progress),
                outputs,
            ),
            (catalog, _, _, _) => {
                let primary = match catalog {
                    Err(error) => error,
                    Ok(_) => ConnectError::InvalidCatalog,
                };
                return runtime
                    .spawn(async move { cleanup(client, tunnel, daemon, Err(primary)).await })
                    .await
                    .map_err(|_| ConnectError::SupervisorStopped)?
                    .and_then(|()| Err(ConnectError::InvalidCatalog));
            }
        };
        let session = Arc::new(Session {
            client,
            catalog,
            connected_destination,
            owner: owner.clone(),
            active: AtomicBool::new(false),
            published: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            stop: Cancellation::default(),
            activation: Notify::new(),
            loss_log: Arc::clone(&self.loss_log),
            worker: AsyncMutex::new(None),
        });
        let worker_session = Arc::clone(&session);
        let state = Arc::downgrade(&self.state);
        let worker = runtime.spawn(async move {
            supervise(state, worker_session, streams, outputs, tunnel, daemon).await
        });
        let mut guard = RemotePublication {
            state: Arc::downgrade(&self.state),
            session: Arc::clone(&session),
            committed: false,
        };
        *session.worker.lock().await = Some(worker);
        let inserted = self.reap_finished().await.and_then(|()| {
            let mut state = lock(&self.state)?;
            if state.closed
                || session.owner.closed.load(Ordering::Acquire)
                || state.sessions.len() >= MAX_CONNECTIONS
                || !session.alive.load(Ordering::Acquire)
            {
                return Err(refused("remote registry closed or full"));
            }
            let key = session_key(&session.catalog);
            if state.sessions.contains_key(&key)
                || session
                    .catalog
                    .repositories()
                    .iter()
                    .any(|binding| state.endpoints.contains_key(binding.endpoint()))
            {
                return Err(refused("remote session already registered"));
            }
            for repository in session.catalog.repositories() {
                state.endpoints.insert(
                    repository.endpoint().to_owned(),
                    Binding { session: Arc::clone(&session), grant: repository.grant_id().clone() },
                );
            }
            state.sessions.insert(key, Arc::clone(&session));
            Ok(())
        });
        if let Err(primary) = inserted {
            guard.session.request_stop();
            let worker = runtime.spawn(async move { merge(Err(primary), session.observe().await) });
            guard.committed = true;
            return worker
                .await
                .map_err(|_| ConnectError::SupervisorStopped)?
                .and_then(|()| Err(ConnectError::SupervisorStopped));
        }
        Ok(guard)
    }

    pub async fn request(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        let (response, _origin) = self.request_bound(owner, endpoint, operation).await?;
        Ok(response)
    }

    pub fn session_key_for_endpoint(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
    ) -> shared_errors::Result<(String, String)> {
        remote_only(endpoint)?;
        let state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        let binding = state.read_binding(owner, endpoint)?;
        Ok(session_key(&binding.session.catalog))
    }

    pub fn connected_destination_for_endpoint(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
    ) -> shared_errors::Result<RemoteDeploymentTarget> {
        remote_only(endpoint)?;
        let state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        let binding = state.read_binding(owner, endpoint)?;
        binding.session.connected_destination.clone().ok_or(Error::RemoteSessionUnavailable)
    }

    pub async fn request_bound(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<(RpcResponse<RepositoryResult>, workers::RemoteWorkerOrigin)> {
        remote_only(endpoint)?;
        let binding = {
            let state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
            if matches!(
                &operation,
                RepositoryOperation::Read(_)
                    | RepositoryOperation::ReadInLane { .. }
                    | RepositoryOperation::LocalCheck(LocalCheckOperation::List)
                    | RepositoryOperation::Flow(
                        FlowOperation::Get { .. }
                            | FlowOperation::List { .. }
                            | FlowOperation::ForRun { .. },
                    )
            ) {
                state.read_binding(owner, endpoint)?
            } else {
                state.non_read_binding(owner, endpoint)?
            }
        };
        if launches(&operation) {
            owner.output_ready()?;
        }
        let origin =
            workers::RemoteWorkerOrigin::bound(&binding.session.catalog, endpoint, &binding.grant);
        let response =
            binding.session.client.request(binding.grant.clone(), operation.clone()).await?;
        if fenced(&operation) {
            self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?.fence(
                owner,
                endpoint,
                &binding.session,
            )?;
        }
        Ok((matched(response, &operation)?, origin))
    }

    pub async fn request_job(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
        job: JobId,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        remote_only(endpoint)?;
        if !matches!(
            operation,
            RepositoryOperation::Read(_) | RepositoryOperation::ReadInLane { .. }
        ) {
            return Err(Error::Validation { reason: READ_JOB_ONLY.to_owned() });
        }
        let (binding, stop, registration) = {
            let mut state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
            let binding = state.read_binding(owner, endpoint)?;
            let local_known = crate::ipc::dispatch::local_job_known(&job)?;
            let session = Arc::downgrade(&binding.session);
            let (stop, registration) = state.jobs.register(
                &job,
                &owner.identity,
                session,
                local_known,
                read_jobs::JobKind::Read,
            )?;
            (binding, stop, registration)
        };
        let _abandon =
            AbandonOnDrop { state: Arc::downgrade(&self.state), job: job.clone(), registration };
        let request = binding.session.client.request(binding.grant.clone(), operation.clone());
        let response = tokio::select! {
            biased;
            response = request => Some(response),
            () = stop.cancelled() => None,
        };
        let mut state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        let Some(response) = response else {
            let interruption = state.jobs.interrupted(&job, registration)?;
            state.fence(owner, endpoint, &binding.session)?;
            return Err(interruption);
        };
        let fence = state.fence(owner, endpoint, &binding.session);
        let response = response.and_then(|response| matched(response, &operation));
        let failure = match &response {
            Ok(RpcResponse::Success(_)) => None,
            Ok(RpcResponse::Failure(failure)) => Some(job_failure(failure)?),
            Err(error) => {
                Some((error.user_message(MessageAudience::Local), error.code().to_owned()))
            }
        };
        let completion = state.jobs.complete(&job, registration, fence.is_ok(), failure);
        if matches!(&response, Err(Error::RemoteTransport { .. } | Error::RemoteProtocol { .. })) {
            return response;
        }
        fence?;
        completion?;
        response
    }

    pub(crate) async fn request_transport(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
        job: Option<JobId>,
        operation: TransportOperation,
    ) -> shared_errors::Result<TransportReply> {
        remote_only(endpoint)?;
        if matches!(
            operation,
            TransportOperation::Pull { .. } | TransportOperation::PullAbortingConflicts { .. }
        ) != job.is_some()
        {
            return Err(Error::Validation { reason: TRANSPORT_JOB.to_owned() });
        }
        let operation = RepositoryOperation::Transport(operation);
        let Some(job) = job else {
            let binding = self
                .state
                .lock()
                .map_err(|_| transport(STATE_UNAVAILABLE))?
                .non_read_binding(owner, endpoint)?;
            let response =
                binding.session.client.request(binding.grant.clone(), operation.clone()).await;
            return transport_reply(response, &operation);
        };
        let (binding, stop, registration) = {
            let mut state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
            let binding = state.non_read_binding(owner, endpoint)?;
            let local_known = crate::ipc::dispatch::local_job_known(&job)?;
            let session = Arc::downgrade(&binding.session);
            let (stop, registration) = state.jobs.register(
                &job,
                &owner.identity,
                session,
                local_known,
                read_jobs::JobKind::Transport,
            )?;
            (binding, stop, registration)
        };
        let _abandon =
            AbandonOnDrop { state: Arc::downgrade(&self.state), job: job.clone(), registration };
        let request = binding.session.client.request(binding.grant.clone(), operation.clone());
        let response = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            response = request => Some(response),
        };
        let reply = match response {
            Some(response) => transport_reply(response, &operation),
            None => Ok(TransportReply::OutcomeUnknown),
        };
        let settlement = transport_settlement(&reply)?;
        let mut state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        state.jobs.settle_transport(&job, registration, settlement)?;
        reply
    }

    pub(crate) fn register_staging_job(
        &self,
        owner: &RemoteWindow,
        key: &(String, String),
    ) -> ConnectResult<StagingJob> {
        let mut state = lock(&self.state)?;
        let session = state
            .sessions
            .get(key)
            .filter(|session| Arc::ptr_eq(&session.owner.identity, &owner.identity))
            .cloned()
            .ok_or_else(|| refused("remote session unavailable for staging"))?;
        let job = state
            .jobs
            .next_staging_job(&resource_staging_query_key(&key.0, &key.1))
            .map_err(ConnectError::Protocol)?;
        let local_known =
            crate::ipc::dispatch::local_job_known(&job).map_err(ConnectError::Protocol)?;
        let (stop, registration) = state
            .jobs
            .register(
                &job,
                &owner.identity,
                Arc::downgrade(&session),
                local_known,
                read_jobs::JobKind::Staging,
            )
            .map_err(ConnectError::Protocol)?;
        drop(state);
        let staging = StagingJob { state: Arc::downgrade(&self.state), job, registration, stop };
        if session.published.load(Ordering::Acquire) {
            let event = session.catalog.staging_job_registered(staging.job.clone())?;
            (session.owner.emit)(event)?;
        }
        Ok(staging)
    }

    pub fn poll_job(
        &self,
        owner: Option<&RemoteWindow>,
        job: &JobId,
    ) -> shared_errors::Result<Option<JobProgress>> {
        let state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        state.jobs.poll(job, owner.map(|owner| &owner.identity))
    }

    pub fn cancel_job(
        &self,
        owner: Option<&RemoteWindow>,
        request: &JobCancelRequest,
    ) -> shared_errors::Result<Option<JobProgress>> {
        let mut state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
        state.jobs.cancel(request, owner.map(|owner| &owner.identity))
    }

    pub fn reserve_local_job(&self, job: &JobId) -> shared_errors::Result<LocalJobReservation> {
        self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?.jobs.reserve_local(job)?;
        Ok(LocalJobReservation { state: Arc::downgrade(&self.state), job: job.clone() })
    }

    pub async fn request_host(
        &self,
        owner: &RemoteWindow,
        session_id: &str,
        incarnation: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        let session = {
            let state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
            let key = (session_id.to_owned(), incarnation.to_owned());
            let session = state.sessions.get(&key);
            if let Some(session) = session
                && Arc::ptr_eq(&owner.identity, &session.owner.identity)
            {
                if state.closed
                    || owner.closed.load(Ordering::Acquire)
                    || !session.active.load(Ordering::Acquire)
                {
                    return Err(Error::RemotePeerClosed);
                }
                Arc::clone(session)
            } else if was_granted(
                state.retired_sessions.get(&key).map(Vec::as_slice),
                &owner.identity,
            ) {
                return Err(Error::RemotePeerClosed);
            } else if session.is_some() {
                return Err(transport("remote connection belongs to another window"));
            } else {
                return Err(transport("remote connection not registered"));
            }
        };
        let grant = session.client.host_grant().clone();
        let response = session.client.request(grant, operation.clone()).await?;
        {
            let state = self.state.lock().map_err(|_| transport(STATE_UNAVAILABLE))?;
            if state.closed || owner.closed.load(Ordering::Acquire) {
                if fenced(&operation) {
                    return Err(Error::RemotePeerClosed);
                }
                return Err(transport(OUTCOME_UNKNOWN));
            }
            if !session.active.load(Ordering::Acquire)
                || !state
                    .sessions
                    .get(&(session_id.to_owned(), incarnation.to_owned()))
                    .is_some_and(|current| Arc::ptr_eq(current, &session))
            {
                return Err(Error::RemotePeerClosed);
            }
        }
        matched(response, &operation)
    }

    async fn reap_finished(&self) -> ConnectResult<()> {
        let sessions: Vec<_> = lock(&self.state)?
            .sessions
            .values()
            .filter(|session| !session.alive.load(Ordering::Acquire))
            .cloned()
            .collect();
        self.observe_sessions(sessions).await
    }

    async fn observe_sessions(&self, sessions: Vec<Arc<Session>>) -> ConnectResult<()> {
        let mut retained = self.observer.lock().await;
        self.observe_retained(&mut retained, sessions).await
    }

    async fn observe_retained(
        &self,
        retained: &mut Option<JoinHandle<ConnectResult<()>>>,
        sessions: Vec<Arc<Session>>,
    ) -> ConnectResult<()> {
        if let Some(worker) = retained.as_mut() {
            let result = worker.await;
            *retained = None;
            result.map_err(|_| ConnectError::SupervisorStopped)??;
        }
        let sessions = {
            let state = lock(&self.state)?;
            sessions
                .into_iter()
                .filter(|session| {
                    state.sessions.values().any(|current| Arc::ptr_eq(current, session))
                })
                .collect::<Vec<_>>()
        };
        if sessions.is_empty() {
            return Ok(());
        }
        let state = Arc::downgrade(&self.state);
        let worker =
            retained.insert(tokio::spawn(async move { observe_all(state, sessions).await }));
        let result = worker.await;
        *retained = None;
        result.map_err(|_| ConnectError::SupervisorStopped)?
    }

    pub async fn shutdown(&self) -> ConnectResult<()> {
        let stopped = self.stop_sessions(None).await;
        match lock(&self.unreported) {
            Ok(mut unreported) => {
                unreported.drain().fold(stopped, |outcome, (_, error)| merge(outcome, Err(error)))
            }
            Err(error) => merge(stopped, Err(error)),
        }
    }
    pub async fn observe_retired(
        &self,
        session_id: &str,
        incarnation: &str,
        replaceable: fn(&ConnectError) -> bool,
    ) -> ConnectResult<bool> {
        let key = (session_id.to_owned(), incarnation.to_owned());
        let session = lock(&self.state)?
            .sessions
            .get(&key)
            .cloned()
            .ok_or_else(|| refused("remote session no longer registered"))?;
        if session.active.load(Ordering::Acquire) {
            return Err(refused("remote session has not retired"));
        }
        let mut retained = self.observer.lock().await;
        match self.observe_retained(&mut retained, vec![session]).await {
            Ok(()) => Ok(false),
            Err(error) => {
                let replace = replaceable(&error);
                self.retain_cleanup_error(key, error)?;
                Ok(replace)
            }
        }
    }
    fn retain_cleanup_error(
        &self,
        key: (String, String),
        error: ConnectError,
    ) -> ConnectResult<()> {
        let mut unreported = lock(&self.unreported)?;
        retain_unreported(&mut unreported, key, error)
    }
    pub fn discharge_retired(&self, session_id: &str, incarnation: &str) -> ConnectResult<()> {
        lock(&self.unreported)?
            .remove(&(session_id.to_owned(), incarnation.to_owned()))
            .map(|_| ())
            .ok_or_else(|| refused("retired session outcome not retained"))
    }
    pub async fn close_window(&self, owner: &RemoteWindow) -> ConnectResult<()> {
        owner.closed.store(true, Ordering::Release);
        owner.close_outputs();
        self.stop_sessions(Some(owner)).await
    }
    async fn stop_sessions(&self, owner: Option<&RemoteWindow>) -> ConnectResult<()> {
        let sessions = {
            let mut state = lock(&self.state)?;
            if owner.is_none() {
                state.closed = true;
            }
            let sessions: Vec<_> = state
                .sessions
                .values()
                .filter(|session| {
                    owner.is_none_or(|owner| Arc::ptr_eq(&owner.identity, &session.owner.identity))
                })
                .cloned()
                .collect();
            for session in &sessions {
                session.request_stop();
                state.retire_endpoints(session);
            }
            state.jobs.stop_owner(owner.map(|owner| &owner.identity));
            for session in &sessions {
                state.retire_endpoints(session);
            }
            sessions
        };
        self.observe_sessions(sessions).await
    }
}

async fn observe_all(
    state: Weak<Mutex<Connections>>,
    sessions: Vec<Arc<Session>>,
) -> ConnectResult<()> {
    let mut outcome = Ok(());
    for session in sessions {
        outcome = merge(outcome, session.observe().await);
        let removed = match state.upgrade() {
            Some(state) => lock(&state).map(|mut state| {
                state.retire_endpoints(&session);
                state.sessions.retain(|_, current| !Arc::ptr_eq(current, &session));
            }),
            None => Ok(()),
        };
        outcome = merge(outcome, removed);
    }
    outcome
}

enum LockPoison {
    Propagate,
    Recover,
}

fn retire_session(
    state: &Weak<Mutex<Connections>>,
    session: &Arc<Session>,
    poison: LockPoison,
) -> ConnectResult<()> {
    session.active.store(false, Ordering::Release);
    session.alive.store(false, Ordering::Release);
    let Some(state) = state.upgrade() else {
        return Ok(());
    };
    let mut guard = match poison {
        LockPoison::Propagate => lock(&state)?,
        LockPoison::Recover => recover(&state),
    };
    guard.retire_endpoints(session);
    guard.jobs.stop_session(session);
    Ok(())
}

struct AbandonOnDrop {
    state: Weak<Mutex<Connections>>,
    job: JobId,
    registration: read_jobs::ReadRegistration,
}
impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            recover(&state).jobs.abandon(&self.job, self.registration);
        }
    }
}

pub(crate) struct StagingJob {
    state: Weak<Mutex<Connections>>,
    job: JobId,
    registration: read_jobs::ReadRegistration,
    stop: Cancellation,
}
impl StagingJob {
    pub(crate) async fn interrupted(&self) {
        self.stop.cancelled().await;
    }

    pub(crate) fn report(&self, files: StagedFiles) {
        if let Some(state) = self.state.upgrade() {
            recover(&state).jobs.progress(&self.job, self.registration, files.staged, files.total);
        }
    }

    pub(crate) fn settle(
        &self,
        host: &str,
        outcome: &ConnectResult<ResourceBundleStatus>,
    ) -> ConnectResult<()> {
        let state = self.state.upgrade().ok_or(ConnectError::SupervisorStopped)?;
        let mut state = lock(&state)?;
        if self.stop.requested() {
            state.jobs.interrupted(&self.job, self.registration).map_err(ConnectError::Protocol)?;
            return Ok(());
        }
        let failure = match outcome {
            Ok(ResourceBundleStatus::Available) => None,
            Ok(status) => Some(staging_failure(host, &staging_status_error(*status))?),
            Err(error) => Some(staging_failure(host, error)?),
        };
        state
            .jobs
            .complete(&self.job, self.registration, true, failure)
            .map_err(ConnectError::Protocol)
    }
}
impl Drop for StagingJob {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            recover(&state).jobs.abandon(&self.job, self.registration);
        }
    }
}

fn staging_status_error(status: ResourceBundleStatus) -> ConnectError {
    match status {
        ResourceBundleStatus::FailedVerification => ConnectError::ResourceBundleFailedVerification,
        ResourceBundleStatus::Available
        | ResourceBundleStatus::Missing
        | ResourceBundleStatus::Unknown => ConnectError::ResourceBundleUnavailable,
    }
}

fn staging_failure(host: &str, error: &ConnectError) -> ConnectResult<(String, String)> {
    let code = serde_json::to_value(IpcErrorCode::RemoteConnect)
        .map_err(|_| refused(INVALID_JOB_FAILURE_CODE))?;
    let code = code.as_str().ok_or_else(|| refused(INVALID_JOB_FAILURE_CODE))?.to_owned();
    Ok((error.staging_failure_detail(host), code))
}

pub struct LocalJobReservation {
    state: Weak<Mutex<Connections>>,
    job: JobId,
}
impl Drop for LocalJobReservation {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            recover(&state).jobs.release_local(&self.job);
        }
    }
}

fn recover<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct RetireOnDrop(Weak<Mutex<Connections>>, Arc<Session>);
impl Drop for RetireOnDrop {
    fn drop(&mut self) {
        let _ = retire_session(&self.0, &self.1, LockPoison::Recover);
    }
}
impl Drop for Connections {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.request_stop();
        }
    }
}
fn session_key(catalog: &RemoteConnectionCatalog) -> (String, String) {
    (catalog.session_id().as_str().to_owned(), catalog.incarnation().as_str().to_owned())
}
fn remember_unreachable(state: &Weak<Mutex<Connections>>, session: &Session) -> ConnectResult<()> {
    let Some(state) = state.upgrade() else {
        return Ok(());
    };
    lock(&state)?.remember_unreachable(session);
    Ok(())
}
fn retire(state: &Weak<Mutex<Connections>>, session: &Arc<Session>) -> ConnectResult<()> {
    retire_session(state, session, LockPoison::Propagate)
}
async fn supervise(
    state: Weak<Mutex<Connections>>,
    session: Arc<Session>,
    mut streams: Streams,
    outputs: ClientWorkerOutput,
    tunnel: SshTunnel,
    mut daemon: DaemonOwner,
) -> ConnectResult<()> {
    let _retire = RetireOnDrop(state.clone(), Arc::clone(&session));
    let activation = tokio::select! {
        biased;
        _ = session.stop.cancelled() => Ok(false),
        exited = daemon.wait_for_exit() => exited.and_then(|_| Err(refused("remote launcher exited before publication"))),
        _ = session.activation.notified() => Ok(true),
    };
    let (activated, mut result, mut reason) = match activation {
        Ok(activated) => (activated, Ok(()), RemoteDisconnectReason::Requested),
        Err(error) => (false, Err(error), RemoteDisconnectReason::TransportLost),
    };
    if activated {
        let mut pump = tokio::spawn({
            let session = Arc::clone(&session);
            async move {
                workers::forward_worker_output(&session.catalog, &session.owner.outputs, outputs)
                    .await
            }
        });
        result = loop {
            tokio::select! {
                biased;
                _ = session.stop.cancelled() => break Ok(()),
                exited = daemon.wait_for_exit() => {
                    reason = RemoteDisconnectReason::TransportLost;
                    break exited.and(Err(ConnectError::LauncherExited));
                },
                ended = &mut pump => {
                    reason = RemoteDisconnectReason::TransportLost;
                    break ended.map_err(|_| ConnectError::SupervisorStopped).and_then(Err);
                },
                delivery = streams.next() => {
                    if let Err(error) = deliver(&session, delivery) { reason = RemoteDisconnectReason::TransportLost; break Err(error); }
                }
            }
        };
        pump.abort();
    }
    let cause = match reason {
        RemoteDisconnectReason::Requested => None,
        RemoteDisconnectReason::TransportLost => {
            Some(loss_cause(&session.client, &tunnel, &daemon).await)
        }
    };
    result = merge(result, retire(&state, &session));
    if let Some(cause) = &cause {
        result = merge(result, record_loss(&session, cause).await);
        if session.published.load(Ordering::Acquire) {
            result = merge(result, remember_unreachable(&state, &session));
        }
    }
    if session.published.load(Ordering::Acquire) {
        for event in session.catalog.disconnected(reason, cause) {
            result = merge(result, (session.owner.emit)(event));
        }
    }
    cleanup(Arc::clone(&session.client), tunnel, daemon, result).await
}
async fn loss_cause(client: &Client, tunnel: &SshTunnel, daemon: &DaemonOwner) -> RemoteLossCause {
    let transport_judged = matches!(
        client.loss_limit(),
        Some(limit) if limit != RemoteLossLimit::PeerClosed
    );
    if !transport_judged {
        let _settled_or_elapsed = tokio::time::timeout(EXIT_SETTLE, async {
            while tunnel.is_running() && daemon.is_running() {
                tokio::time::sleep(EXIT_POLL).await;
            }
        })
        .await;
    }
    classify_loss(&RemoteLossEvidence {
        tunnel: ProcessEvidence {
            exited: !tunnel.is_running(),
            exit_code: tunnel.exit_code(),
            stderr: tunnel.stderr_tail(),
        },
        launcher: ProcessEvidence {
            exited: !daemon.is_running(),
            exit_code: daemon.exit_code(),
            stderr: daemon.stderr_tail(),
        },
        client_limit: client.loss_limit(),
    })
}
async fn record_loss(session: &Session, cause: &RemoteLossCause) -> ConnectResult<()> {
    let log = Arc::clone(&session.loss_log);
    let session_id = session.catalog.session_id().as_str().to_owned();
    let cause = cause.clone();
    tokio::task::spawn_blocking(move || log.record(&session_id, &cause))
        .await
        .map_err(|_| ConnectError::SupervisorStopped)?
}
fn deliver(session: &Session, delivery: Delivery) -> ConnectResult<()> {
    match delivery {
        Delivery::Invalidation(event) => event
            .map_err(ConnectError::Protocol)
            .and_then(|event| session.catalog.invalidation(&event))
            .and_then(|event| (session.owner.emit)(event)),
        Delivery::Progress(frame) => frame
            .map_err(ConnectError::Protocol)
            .and_then(|frame| (session.owner.emit_clone_progress)(frame)),
    }
}
async fn cleanup(
    client: Arc<Client>,
    tunnel: SshTunnel,
    daemon: DaemonOwner,
    mut outcome: ConnectResult<()>,
) -> ConnectResult<()> {
    let joined = tokio::time::timeout(CLIENT_GRACE, client.shutdown()).await;
    let retry = joined.is_err();
    outcome = merge(
        outcome,
        match joined {
            Ok(result) => result.map_err(ConnectError::Protocol),
            Err(_) => Err(ConnectError::Timeout {
                phase: RemoteConnectPhase::Shutdown,
                budget: CLIENT_GRACE,
            }),
        },
    );
    outcome = merge(outcome, tunnel.shutdown().await.map(|_| ()).map_err(ConnectError::Tunnel));
    outcome = merge(outcome, daemon.shutdown().await.map(|_| ()));
    if retry {
        outcome = merge(outcome, bounded_client_shutdown(|| client.shutdown(), CLIENT_GRACE).await);
    }
    outcome
}
async fn bounded_client_shutdown<F, Fut>(shutdown: F, deadline: Duration) -> ConnectResult<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<(), Error>>,
{
    tokio::time::timeout(deadline, shutdown())
        .await
        .map_err(|_| ConnectError::Timeout {
            phase: RemoteConnectPhase::Shutdown,
            budget: deadline,
        })?
        .map_err(ConnectError::Protocol)
}
fn lock<T>(state: &Mutex<T>) -> ConnectResult<MutexGuard<'_, T>> {
    state.lock().map_err(|_| ConnectError::SupervisorStopped)
}
fn merge(primary: ConnectResult<()>, next: ConnectResult<()>) -> ConnectResult<()> {
    match (primary, next) {
        (Ok(()), next) => next,
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(ConnectError::CleanupFailed {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        }),
    }
}
fn retain_unreported(
    unreported: &mut HashMap<(String, String), ConnectError>,
    key: (String, String),
    error: ConnectError,
) -> ConnectResult<()> {
    if !unreported.contains_key(&key) && unreported.len() >= MAX_RETAINED_CLEANUP_ERRORS {
        return Err(ConnectError::CleanupRetentionLimitReached);
    }
    unreported.insert(key, error);
    Ok(())
}
fn transport(reason: &'static str) -> Error {
    Error::RemoteTransport { reason }
}
fn remote_only(endpoint: &str) -> shared_errors::Result<()> {
    if !matches!(parse_repository_endpoint(endpoint)?, RepositoryEndpoint::Remote { .. }) {
        return Err(transport("local endpoint cannot use remote routing"));
    }
    Ok(())
}
fn matched(
    response: RpcResponse<RepositoryResult>,
    operation: &RepositoryOperation,
) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
    if let RpcResponse::Success(success) = &response
        && !success.result.matches(operation)
    {
        return Err(transport("remote result mismatch"));
    }
    Ok(response)
}
pub(crate) enum TransportReply {
    Settled(Box<RpcResponse<RepositoryResult>>),
    OutcomeUnknown,
}
fn transport_reply(
    response: shared_errors::Result<RpcResponse<RepositoryResult>>,
    operation: &RepositoryOperation,
) -> shared_errors::Result<TransportReply> {
    match response {
        Ok(RpcResponse::Success(success)) if !success.result.matches(operation) => {
            Ok(TransportReply::OutcomeUnknown)
        }
        Ok(response) => Ok(TransportReply::Settled(Box::new(response))),
        Err(error) => Err(error),
    }
}
fn job_failure(failure: &RpcErrorResponse) -> shared_errors::Result<(String, String)> {
    let code = serde_json::to_value(rpc_failure_ipc_error(failure.clone()).code)
        .map_err(|_| transport(INVALID_JOB_FAILURE_CODE))?;
    let code = code.as_str().ok_or_else(|| transport(INVALID_JOB_FAILURE_CODE))?.to_owned();
    Ok((failure.error.message.as_str().to_owned(), code))
}
fn transport_settlement(
    reply: &shared_errors::Result<TransportReply>,
) -> shared_errors::Result<read_jobs::TransportSettlement> {
    use read_jobs::TransportSettlement as Settlement;
    Ok(match reply {
        Ok(TransportReply::Settled(response)) => match response.as_ref() {
            RpcResponse::Success(success) => match &success.result {
                RepositoryResult::Transport(TransportResult::Pull(outcome))
                    if outcome.status == PullStatus::Cancelled =>
                {
                    Settlement::HostCancelled
                }
                _ => Settlement::Succeeded,
            },
            RpcResponse::Failure(failure) => match failure.error.code {
                RpcFailureCode::OutcomeUnknown => Settlement::OutcomeUnknown,
                _ => {
                    let (detail, code) = job_failure(failure)?;
                    Settlement::Failed { detail, code }
                }
            },
        },
        Ok(TransportReply::OutcomeUnknown) => Settlement::OutcomeUnknown,
        Err(error) => Settlement::Failed {
            detail: error.user_message(MessageAudience::Local),
            code: error.code().to_owned(),
        },
    })
}
fn fenced(operation: &RepositoryOperation) -> bool {
    matches!(
        operation,
        RepositoryOperation::Read(_)
            | RepositoryOperation::ReadInLane { .. }
            | RepositoryOperation::LocalCheck(LocalCheckOperation::List)
            | RepositoryOperation::Flow(
                FlowOperation::Get { .. }
                    | FlowOperation::List { .. }
                    | FlowOperation::ForRun { .. },
            )
            | RepositoryOperation::WorkerControl(WorkerControlOperation::ListProfiles {})
            | RepositoryOperation::LeaseControl(
                LeaseControlOperation::List {} | LeaseControlOperation::ListRepository {},
            )
    )
}
fn launches(operation: &RepositoryOperation) -> bool {
    matches!(operation, RepositoryOperation::WorkerControl(WorkerControlOperation::Launch { .. }))
}
fn refused(reason: &'static str) -> ConnectError {
    ConnectError::Protocol(transport(reason))
}

pub(crate) fn ipc_error(error: ConnectError) -> IpcError {
    let remote_connect = Some(Box::new(RemoteConnectFailure::from_error(&error)));
    let message = error.to_string();
    match error.into_undiagnosed() {
        ConnectError::Protocol(source) => IpcError { remote_connect, ..IpcError::from(source) },
        _ => IpcError {
            code: IpcErrorCode::RemoteConnect,
            message,
            remote_connect,
            remote_clone: None,
            refusal: None,
            source: None,
        },
    }
}

#[derive(Default)]
pub struct RemoteWindowRegistry(Mutex<HashMap<String, service::RegisteredRemoteWindow>>);
impl RemoteWindowRegistry {
    fn insert(&self, label: String, window: service::RegisteredRemoteWindow) -> ConnectResult<()> {
        let mut windows = lock(&self.0)?;
        if windows.contains_key(&label) {
            return Err(refused("remote window already registered"));
        }
        windows.insert(label, window);
        Ok(())
    }
    fn get(&self, label: &str) -> ConnectResult<service::RegisteredRemoteWindow> {
        lock(&self.0)?.get(label).cloned().ok_or_else(|| refused("remote window not registered"))
    }
    fn remove(&self, label: &str) -> ConnectResult<service::RegisteredRemoteWindow> {
        lock(&self.0)?.remove(label).ok_or_else(|| refused("remote window not registered"))
    }
    pub fn take_for_release(
        &self,
        label: &str,
    ) -> ConnectResult<Option<service::RegisteredRemoteWindow>> {
        let window = lock(&self.0)?.remove(label);
        if let Some(window) = &window {
            window.retire();
        }
        Ok(window)
    }
    pub(crate) fn resolve(
        &self,
        label: &str,
    ) -> shared_errors::Result<service::RegisteredRemoteWindow> {
        self.resolve_optional(label)?.ok_or_else(|| transport("remote window not registered"))
    }
    pub(crate) fn resolve_optional(
        &self,
        label: &str,
    ) -> shared_errors::Result<Option<service::RegisteredRemoteWindow>> {
        Ok(self.0.lock().map_err(|_| transport(STATE_UNAVAILABLE))?.get(label).cloned())
    }
}

async fn close_registered_window(
    service: &service::RemoteConnectionService,
    registry: &RemoteWindowRegistry,
    label: &str,
) -> ConnectResult<()> {
    let registered = registry.get(label)?;
    let closed = service.close_window(&registered).await;
    let removed = registry.remove(label).map(|_| ());
    merge(closed, removed)
}

#[tauri::command]
#[specta::specta]
pub async fn register_window(
    window: tauri::Window,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    let label = window.label().to_owned();
    let registered = service.inner().register_window(window).await.map_err(ipc_error)?;
    registry.inner().insert(label, registered).map_err(ipc_error)
}

#[tauri::command]
#[specta::specta]
pub async fn connect(
    window: tauri::Window,
    intent: RemoteConnectIntent,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<RemoteConnectionCatalog, IpcError> {
    let registered = registry.inner().get(window.label()).map_err(ipc_error)?;
    service.inner().connect(&registered, intent).await.map_err(ipc_error)
}

#[tauri::command]
#[specta::specta]
pub async fn close_window(
    window: tauri::Window,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    close_registered_window(service.inner(), registry.inner(), window.label())
        .await
        .map_err(ipc_error)
}

#[tauri::command]
#[specta::specta]
pub async fn subscribe_remote_worker_output(
    window: tauri::Window,
    output: Channel<workers::RemoteWorkerOutputEvent>,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<workers::RemoteWorkerSubscription, IpcError> {
    let registered = registry.inner().resolve(window.label())?;
    let send: workers::SendOutput = Arc::new(move |event| {
        output.send(event).map_err(|source| ConnectError::Io {
            phase: RemoteConnectPhase::Shutdown,
            operation: "send_remote_worker_output",
            source: std::io::Error::other(source),
        })
    });
    Ok(service.inner().subscribe_worker_output(&registered, send)?)
}

#[tauri::command]
#[specta::specta]
pub async fn acknowledge_remote_worker_output(
    window: tauri::Window,
    subscription: u64,
    delivered: u64,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    let registered = registry.inner().resolve(window.label())?;
    Ok(service.inner().acknowledge_worker_output(&registered, subscription, delivered)?)
}

fn ssh_config_ipc_error(error: SshConfigError) -> IpcError {
    IpcError {
        code: IpcErrorCode::SshConfig,
        message: error.to_string(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_ssh_config_hosts() -> Result<SshConfigHosts, IpcError> {
    core::list_ssh_config_hosts_impl().await.map_err(|error| match error {
        SshConfigListingFailure::Task => IpcError {
            code: IpcErrorCode::SshConfig,
            message: "ssh config listing task failed".to_owned(),
            remote_connect: None,
            remote_clone: None,
            refusal: None,
            source: None,
        },
        SshConfigListingFailure::Config(error) => ssh_config_ipc_error(error),
    })
}

fn remote_directory_message(request: &RemoteDirectoryRequest, error: &SshDirectoryError) -> String {
    let host = request.host();
    let path = request.path();
    match error {
        SshDirectoryError::HostTrustUnusable { reason } => format!(
            "{host} cannot be verified because the SSH known-hosts file {reason}. Check \
             ~/.ssh/known_hosts, then try again."
        ),
        SshDirectoryError::HostKeyUnverified => format!(
            "{host} could not be verified: it is absent from your SSH known-hosts files, \
             or its host key has changed. Run `ssh {host}` once and accept the host key, \
             then try again."
        ),
        SshDirectoryError::HostUnreachable => {
            format!("{host} could not be reached. Check the host name, the port and your network.")
        }
        SshDirectoryError::AuthenticationFailed => format!(
            "Authentication with {host} failed. Load your key into the SSH agent with \
             ssh-add, then try again."
        ),
        SshDirectoryError::DirectoryMissing => {
            format!("{path} does not exist on {host}, or is not a directory.")
        }
        SshDirectoryError::PermissionDenied => {
            format!("{path} cannot be read on {host}: permission denied.")
        }
        SshDirectoryError::PathRefused => format!("{host} refused the path {path}."),
        SshDirectoryError::UnsupportedHost => {
            format!("{host} does not provide the tools needed to list a directory.")
        }
        SshDirectoryError::Timeout | SshDirectoryError::CleanupTimeout => {
            format!("Listing {path} on {host} timed out.")
        }
        SshDirectoryError::InvalidRequest { .. }
        | SshDirectoryError::Io { .. }
        | SshDirectoryError::SessionFailed
        | SshDirectoryError::ListingIncomplete
        | SshDirectoryError::MalformedOutput
        | SshDirectoryError::UnexpectedExit
        | SshDirectoryError::SupervisorStopped => {
            format!("Listing {path} on {host} failed.")
        }
    }
}

fn ssh_directory_ipc_error(request: &RemoteDirectoryRequest, error: SshDirectoryError) -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteDirectory,
        message: remote_directory_message(request, &error),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_remote_directory(
    request: RemoteDirectoryRequest,
) -> Result<RemoteDirectoryListing, IpcError> {
    core::list_remote_directory_impl(&request, service::discover_ssh_binary).await.map_err(
        |error| match error {
            SshProbeFailure::Setup(error) => IpcError::from(error),
            SshProbeFailure::Probe(error) => ssh_directory_ipc_error(&request, error),
        },
    )
}

fn remote_host_specs_message(
    request: &RemoteHostSpecsRequest,
    error: &SshHostSpecsError,
) -> String {
    let host = request.host();
    match error {
        SshHostSpecsError::HostTrustUnusable { reason } => format!(
            "{host} cannot be verified because the SSH known-hosts file {reason}. Check \
             ~/.ssh/known_hosts, then try again."
        ),
        SshHostSpecsError::HostKeyUnverified => format!(
            "{host} could not be verified: it is absent from your SSH known-hosts files, \
             or its host key has changed. Run `ssh {host}` once and accept the host key, \
             then try again."
        ),
        SshHostSpecsError::HostUnreachable => {
            format!("{host} could not be reached. Check the host name, the port and your network.")
        }
        SshHostSpecsError::AuthenticationFailed => format!(
            "Authentication with {host} failed. Load your key into the SSH agent with \
             ssh-add, then try again."
        ),
        SshHostSpecsError::UnsupportedHost => {
            format!("{host} lacks the tools needed to report its CPU and memory specs.")
        }
        SshHostSpecsError::SessionFailed | SshHostSpecsError::UnexpectedExit => {
            format!("{host} could not report its CPU and memory specs.")
        }
        SshHostSpecsError::Timeout => {
            format!("{host} did not report its CPU and memory specs in time.")
        }
        SshHostSpecsError::MalformedOutput => {
            format!("{host} returned CPU and memory specs that could not be understood.")
        }
        SshHostSpecsError::OutputTooLarge => {
            format!("{host} returned more CPU and memory spec data than allowed.")
        }
        SshHostSpecsError::InvalidRequest { .. }
        | SshHostSpecsError::Io { .. }
        | SshHostSpecsError::CleanupTimeout
        | SshHostSpecsError::SupervisorStopped => error.to_string(),
    }
}

fn host_specs_ipc_error(request: &RemoteHostSpecsRequest, error: SshHostSpecsError) -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteHostSpecs,
        message: remote_host_specs_message(request, &error),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn remote_host_specs(
    request: RemoteHostSpecsRequest,
) -> Result<RemoteHostSpecs, IpcError> {
    core::remote_host_specs_impl(&request, service::discover_ssh_binary).await.map_err(|error| {
        match error {
            SshProbeFailure::Setup(error) => IpcError::from(error),
            SshProbeFailure::Probe(error) => host_specs_ipc_error(&request, error),
        }
    })
}

pub(crate) fn rpc_failure_ipc_error(failure: RpcErrorResponse) -> IpcError {
    if let Some(typed) = &failure.error.typed {
        let code = typed.code().and_then(typed_ipc_error_code).map_err(IpcError::from);
        return match code {
            Ok(code) => IpcError {
                code,
                message: failure.error.message.as_str().to_owned(),
                remote_connect: None,
                remote_clone: None,
                refusal: typed.refusal().cloned(),
                source: None,
            },
            Err(error) => error,
        };
    }
    let (code, message) = match (failure.error.code, failure.error.data) {
        (RpcFailureCode::WorktreeOccupiedByAgent, Some(refusal)) => {
            return IpcError::from(Error::WorktreeOccupiedByAgent {
                worktree_path: refusal.worktree,
                owner: refusal.owner,
                task_id: refusal.task_id,
            });
        }
        (RpcFailureCode::OutcomeUnknown, _) => return outcome_unknown_ipc_error(),
        (RpcFailureCode::HostCredentialUnavailable, _) => {
            (IpcErrorCode::Credential, HOST_CREDENTIAL_UNAVAILABLE.to_owned())
        }
        (RpcFailureCode::InvalidParameters, _) => {
            (IpcErrorCode::Validation, failure.error.message.as_str().to_owned())
        }
        (RpcFailureCode::Unauthorized, _) => {
            (IpcErrorCode::RepositoryNotInSession, failure.error.message.as_str().to_owned())
        }
        (RpcFailureCode::RevertMainlineRequired, _) => {
            (IpcErrorCode::RevertMainlineRequired, failure.error.message.as_str().to_owned())
        }
        (RpcFailureCode::RevertMainlineInvalid, _) => {
            (IpcErrorCode::RevertMainlineInvalid, failure.error.message.as_str().to_owned())
        }
        _ => (IpcErrorCode::RemoteProtocol, failure.error.message.as_str().to_owned()),
    };
    IpcError {
        code,
        message,
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}

fn typed_ipc_error_code(code: &str) -> shared_errors::Result<IpcErrorCode> {
    match code {
        "scheduler_parallelism_unavailable" => Ok(IpcErrorCode::Ipc),
        "feedback_attachment_invalid" => Ok(IpcErrorCode::FeedbackAttachmentInvalid),
        "feedback_attachment_limit" => Ok(IpcErrorCode::FeedbackAttachmentLimit),
        "feedback_unsupported" => Ok(IpcErrorCode::FeedbackUnsupported),
        "feedback_log_unavailable" => Ok(IpcErrorCode::FeedbackLogUnavailable),
        "feedback_snapshot_failed" => Ok(IpcErrorCode::FeedbackSnapshotFailed),
        "flow_version" => Ok(IpcErrorCode::FlowVersion),
        "flow_identity" => Ok(IpcErrorCode::FlowIdentity),
        "flow_limits" => Ok(IpcErrorCode::FlowLimits),
        "flow_size" => Ok(IpcErrorCode::FlowSize),
        "flow_node_id" => Ok(IpcErrorCode::FlowNodeId),
        "flow_node_shape" => Ok(IpcErrorCode::FlowNodeShape),
        "flow_settings" => Ok(IpcErrorCode::FlowSettings),
        "flow_trigger" => Ok(IpcErrorCode::FlowTrigger),
        "flow_worker" => Ok(IpcErrorCode::FlowWorker),
        "flow_unknown_node" => Ok(IpcErrorCode::FlowUnknownNode),
        "flow_unknown_outcome" => Ok(IpcErrorCode::FlowUnknownOutcome),
        "flow_duplicate_outcome" => Ok(IpcErrorCode::FlowDuplicateOutcome),
        "flow_unwired_outcome" => Ok(IpcErrorCode::FlowUnwiredOutcome),
        "flow_unreachable" => Ok(IpcErrorCode::FlowUnreachable),
        "flow_unbounded_cycle" => Ok(IpcErrorCode::FlowUnboundedCycle),
        "flow_yaml" => Ok(IpcErrorCode::FlowYaml),
        "flow_simulation_choice" => Ok(IpcErrorCode::FlowSimulationChoice),
        "flow_simulation_limit" => Ok(IpcErrorCode::FlowSimulationLimit),
        "flow_not_found" => Ok(IpcErrorCode::FlowNotFound),
        "flow_version_not_found" => Ok(IpcErrorCode::FlowVersionNotFound),
        "flow_duplicate_id" => Ok(IpcErrorCode::FlowDuplicateId),
        "flow_package" => Ok(IpcErrorCode::FlowPackage),
        "flow_execution_not_found" => Ok(IpcErrorCode::FlowExecutionNotFound),
        "flow_checkpoint" => Ok(IpcErrorCode::FlowCheckpoint),
        "flow_execution_changed" => Ok(IpcErrorCode::FlowExecutionChanged),
        "flow_execution_unavailable" => Ok(IpcErrorCode::FlowExecutionUnavailable),
        "flow_agent_run_failed" => Ok(IpcErrorCode::FlowAgentRunFailed),
        "flow_id_unavailable" => Ok(IpcErrorCode::FlowIdUnavailable),
        "flow_file_unreadable" => Ok(IpcErrorCode::FlowFileUnreadable),
        "microvm_refused" => Ok(IpcErrorCode::MicroVmRefused),
        "microvm_host_rejected" => Ok(IpcErrorCode::MicroVmHostRejected),
        "microvm_guest_layer_unavailable" => Ok(IpcErrorCode::MicroVmGuestLayerUnavailable),
        "microvm_guest_image_missing" => Ok(IpcErrorCode::MicroVmGuestImageMissing),
        "microvm_user_layer_base_incompatible" => {
            Ok(IpcErrorCode::MicroVmUserLayerBaseIncompatible)
        }
        "microvm_guest_layer_in_use" => Ok(IpcErrorCode::MicroVmGuestLayerInUse),
        "microvm_guest_base_view_in_use" => Ok(IpcErrorCode::MicroVmGuestBaseViewInUse),
        "microvm_egress_socket_stalled" => Ok(IpcErrorCode::MicroVmEgressSocketStalled),
        "microvm_egress_dns_timed_out" => Ok(IpcErrorCode::MicroVmEgressDnsTimedOut),
        "agent_environment_configuration_invalid" => {
            Ok(IpcErrorCode::AgentEnvironmentConfigurationInvalid)
        }
        "agent_environment_configuration_version" => {
            Ok(IpcErrorCode::AgentEnvironmentConfigurationVersion)
        }
        "agent_environment_repository_unavailable" => {
            Ok(IpcErrorCode::AgentEnvironmentRepositoryUnavailable)
        }
        "agent_environment_setup_unsupported" => Ok(IpcErrorCode::AgentEnvironmentSetupUnsupported),
        "agent_environment_setup_failed" => Ok(IpcErrorCode::AgentEnvironmentSetupFailed),
        "agent_environment_setup_timed_out" => Ok(IpcErrorCode::AgentEnvironmentSetupTimedOut),
        "agent_environment_network_unavailable" => {
            Ok(IpcErrorCode::AgentEnvironmentNetworkUnavailable)
        }
        "agent_environment_network_approval_mismatch" => {
            Ok(IpcErrorCode::AgentEnvironmentNetworkApprovalMismatch)
        }
        "agent_environment_layer_unavailable" => Ok(IpcErrorCode::AgentEnvironmentLayerUnavailable),
        "agent_environment_restore_unavailable" => {
            Ok(IpcErrorCode::AgentEnvironmentRestoreUnavailable)
        }
        "agent_environment_overlay_unavailable" => {
            Ok(IpcErrorCode::AgentEnvironmentOverlayUnavailable)
        }
        "microvm_failed" => Ok(IpcErrorCode::MicroVmFailed),
        "microvm_teardown" => Ok(IpcErrorCode::MicroVmTeardown),
        "agent_bus_unknown_principal" => Ok(IpcErrorCode::AgentBusUnknownPrincipal),
        "agent_bus_unknown_thread" => Ok(IpcErrorCode::AgentBusUnknownThread),
        "agent_bus_grant_denied" => Ok(IpcErrorCode::AgentBusGrantDenied),
        "agent_bus_mailbox_refused" => Ok(IpcErrorCode::AgentBusMailboxRefused),
        "agent_bus_mailbox_held" => Ok(IpcErrorCode::AgentBusMailboxHeld),
        "agent_bus_queue_full" => Ok(IpcErrorCode::AgentBusQueueFull),
        "agent_bus_subscription_capacity" => Ok(IpcErrorCode::AgentBusSubscriptionCapacity),
        "agent_bus_duplicate_key_conflict" => Ok(IpcErrorCode::AgentBusDuplicateKeyConflict),
        "agent_bus_body_too_large" => Ok(IpcErrorCode::AgentBusBodyTooLarge),
        "agent_bus_invalid_body" => Ok(IpcErrorCode::AgentBusInvalidBody),
        "agent_bus_invalid_reference" => Ok(IpcErrorCode::AgentBusInvalidReference),
        "agent_bus_rate_limited" => Ok(IpcErrorCode::AgentBusRateLimited),
        "agent_bus_hop_limit" => Ok(IpcErrorCode::AgentBusHopLimit),
        "agent_bus_lease_lost" => Ok(IpcErrorCode::AgentBusLeaseLost),
        "agent_bus_claim_expired" => Ok(IpcErrorCode::AgentBusClaimExpired),
        "agent_bus_clock_regression" => Ok(IpcErrorCode::AgentBusClockRegression),
        "agent_bus_cursor_expired" => Ok(IpcErrorCode::AgentBusCursorExpired),
        "agent_bus_storage_unavailable" => Ok(IpcErrorCode::AgentBusStorageUnavailable),
        "agent_bus_network_mount_refused" => Ok(IpcErrorCode::AgentBusNetworkMountRefused),
        "agent_bus_gui_owner_busy" => Ok(IpcErrorCode::AgentBusGuiOwnerBusy),
        "agent_run_invalid_request" => Ok(IpcErrorCode::AgentRunInvalidRequest),
        "agent_run_invalid_request_field" => Ok(IpcErrorCode::AgentRunInvalidRequestField),
        "agent_run_model_required" => Ok(IpcErrorCode::AgentRunModelRequired),
        "agent_run_not_found" => Ok(IpcErrorCode::AgentRunNotFound),
        "agent_run_invalid_transition" => Ok(IpcErrorCode::AgentRunInvalidTransition),
        "agent_run_revision_conflict" => Ok(IpcErrorCode::AgentRunRevisionConflict),
        "agent_run_already_admitted" => Ok(IpcErrorCode::AgentRunAlreadyAdmitted),
        "agent_run_step_conflict" => Ok(IpcErrorCode::AgentRunStepConflict),
        "agent_run_capacity" => Ok(IpcErrorCode::AgentRunCapacity),
        "agent_run_limit_attempts_exhausted" => Ok(IpcErrorCode::AgentRunLimitAttemptsExhausted),
        "agent_run_pool_cooling" => Ok(IpcErrorCode::AgentRunPoolCooling),
        "agent_run_pool_no_accounts" => Ok(IpcErrorCode::AgentRunPoolNoAccounts),
        "agent_run_pool_binding_cap_exceeded" => Ok(IpcErrorCode::AgentRunPoolBindingCapExceeded),
        "agent_run_isolation_unavailable" => Ok(IpcErrorCode::AgentRunIsolationUnavailable),
        "agent_run_filtered_worktree_unavailable" => {
            Ok(IpcErrorCode::AgentRunFilteredWorktreeUnavailable)
        }
        "agent_run_session_unavailable" => Ok(IpcErrorCode::AgentRunSessionUnavailable),
        "agent_run_subscription_refresh_failed" => {
            Ok(IpcErrorCode::AgentRunSubscriptionRefreshFailed)
        }
        "agent_run_host_busy" => Ok(IpcErrorCode::AgentRunHostBusy),
        "agent_run_host_starting" => Ok(IpcErrorCode::AgentRunHostStarting),
        "agent_run_host_unavailable" => Ok(IpcErrorCode::AgentRunHostUnavailable),
        "agent_run_lease_occupied" => Ok(IpcErrorCode::AgentRunLeaseOccupied),
        "agent_run_lease_fenced" => Ok(IpcErrorCode::AgentRunLeaseFenced),
        "agent_run_worktree_changed" => Ok(IpcErrorCode::AgentRunWorktreeChanged),
        "agent_run_runner_lost" => Ok(IpcErrorCode::AgentRunRunnerLost),
        "agent_run_failed" => Ok(IpcErrorCode::AgentRunFailed),
        "agent_run_input_unavailable" => Ok(IpcErrorCode::AgentRunInputUnavailable),
        "agent_run_artifact_reference_required" => {
            Ok(IpcErrorCode::AgentRunArtifactReferenceRequired)
        }
        "agent_run_output_terminal_missing" => Ok(IpcErrorCode::AgentRunOutputTerminalMissing),
        "agent_run_no_output" => Ok(IpcErrorCode::AgentRunNoOutput),
        "agent_run_output_invalid" => Ok(IpcErrorCode::AgentRunOutputInvalid),
        "agent_run_output_unread" => Ok(IpcErrorCode::AgentRunOutputUnread),
        "agent_run_output_retention_capacity" => Ok(IpcErrorCode::AgentRunOutputRetentionCapacity),
        "agent_run_stop_unconfirmed" => Ok(IpcErrorCode::AgentRunStopUnconfirmed),
        "agent_run_persistence" => Ok(IpcErrorCode::AgentRunPersistence),
        "agent_history_invalid_request" => Ok(IpcErrorCode::AgentHistoryInvalidRequest),
        "agent_history_invalid_retention_settings" => {
            Ok(IpcErrorCode::AgentHistoryInvalidRetentionSettings)
        }
        "agent_history_artifact_missing" => Ok(IpcErrorCode::AgentHistoryArtifactMissing),
        "agent_history_artifact_digest_mismatch" => {
            Ok(IpcErrorCode::AgentHistoryArtifactDigestMismatch)
        }
        "agent_history_artifact_capacity" => Ok(IpcErrorCode::AgentHistoryArtifactCapacity),
        "agent_history_storage_unavailable" => Ok(IpcErrorCode::AgentHistoryStorageUnavailable),
        "agent_run_random_unavailable" => Ok(IpcErrorCode::AgentRunRandomUnavailable),
        "agent_run_account_credential_unavailable" => {
            Ok(IpcErrorCode::AgentRunAccountCredentialUnavailable)
        }
        "conflict_agent_refused" => Ok(IpcErrorCode::ConflictAgentRefused),
        "agent_tooling_denied" => Ok(IpcErrorCode::AgentToolingDenied),
        "agent_tooling_stale_grant" => Ok(IpcErrorCode::AgentToolingStaleGrant),
        "agent_tooling_timed_out" => Ok(IpcErrorCode::AgentToolingTimedOut),
        "agent_tooling_cancelled" => Ok(IpcErrorCode::AgentToolingCancelled),
        "agent_tooling_rejected_result" => Ok(IpcErrorCode::AgentToolingRejectedResult),
        "agent_tooling_path_rejected" => Ok(IpcErrorCode::AgentToolingPathRejected),
        "agent_tooling_model_rejected" => Ok(IpcErrorCode::AgentToolingModelRejected),
        "agent_tooling_model_unavailable" => Ok(IpcErrorCode::AgentToolingModelUnavailable),
        "agent_tooling_limit_exceeded" => Ok(IpcErrorCode::AgentToolingLimitExceeded),
        "agent_tooling_protocol_rejected" => Ok(IpcErrorCode::AgentToolingProtocolRejected),
        "agent_tooling_stream_rejected" => Ok(IpcErrorCode::AgentToolingStreamRejected),
        "agent_tooling_server_activation_rejected" => {
            Ok(IpcErrorCode::AgentToolingServerActivationRejected)
        }
        "agent_tooling_server_launch_rejected" => {
            Ok(IpcErrorCode::AgentToolingServerLaunchRejected)
        }
        "branch_integration" => Ok(IpcErrorCode::BranchIntegration),
        "signing" => Ok(IpcErrorCode::Signing),
        "model_provider_login_unavailable" => Ok(IpcErrorCode::ModelProviderLoginUnavailable),
        "model_provider_login_failed" => Ok(IpcErrorCode::ModelProviderLoginFailed),
        "model_provider_login_busy" => Ok(IpcErrorCode::ModelProviderLoginBusy),
        "provider_job_log_unavailable" => Ok(IpcErrorCode::ProviderJobLogUnavailable),
        "authentication" => Ok(IpcErrorCode::Credential),
        "transport_dns" => Ok(IpcErrorCode::Transport),
        "transport_unreachable" => Ok(IpcErrorCode::Transport),
        "transport_connection_refused" => Ok(IpcErrorCode::Transport),
        "transport_timeout" => Ok(IpcErrorCode::Transport),
        "transport_host_key" => Ok(IpcErrorCode::Transport),
        "transport_repository_not_found" => Ok(IpcErrorCode::Transport),
        "transport_protocol" => Ok(IpcErrorCode::Transport),
        "transport" => Ok(IpcErrorCode::Transport),
        "validation" => Ok(IpcErrorCode::Validation),
        "settings_file" => Ok(IpcErrorCode::Validation),
        "preview_draft_stale" => Ok(IpcErrorCode::PreviewDraftStale),
        "preview_proposal_stale" => Ok(IpcErrorCode::PreviewProposalStale),
        "multiplan_stale" => Ok(IpcErrorCode::MultiplanStale),
        "multiplan_questions_open" => Ok(IpcErrorCode::MultiplanQuestionsOpen),
        "multiplan_approval_required" => Ok(IpcErrorCode::MultiplanApprovalRequired),
        "multiplan_build_blocked" => Ok(IpcErrorCode::MultiplanBuildBlocked),
        "multiplan_already_merged" => Ok(IpcErrorCode::MultiplanAlreadyMerged),
        "multiplan_repository_unavailable" => Ok(IpcErrorCode::MultiplanRepositoryUnavailable),
        "multiplan_build_unavailable" => Ok(IpcErrorCode::MultiplanBuildUnavailable),
        "multiplan_timestamp_unavailable" => Ok(IpcErrorCode::MultiplanTimestampUnavailable),
        "multiplan_not_found" => Ok(IpcErrorCode::MultiplanNotFound),
        "multiplan_stale_revision" => Ok(IpcErrorCode::MultiplanRevisionStale),
        "multiplan_duplicate_pr" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_duplicate_group" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_unknown_group" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_unknown_endpoint" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_self_edge" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_duplicate_dependency_id" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_cross_repository_stack" => Ok(IpcErrorCode::MultiplanCrossRepositoryStack),
        "multiplan_invalid_stack_relation" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_unknown_work_context" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_invalid_estimated_minutes" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_critical_path_overflow" => Ok(IpcErrorCode::MultiplanRejected),
        "multiplan_pr_not_found" => Ok(IpcErrorCode::MultiplanPrNotFound),
        "multiplan_pr_key_ambiguous" => Ok(IpcErrorCode::MultiplanPrKeyAmbiguous),
        "multiplan_question_not_found" => Ok(IpcErrorCode::MultiplanQuestionNotFound),
        "multiplan_stale_question_hash" => Ok(IpcErrorCode::MultiplanStaleQuestionHash),
        "multiplan_invalid_question" => Ok(IpcErrorCode::MultiplanInvalidQuestion),
        "multiplan_invalid_option" => Ok(IpcErrorCode::MultiplanInvalidOption),
        "multiplan_invalid_state" => Ok(IpcErrorCode::MultiplanInvalidState),
        "multiplan_agent_suggestions_disabled" => {
            Ok(IpcErrorCode::MultiplanAgentSuggestionsDisabled)
        }
        "multiplan_duplicate_question" => Ok(IpcErrorCode::MultiplanDuplicateQuestion),
        "multiplan_random_unavailable" => Ok(IpcErrorCode::MultiplanRandomUnavailable),
        "multiplan_invalid_clock" => Ok(IpcErrorCode::MultiplanInvalidClock),
        "multiplan_invalid_dependency" => Ok(IpcErrorCode::MultiplanInvalidDependency),
        "multiplan_dependency_cycle" => Ok(IpcErrorCode::MultiplanDependencyCycle),
        "multiplan_revision_stale" => Ok(IpcErrorCode::MultiplanRevisionStale),
        "history_index_retry" => Ok(IpcErrorCode::Busy),
        "history_index_references_changed" => Ok(IpcErrorCode::RepositoryMetadataChanged),
        "revision_not_found" => Ok(IpcErrorCode::NotFound),
        "revision_file_not_found" => Ok(IpcErrorCode::NotFound),
        "revision_invalid" => Ok(IpcErrorCode::RevisionInvalid),
        "revision_ambiguous" => Ok(IpcErrorCode::Validation),
        "revision_not_commit" => Ok(IpcErrorCode::Validation),
        "hunk_id_invalid" => Ok(IpcErrorCode::Validation),
        "hunk_id_stale" => Ok(IpcErrorCode::Conflict),
        "rate_limited" => Ok(IpcErrorCode::Provider),
        "provider_response" => Ok(IpcErrorCode::Provider),
        "provider_issue_is_pull_request" => Ok(IpcErrorCode::Provider),
        "provider_refused" => Ok(IpcErrorCode::Provider),
        "provider_not_found" => Ok(IpcErrorCode::Provider),
        "provider_version_below_minimum" => Ok(IpcErrorCode::Provider),
        "provider_response_field" => Ok(IpcErrorCode::Provider),
        "provider_permission_denied" => Ok(IpcErrorCode::Provider),
        "provider_repository_identity_changed" => Ok(IpcErrorCode::Provider),
        "provider_account_mismatch" => Ok(IpcErrorCode::Credential),
        "provider_repository_not_admitted" => Ok(IpcErrorCode::RepositoryNotInSession),
        "provider_account_in_use" => Ok(IpcErrorCode::AccountRegistry),
        "provider" => Ok(IpcErrorCode::Provider),
        "worktree_occupied_by_agent" => Ok(IpcErrorCode::WorktreeOccupiedByAgent),
        "repository_checkout_coordination_busy" => {
            Ok(IpcErrorCode::RepositoryCheckoutCoordinationBusy)
        }
        "repository_lease_busy" => Ok(IpcErrorCode::Busy),
        "owned_remote_data_busy" => Ok(IpcErrorCode::Busy),
        "repository_lease_handoff_refused" => Ok(IpcErrorCode::RepositoryLeaseHandoffRefused),
        "agent_lease_not_found" => Ok(IpcErrorCode::AgentLeaseNotFound),
        "agent_lease_advisory_busy" => Ok(IpcErrorCode::AgentLeaseAdvisoryBusy),
        "agent_lease_advisory_invalid_file" => Ok(IpcErrorCode::AgentLeaseAdvisoryInvalidFile),
        "agent_lease_owner_stale" => Ok(IpcErrorCode::AgentLeaseOwnerStale),
        "remote_grant_revoked" => Ok(IpcErrorCode::RemoteGrantRevoked),
        "remote_transport" => Ok(IpcErrorCode::Transport),
        "oauth_session_unavailable" => Ok(IpcErrorCode::Transport),
        "remote_peer_closed" => Ok(IpcErrorCode::RemotePeerClosed),
        "remote_session_unavailable" => Ok(IpcErrorCode::RemoteSessionUnavailable),
        "remote_connect" | "remote_host_specs" => Ok(IpcErrorCode::RemoteConnect),
        "remote_connect_invalid_intent"
        | "remote_connect_input_too_large"
        | "remote_connect_unsupported_host"
        | "remote_connect_apparmor_profile_unavailable"
        | "remote_connect_resource_directory_unavailable"
        | "remote_connect_consent_missing"
        | "remote_connect_consent_artifact_unapproved"
        | "remote_connect_consent_unreadable"
        | "remote_connect_resource_bundle_unavailable"
        | "remote_connect_resource_bundle_failed_verification"
        | "remote_connect_invalid_ssh_port"
        | "remote_connect_artifact_rejected"
        | "remote_connect_preparation_failed"
        | "remote_connect_tunnel_failed"
        | "remote_connect_version_mismatch"
        | "remote_connect_invalid_catalog"
        | "remote_connect_invalid_event"
        | "remote_connect_io_failed"
        | "remote_connect_timed_out"
        | "remote_connect_output_too_large"
        | "remote_connect_process_exited"
        | "remote_connect_launcher_exited"
        | "remote_connect_host_key_changed"
        | "remote_connect_host_key_unverified"
        | "remote_connect_authentication_refused"
        | "remote_connect_host_unreachable"
        | "remote_connect_cancelled"
        | "remote_connect_supervisor_stopped"
        | "remote_connect_cleanup_retention_limit_reached" => Ok(IpcErrorCode::RemoteConnect),
        "remote_invalid_request" => Ok(IpcErrorCode::Validation),
        "remote_method_not_found" => Ok(IpcErrorCode::RemoteProtocol),
        "remote_invalid_parameters" => Ok(IpcErrorCode::Validation),
        "remote_execution_failed" => Ok(IpcErrorCode::Internal),
        "remote_unauthorized" => Ok(IpcErrorCode::Credential),
        "remote_outcome_unknown" => Ok(IpcErrorCode::RemoteProtocol),
        "remote_worktree_occupied_by_agent" => Ok(IpcErrorCode::WorktreeOccupiedByAgent),
        "remote_host_credential_unavailable" => Ok(IpcErrorCode::Credential),
        "remote_protocol" => Ok(IpcErrorCode::RemoteProtocol),
        "remote_protocol_version_mismatch" => Ok(IpcErrorCode::RemoteProtocolVersionMismatch),
        "remote_watch_retries_exhausted" => Ok(IpcErrorCode::RemoteProtocol),
        "remote_cleanup_lock_poisoned" => Ok(IpcErrorCode::RemoteProtocol),
        "remote_reopen_guard_poisoned" => Ok(IpcErrorCode::RemoteProtocol),
        "remote_clone" | "remote_clone_invalid_destination" => Ok(IpcErrorCode::RemoteClone),
        "account_registry" => Ok(IpcErrorCode::AccountRegistry),
        "remote_daemon_artifact_unavailable" | "remote_daemon_artifact_missing" => {
            Ok(IpcErrorCode::RemoteDaemonArtifactUnavailable)
        }
        "remote_daemon_artifact_incompatible" => Ok(IpcErrorCode::RemoteDaemonArtifactIncompatible),
        "repo" => Ok(IpcErrorCode::Repo),
        "cli_output_closed" => Ok(IpcErrorCode::CliOutputClosed),
        "store_closed" => Ok(IpcErrorCode::StoreClosed),
        "repository_not_found" => Ok(IpcErrorCode::RepositoryNotFound),
        "merge_cleanup_validation" => Ok(IpcErrorCode::MergeCleanupValidation),
        "merge_cleanup_recovery" => Ok(IpcErrorCode::MergeCleanupRecovery),
        "git" => Ok(IpcErrorCode::Git),
        "output_limit_exceeded" => Ok(IpcErrorCode::Git),
        "git_subprocess_timeout" => Ok(IpcErrorCode::Git),
        "operation_timed_out" => Ok(IpcErrorCode::Ipc),
        "tag_count_limit_exceeded" => Ok(IpcErrorCode::Git),
        "structural_helper_unavailable" => Ok(IpcErrorCode::StructuralHelperUnavailable),
        "diff" => Ok(IpcErrorCode::Diff),
        "worktree_wip_unrelated_histories" => Ok(IpcErrorCode::Diff),
        "staging" => Ok(IpcErrorCode::Staging),
        "rebase" => Ok(IpcErrorCode::Rebase),
        "rebase_in_progress" => Ok(IpcErrorCode::Rebase),
        "rebase_plan_empty" => Ok(IpcErrorCode::RebasePlanEmpty),
        "rebase_plan_commit_outside_range" => Ok(IpcErrorCode::RebasePlanCommitOutsideRange),
        "rebase_plan_duplicate_commit" => Ok(IpcErrorCode::RebasePlanDuplicateCommit),
        "rebase_plan_missing_commit" => Ok(IpcErrorCode::RebasePlanMissingCommit),
        "rebase_plan_illegal_reorder" => Ok(IpcErrorCode::RebasePlanIllegalReorder),
        "rebase_range_empty" => Ok(IpcErrorCode::RebaseRangeEmpty),
        "rebase_range_contains_merge" => Ok(IpcErrorCode::RebaseRangeContainsMerge),
        "rebase_conflict" => Ok(IpcErrorCode::RebaseConflict),
        "merge_conflict" => Ok(IpcErrorCode::Conflict),
        "merge_recovery_refused" => Ok(IpcErrorCode::Conflict),
        "stack_restack_conflict" => Ok(IpcErrorCode::Conflict),
        "conflict" => Ok(IpcErrorCode::Conflict),
        "worktree" => Ok(IpcErrorCode::Worktree),
        "worktree_locked_by_agent" => Ok(IpcErrorCode::WorktreeLockedByAgent),
        "store" => Ok(IpcErrorCode::Store),
        "store_busy" => Ok(IpcErrorCode::StoreBusy),
        "store_write_conflict" => Ok(IpcErrorCode::Conflict),
        "pull_request_sync_revision_fenced" => Ok(IpcErrorCode::Conflict),
        "pull_request_sync_superseded" => Ok(IpcErrorCode::Conflict),
        "store_network_filesystem" => Ok(IpcErrorCode::Store),
        "store_reserved_keyspace" => Ok(IpcErrorCode::Store),
        "record_not_found" => Ok(IpcErrorCode::NotFound),
        "migration" => Ok(IpcErrorCode::Migration),
        "peer_database_newer" => Ok(IpcErrorCode::Migration),
        "agent" => Ok(IpcErrorCode::Agent),
        "ipc" => Ok(IpcErrorCode::Ipc),
        "checkout_refused" => Ok(IpcErrorCode::Checkout),
        "commit" => Ok(IpcErrorCode::Commit),
        "push_non_fast_forward" => Ok(IpcErrorCode::PushNonFastForward),
        "push_rejected" => Ok(IpcErrorCode::PushRejected),
        "push_hook_rejected" => Ok(IpcErrorCode::PushHookRejected),
        "remote_branch_delete_refused" => Ok(IpcErrorCode::RemoteBranchDeleteRefused),
        "missing_credential" => Ok(IpcErrorCode::Credential),
        "credential_store_unavailable" => Ok(IpcErrorCode::CredentialStoreUnavailable),
        "credential_file" => Ok(IpcErrorCode::CredentialFileRefused),
        "repository_uri_invalid" => Ok(IpcErrorCode::RepositoryUriInvalid),
        "repository_endpoint_unsupported" => Ok(IpcErrorCode::RepositoryEndpointUnsupported),
        "repository_not_in_session" => Ok(IpcErrorCode::RepositoryNotInSession),
        "repository_identity_changed" => Ok(IpcErrorCode::RepositoryIdentityChanged),
        "repository_metadata_changed" => Ok(IpcErrorCode::RepositoryMetadataChanged),
        "repository_path_unavailable" => Ok(IpcErrorCode::RepositoryPathUnavailable),
        "git_directory_access_refused" => Ok(IpcErrorCode::GitDirectoryAccessRefused),
        "non_regular_file_access_refused" => Ok(IpcErrorCode::NonRegularFileAccessRefused),
        "executable_file_access_refused" => Ok(IpcErrorCode::ExecutableFileAccessRefused),
        "workdir_file_replaced" => Ok(IpcErrorCode::WorkdirFileReplaced),
        "graph_cursor_rejected" => Ok(IpcErrorCode::GraphCursor),
        "graph_cursor_expired" => Ok(IpcErrorCode::GraphCursor),
        "job_cancelled" => Ok(IpcErrorCode::JobCancelled),
        "job_superseded" => Ok(IpcErrorCode::JobSuperseded),
        "review_analysis_cancelled" => Ok(IpcErrorCode::JobCancelled),
        "review_analysis_stale" => Ok(IpcErrorCode::ReviewAnalysisStale),
        "review_analysis_inventory_limit_exceeded" => Ok(IpcErrorCode::Refused),
        "job_not_found" => Ok(IpcErrorCode::JobNotFound),
        "process_state_unavailable" => Ok(IpcErrorCode::Refused),
        "release_launcher_unavailable" => Ok(IpcErrorCode::Ipc),
        "release_lease_timed_out" => Ok(IpcErrorCode::Ipc),
        "scheduler_saturated" => Ok(IpcErrorCode::SchedulerSaturated),
        "job_queue_deadline_exceeded" => Ok(IpcErrorCode::JobQueueDeadlineExceeded),
        "job_run_deadline_exceeded" => Ok(IpcErrorCode::JobRunDeadlineExceeded),
        "review_precompute_failed" => Ok(IpcErrorCode::ReviewPrecomputeFailed),
        "history_pin_retirement_overflow" => Ok(IpcErrorCode::HistoryPinRetirementOverflow),
        "remote_request_capacity_busy" => Ok(IpcErrorCode::RemoteRequestCapacityBusy),
        "review_precompute_capacity_busy" => Ok(IpcErrorCode::ReviewPrecomputeCapacityBusy),
        "review_precompute_runtime_unavailable" => {
            Ok(IpcErrorCode::ReviewPrecomputeRuntimeUnavailable)
        }
        "view_state_recovery" => Ok(IpcErrorCode::ViewStateRecovery),
        "working_file_stale" => Ok(IpcErrorCode::WorkingFileStale),
        "working_file_unsupported" => Ok(IpcErrorCode::WorkingFileUnsupported),
        "working_file_published" => Ok(IpcErrorCode::WorkingFilePublished),
        "working_file" => Ok(IpcErrorCode::WorkingFile),
        "file_inspection_refused" => Ok(IpcErrorCode::FileInspectionRefused),
        "reset_refused" => Ok(IpcErrorCode::ResetRefused),
        "branch_upstream_refused" => Ok(IpcErrorCode::BranchUpstreamRefused),
        "branch_rename_refused" => Ok(IpcErrorCode::BranchRenameRefused),
        "branch_fast_forward_refused" => Ok(IpcErrorCode::BranchFastForwardRefused),
        "branch_mutation_refused" => Ok(IpcErrorCode::BranchMutationRefused),
        "tag_exists" => Ok(IpcErrorCode::TagExists),
        "ref_write_protected" => Ok(IpcErrorCode::RefWriteProtected),
        "ref_old_value_mismatch" => Ok(IpcErrorCode::RefOldValueMismatch),
        "tag_target_invalid" => Ok(IpcErrorCode::TagTargetInvalid),
        "patch_rejected" => Ok(IpcErrorCode::PatchRejected),
        "patch_path_refused" => Ok(IpcErrorCode::PatchPathRefused),
        "patch_conflict" => Ok(IpcErrorCode::PatchConflict),
        "stage_path_ignored" => Ok(IpcErrorCode::Staging),
        "stage_pathspec_unmatched" => Ok(IpcErrorCode::StagePathspecUnmatched),
        "stale_hunk_selection" => Ok(IpcErrorCode::StaleHunkSelection),
        "worktree_lock_refused" => Ok(IpcErrorCode::WorktreeLockRefused),
        "worktree_remove_dirty" => Ok(IpcErrorCode::WorktreeRemoveDirty),
        "worktree_remove_ignored" => Ok(IpcErrorCode::WorktreeRemoveIgnored),
        "worktree_not_a_working_tree" => Ok(IpcErrorCode::WorktreeNotAWorkingTree),
        "worktree_remove_locked" => Ok(IpcErrorCode::WorktreeRemoveLocked),
        "worktree_remove_symlink" => Ok(IpcErrorCode::WorktreeRemoveSymlink),
        "worktree_staged_deletion_failed" => Ok(IpcErrorCode::WorktreeStagedDeletionFailed),
        "worktree_branch_checked_out" => Ok(IpcErrorCode::Worktree),
        "revert_refused" => Ok(IpcErrorCode::RevertRefused),
        "revert_mainline_required" => Ok(IpcErrorCode::RevertMainlineRequired),
        "revert_conflict" => Ok(IpcErrorCode::RevertConflict),
        "revert_mainline_invalid" => Ok(IpcErrorCode::RevertMainlineInvalid),
        "history_edit_refused" => Ok(IpcErrorCode::HistoryEditRefused),
        "history_purge_refused" => Ok(IpcErrorCode::HistoryPurgeRefused),
        "history_purge_ref_moved" => Ok(IpcErrorCode::HistoryPurgeRefMoved),
        "history_purge_plan_changed" => Ok(IpcErrorCode::HistoryPurgePlanChanged),
        "history_purge_malformed_remote_ref" => Ok(IpcErrorCode::HistoryPurgeMalformedRemoteRef),
        "review_partially_submitted" => Ok(IpcErrorCode::ReviewPartiallySubmitted),
        "review_draft_cleanup_incomplete" => Ok(IpcErrorCode::ReviewPartiallySubmitted),
        "branch_removal_backup_ref_malformed" => Ok(IpcErrorCode::BranchRemovalBackupRefMalformed),
        "worktree_rollback_failed" => Ok(IpcErrorCode::WorktreeRollbackFailed),
        "local_check_cleanup_failed" => Ok(IpcErrorCode::Worktree),
        "youtrack_rate_limited" => Ok(IpcErrorCode::YouTrackRateLimited),
        "worktree_removal_partially_succeeded" => {
            Ok(IpcErrorCode::WorktreeRemovalPartiallySucceeded)
        }
        "review_anchor" => Ok(IpcErrorCode::ReviewAnchorRejected),
        "review_capture" => Ok(IpcErrorCode::ReviewCaptureRejected),
        "review_repository" => Ok(IpcErrorCode::ReviewRepositoryRejected),
        "local_review_refused" => Ok(IpcErrorCode::LocalReviewRefused),
        "pull_request_start" => Ok(IpcErrorCode::PullRequestStartRefused),
        "review_order_rules" => Ok(IpcErrorCode::ReviewOrderRulesRejected),
        "dependency_insights" => Ok(IpcErrorCode::DependencyInsightsRejected),
        "stack" => Ok(IpcErrorCode::Stack),
        "structural_identity" => Ok(IpcErrorCode::Validation),
        "stack_checkout_refresh_failed" => Ok(IpcErrorCode::Stack),
        "branch_hygiene" => Ok(IpcErrorCode::BranchHygiene),
        "branch_removal" => Ok(IpcErrorCode::BranchRemoval),
        "saved_pr_view" => Ok(IpcErrorCode::SavedPrView),
        "lease_settlement" => Ok(IpcErrorCode::LeaseSettlement),
        "repository_configuration" => Ok(IpcErrorCode::RepositoryConfiguration),
        "submodule_url_unusable" => Ok(IpcErrorCode::SubmoduleUrlUnusable),
        "subtree_trailer_malformed" => Ok(IpcErrorCode::SubtreeTrailerMalformed),
        "subtree_mutation_refused" => Ok(IpcErrorCode::SubtreeMutationRefused),
        "subtree_upstream_shared" => Ok(IpcErrorCode::Conflict),
        "subtree_merge_conflict" => Ok(IpcErrorCode::Conflict),
        "credential_publication_preserved" => Ok(IpcErrorCode::Conflict),
        "git_ref_not_found" => Ok(IpcErrorCode::GitRefNotFound),
        "submodule_removal_refused" => Ok(IpcErrorCode::SubmoduleRemovalRefused),
        "stash_mutation_refused" => Ok(IpcErrorCode::StashMutationRefused),
        "subtree_rollback_failed" => Ok(IpcErrorCode::SubtreeRollbackFailed),
        "repository_scope_busy" => Ok(IpcErrorCode::RepositoryScopeBusy),
        "advisory_corpus_sync_busy" => Ok(IpcErrorCode::AdvisoryCorpusSyncBusy),
        "repository_lease_state_unavailable" => Ok(IpcErrorCode::RepositoryLeaseStateUnavailable),
        "repository_lease_closed" => Ok(IpcErrorCode::RepositoryLeaseClosed),
        "repository_lease_pending" => Ok(IpcErrorCode::RepositoryLeasePending),
        "repository_lease_fenced" => Ok(IpcErrorCode::RepositoryLeaseFenced),
        "repository_lease_malformed_control_record" => {
            Ok(IpcErrorCode::RepositoryLeaseMalformedControlRecord)
        }
        "repository_lease_foreign_control_record" => {
            Ok(IpcErrorCode::RepositoryLeaseForeignControlRecord)
        }
        "repository_lease_not_found" => Ok(IpcErrorCode::RepositoryLeaseNotFound),
        "repository_lease_foreign_owner" => Ok(IpcErrorCode::RepositoryLeaseForeignOwner),
        "repository_lease_capacity" => Ok(IpcErrorCode::RepositoryLeaseCapacity),
        "repository_lease_invalid_input" => Ok(IpcErrorCode::RepositoryLeaseInvalidInput),
        "repository_lease_invalid_clock" => Ok(IpcErrorCode::RepositoryLeaseInvalidClock),
        "repository_lease_generation_exhausted" => {
            Ok(IpcErrorCode::RepositoryLeaseGenerationExhausted)
        }
        "repository_lease_random_unavailable" => Ok(IpcErrorCode::RepositoryLeaseRandomUnavailable),
        "git_exit" => Ok(IpcErrorCode::Git),
        "structural_helper_cleanup" => Ok(IpcErrorCode::StructuralHelperCleanup),
        _unrecognized_code => Err(Error::RemoteProtocol {
            reason: shared_errors::RemoteProtocolRefusal::InvalidEnvelope,
        }),
    }
}

pub(crate) fn outcome_unknown_ipc_error() -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteProtocol,
        message: OUTCOME_UNKNOWN.to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}

fn remote_clone_ipc_error(error: RemoteCloneFailure) -> IpcError {
    match error {
        RemoteCloneFailure::Operation(error) => IpcError::from(error),
        RemoteCloneFailure::Rpc(failure) => rpc_failure_ipc_error(*failure),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn start_remote_clone(
    window: tauri::Window,
    session_id: String,
    incarnation: String,
    request: RemoteCloneRequest,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<CloneStartOutcome, IpcError> {
    let registered = registry.inner().get(window.label()).map_err(ipc_error)?;
    core::start_remote_clone_impl(request, |operation| {
        service.inner().request_host(&registered, &session_id, &incarnation, operation)
    })
    .await
    .map_err(remote_clone_ipc_error)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_remote_clone(
    window: tauri::Window,
    session_id: String,
    incarnation: String,
    job_id: String,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<CloneCancelOutcome, IpcError> {
    let registered = registry.inner().get(window.label()).map_err(ipc_error)?;
    core::cancel_remote_clone_impl(job_id, |operation| {
        service.inner().request_host(&registered, &session_id, &incarnation, operation)
    })
    .await
    .map_err(remote_clone_ipc_error)
}

#[cfg(test)]
#[path = "../tests/private/remote_routing.rs"]
mod routing_tests;
#[cfg(test)]
#[path = "../tests/private/remote_connections.rs"]
mod tests;
#[cfg(test)]
#[path = "../tests/private/remote_workers.rs"]
mod worker_tests;

#[path = "remote_read_jobs.rs"]
mod read_jobs;

#[path = "remote_routing.rs"]
pub mod routing;

#[path = "remote_connection_service.rs"]
pub mod service;

#[path = "remote_workers.rs"]
pub mod workers;
