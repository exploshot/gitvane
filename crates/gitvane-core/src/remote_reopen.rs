use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};

use crate::recover_lock;
use providers_remote::{
    Cancellation, ClientCloneProgress, ClientInvalidations, DaemonDeploymentConsent,
};
use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::JobId;
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneJobUpdate, CloneProgressFrame, CloneStartOutcome, RemoteCloneRequest,
};
use shared_types::remote_connect::{
    RemoteConnectIntent, RemoteConnectionCatalog, RemoteDisconnectReason, RemoteLossCause,
    RemoteRepositoryBinding, RemoteRepositoryEvent, SSH_CONFIG_PORT,
};
use shared_types::remote_consent::{
    RemoteDeploymentConsentRequest, RemoteDeploymentTarget, ResourceBundleStatus,
};
use shared_types::remote_host_specs::RemoteHostSpecsRequest;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult};
use shared_types::remote_protocol::{
    ProtocolText, RemoteCloneJobId, RemoteGrantId, RpcFailureCode, RpcMethod, RpcOperation,
    RpcResponse,
};
use tokio::sync::mpsc;
use workspace_runtime::dashboard::DashboardFuture;
use workspace_runtime::dashboard_reopen::{ConnectFuture, RemoteReopener};
use workspace_runtime::jobs::JobLane;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::recent_repositories::{
    LiveLocations, ReconnectableRemoteRecent, RemoteRecentLocation, RemoteRecentTarget,
    RemoteSessions, remote_recent_target,
};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::repository_registry::{
    LabelPolicy, REPOSITORY_ALREADY_GRANTED, RegisteredRepository,
};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use crate::remote_connections::{
    HeadlessRemoteConnection, RemoteTransportConfig, RemoteWorkerFailure, cancel_remote_clone_impl,
    connect_headless_staged, launch_worker_impl, list_worker_profiles_impl, remote_code,
    start_remote_clone_impl,
};
use crate::remote_loss::RemoteLossLog;
use crate::remote_reconnect::{Intents, ReconnectSupervision, ReconnectTarget, catalog_key};
use crate::remote_repository_events::RepositoryEventHub;
use crate::remote_routing::{
    mutation_request, read_request, settle_mutation, settle_read, settle_response,
    settle_transport, transport_request,
};
use crate::remote_workers::{
    OutputOwner, RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerProfile,
    RemoteWorkerSubscription, SendOutput, forward_worker_output,
};

pub const MAX_REMOTE_SESSIONS: usize = 16;
pub const MAX_RETAINED_CLEANUP_FAILURES: usize = MAX_REMOTE_SESSIONS;
const DAEMON_DIAGNOSIS_HINT: &str =
    "check the daemon on the host for AppArmor or seccomp denials and the open-file limit";
const LOCATION_SEPARATOR: char = ':';
const SESSION_STATE: &str = "remote reopen sessions";
const TRANSPORT_JOBS_STATE: &str = "remote transport jobs";
const SESSION_OWNER: &str = "gitvane_core::remote_reopen";
const LEASE_RESULT_MISMATCH: &str = "remote lease result mismatch";
const WATCH_RESULT_MISMATCH: &str = "remote watch restart result mismatch";
const INDEX_RESULT_MISMATCH: &str = "remote index progress result mismatch";
const TASK_ID_ENTROPY_BYTES: usize = 16;
const OUTPUT_STATE: &str = "remote worker output";
const SESSION_CAPACITY_REACHED: &str = "remote reopen session capacity reached";
const SESSION_ALREADY_ADMITTED: &str = "remote reopen session already admitted";
const CLONE_DESTINATION_MISMATCH: &str = "remote clone destination differs from the requested one";
const CLONE_PROGRESS_OVERFLOW: &str =
    "remote clone progress overflowed before the job id was known";
pub const MAX_CLONE_PROGRESS_SUBSCRIBERS: usize = 8;
pub const MAX_PENDING_CLONE_FRAMES: usize = 256;
const TERMINAL_RESERVED_SLOTS: usize = 1;

pub type SessionFuture<'a, T> =
    Pin<Box<dyn Future<Output = std::result::Result<T, RemoteConnectError>> + Send + 'a>>;
pub type RequestFuture<'a> =
    Pin<Box<dyn Future<Output = Result<RpcResponse<RepositoryResult>>> + Send + 'a>>;

const SESSION_CLOSED_MID_WRITE: &str = "the remote session was closed before the answer";

pub trait RemoteSession: Send + Sync {
    fn end_waiting(&self, _endpoint: &str) -> bool {
        false
    }
    fn endpoints(&self) -> Result<Vec<String>>;
    fn daemon_version(&self) -> String;
    fn request(&self, endpoint: String, operation: RepositoryOperation) -> RequestFuture<'_> {
        self.request_cancellable(endpoint, operation, Cancellation::default())
    }
    fn request_cancellable(
        &self,
        endpoint: String,
        operation: RepositoryOperation,
        cancellation: Cancellation,
    ) -> RequestFuture<'_>;
    fn shutdown(&self) -> SessionFuture<'_, ()>;
    fn worker_origin(&self, endpoint: &str) -> Result<RemoteWorkerOrigin>;
    fn resource_bundle_status(&self) -> ResourceBundleStatus;
    fn subscribe_worker_output(&self, send: SendOutput) -> Result<RemoteWorkerSubscription>;
    fn acknowledge_worker_output(&self, subscription: u64, delivered: u64) -> Result<()>;
    fn release_worker_output(&self, subscription: u64) -> Result<()>;
    fn worker_output_ended(&self) -> Result<Option<String>>;
    fn subscribe_clone_progress(&self) -> Result<CloneProgressReceiver>;
    fn catalog(&self) -> Result<Option<RemoteConnectionCatalog>> {
        Ok(None)
    }
    fn closed_peer_report(&self) -> SessionFuture<'_, Option<String>> {
        Box::pin(async { Ok(None) })
    }
    fn ended(&self) -> bool {
        false
    }
    fn add_repository(&self, _label: ProtocolText, _path: String) -> SessionFuture<'_, String> {
        Box::pin(async { Err(RemoteConnectError::InvalidCatalog) })
    }
}

pub struct SessionClone {
    pub start: CloneStartOutcome,
    pub updates: CloneProgressReceiver,
}

pub async fn start_session_clone(
    session: &dyn RemoteSession,
    endpoint: String,
    request: RemoteCloneRequest,
) -> Result<SessionClone> {
    let updates = session.subscribe_clone_progress()?;
    let requested = request.destination().clone();
    let start =
        start_remote_clone_impl(request, |operation| session.request(endpoint.clone(), operation))
            .await
            .map_err(crate::live_jobs::clone_failure)?;
    let bound = if start.destination == requested {
        updates.bind(start.job_id.clone())
    } else {
        Err(Error::RemoteTransport { reason: CLONE_DESTINATION_MISMATCH })
    };
    match bound {
        Ok(()) => Ok(SessionClone { start, updates }),
        Err(error) => Err(match cancel_session_clone(session, endpoint, &start.job_id).await {
            Ok(_) => error,
            Err(cleanup) => error.with_cleanup(cleanup),
        }),
    }
}

pub async fn cancel_session_clone(
    session: &dyn RemoteSession,
    endpoint: String,
    job_id: &RemoteCloneJobId,
) -> Result<CloneCancelOutcome> {
    cancel_remote_clone_impl(job_id.as_str().to_owned(), |operation| {
        session.request(endpoint, operation)
    })
    .await
    .map_err(crate::live_jobs::clone_failure)
}

impl RemoteWorkerFailure {
    pub fn into_error(self) -> Error {
        match self {
            Self::Operation(error) => error,
            Self::Rpc(failure) => crate::live_jobs::rpc_failure(*failure),
        }
    }
}

pub async fn list_session_worker_profiles(
    session: &dyn RemoteSession,
    endpoint: &str,
) -> Result<Vec<RemoteWorkerProfile>> {
    list_worker_profiles_impl(|operation| session.request(endpoint.to_owned(), operation))
        .await
        .map_err(RemoteWorkerFailure::into_error)
}

pub async fn restart_session_watch(session: &dyn RemoteSession, endpoint: &str) -> Result<()> {
    let response = session.request(endpoint.to_owned(), RepositoryOperation::RestartWatch).await?;
    match settle_response(response)? {
        RepositoryResult::WatchRestarted => Ok(()),
        _ => Err(Error::RemoteTransport { reason: WATCH_RESULT_MISMATCH }),
    }
}

pub async fn launch_session_worker(
    session: &dyn RemoteSession,
    endpoint: &str,
    profile_id: String,
    input: String,
) -> Result<RemoteWorkerLaunch> {
    let origin = session.worker_origin(endpoint)?;
    require_staged_resources(session.resource_bundle_status())?;
    let mut entropy = [0u8; TASK_ID_ENTROPY_BYTES];
    getrandom::fill(&mut entropy).map_err(|_| Error::ProcessStateUnavailable {
        state: OUTPUT_STATE,
        owner: SESSION_OWNER,
    })?;
    let task_id = entropy.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    launch_worker_impl(profile_id, task_id, input, |operation| async move {
        Ok((session.request(endpoint.to_owned(), operation).await?, origin))
    })
    .await
    .map_err(RemoteWorkerFailure::into_error)
}

pub(crate) fn require_staged_resources(status: ResourceBundleStatus) -> Result<()> {
    let refusal = match status {
        ResourceBundleStatus::Available => return Ok(()),
        ResourceBundleStatus::FailedVerification => {
            RemoteConnectError::ResourceBundleFailedVerification
        }
        ResourceBundleStatus::Missing | ResourceBundleStatus::Unknown => {
            RemoteConnectError::ResourceBundleUnavailable
        }
    };
    Err(Error::RemoteConnection { message: refusal.to_string() })
}

pub async fn session_worktree_blocked(session: &dyn RemoteSession, endpoint: &str) -> Result<bool> {
    worktree_blocked_impl(|operation| session.request(endpoint.to_owned(), operation)).await
}

pub async fn worktree_blocked_impl<F, Fut>(request_repository: F) -> Result<bool>
where
    F: FnOnce(RepositoryOperation) -> Fut,
    Fut: Future<Output = Result<RpcResponse<RepositoryResult>>>,
{
    let operation = RepositoryOperation::LeaseControl(LeaseControlOperation::ListRepository {});
    match request_repository(operation).await? {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
                Ok(!leases.leases().is_empty())
            }
            _ => Err(Error::RemoteTransport { reason: LEASE_RESULT_MISMATCH }),
        },
        RpcResponse::Failure(failure) => Err(crate::live_jobs::rpc_failure(failure)),
    }
}

pub trait RemoteSessionConnector: Send + Sync + 'static {
    fn connect(&self, intent: RemoteConnectIntent) -> SessionFuture<'_, Arc<dyn RemoteSession>>;
}

enum CloneRoute {
    Pending { frames: Vec<CloneProgressFrame>, overflowed: bool },
    Job(RemoteCloneJobId),
}

struct CloneSubscriber {
    id: u64,
    route: CloneRoute,
    sender: mpsc::Sender<CloneJobUpdate>,
}

impl CloneSubscriber {
    fn accept(&mut self, frame: &CloneProgressFrame) -> bool {
        match &mut self.route {
            CloneRoute::Pending { frames, overflowed } => {
                if frames.len() < MAX_PENDING_CLONE_FRAMES {
                    frames.push(frame.clone());
                } else {
                    *overflowed = true;
                }
                true
            }
            CloneRoute::Job(job) if *job != frame.job_id => true,
            CloneRoute::Job(_) => {
                send_clone_update(&self.sender, frame.update.clone()) && !frame.update.is_terminal()
            }
        }
    }
}

fn send_clone_update(sender: &mpsc::Sender<CloneJobUpdate>, update: CloneJobUpdate) -> bool {
    if !update.is_terminal() && sender.capacity() <= TERMINAL_RESERVED_SLOTS {
        return true;
    }
    !matches!(sender.try_send(update), Err(mpsc::error::TrySendError::Closed(_)))
}

#[derive(Default)]
struct CloneSubscribers {
    subscribers: Vec<CloneSubscriber>,
    next_id: u64,
    ended: Option<Error>,
}

impl CloneSubscribers {
    fn subscribe(&mut self) -> Result<(u64, mpsc::Receiver<CloneJobUpdate>)> {
        if let Some(error) = &self.ended {
            return Err(error.clone());
        }
        if self.subscribers.len() >= MAX_CLONE_PROGRESS_SUBSCRIBERS {
            return Err(Error::RemoteRequestCapacityBusy);
        }
        let (sender, receiver) = mpsc::channel(MAX_PENDING_CLONE_FRAMES);
        let id = self.next_id;
        self.next_id += 1;
        self.subscribers.push(CloneSubscriber {
            id,
            route: CloneRoute::Pending { frames: Vec::new(), overflowed: false },
            sender,
        });
        Ok((id, receiver))
    }

    fn bind(&mut self, id: u64, job: RemoteCloneJobId) -> Result<()> {
        let Some(subscriber) = self.subscribers.iter_mut().find(|subscriber| subscriber.id == id)
        else {
            return Err(match &self.ended {
                Some(error) => error.clone(),
                None => Error::RemoteSessionUnavailable,
            });
        };
        let route = std::mem::replace(&mut subscriber.route, CloneRoute::Job(job.clone()));
        let CloneRoute::Pending { frames, overflowed } = route else {
            return Ok(());
        };
        if overflowed {
            return Err(Error::RemoteTransport { reason: CLONE_PROGRESS_OVERFLOW });
        }
        let mut finished = false;
        for frame in frames.into_iter().filter(|frame| frame.job_id == job) {
            finished |= frame.update.is_terminal();
            if !send_clone_update(&subscriber.sender, frame.update) {
                return Err(Error::RemoteSessionUnavailable);
            }
        }
        if finished {
            self.subscribers.retain(|subscriber| subscriber.id != id);
        }
        Ok(())
    }

    fn publish(&mut self, frame: &CloneProgressFrame) {
        self.subscribers.retain_mut(|subscriber| subscriber.accept(frame));
    }

    fn release(&mut self, id: u64) {
        self.subscribers.retain(|subscriber| subscriber.id != id);
    }

    fn end(&mut self, error: Error) {
        self.ended = Some(error);
        self.subscribers.clear();
    }
}

pub struct CloneProgressReceiver {
    id: u64,
    router: Weak<Mutex<CloneSubscribers>>,
    updates: mpsc::Receiver<CloneJobUpdate>,
}

impl CloneProgressReceiver {
    fn bind(&self, job: RemoteCloneJobId) -> Result<()> {
        match self.router.upgrade() {
            Some(router) => recover_lock(&router).bind(self.id, job),
            None => Err(Error::RemoteSessionUnavailable),
        }
    }

    pub async fn recv(&mut self) -> Option<CloneJobUpdate> {
        self.updates.recv().await
    }
}

impl Drop for CloneProgressReceiver {
    fn drop(&mut self) {
        if let Some(router) = self.router.upgrade() {
            recover_lock(&router).release(self.id);
        }
    }
}

async fn forward_clone_progress(
    mut progress: ClientCloneProgress,
    subscribers: Arc<Mutex<CloneSubscribers>>,
) {
    let ended = loop {
        match progress.next().await {
            Ok(frame) => recover_lock(&subscribers).publish(&frame),
            Err(error) => break error,
        }
    };
    recover_lock(&subscribers).end(ended);
}

pub struct HeadlessSession {
    catalog: Arc<Mutex<RemoteConnectionCatalog>>,
    daemon_version: String,
    resource_bundle_status: ResourceBundleStatus,
    connection: SharedConnection,
    closing: Cancellation,
    waiting: Mutex<HashMap<String, Arc<Cancellation>>>,
    consent: Arc<dyn DaemonDeploymentConsent>,
    consent_request: RemoteDeploymentConsentRequest,
    outputs: Arc<Mutex<OutputOwner>>,
    forwarding: tokio::task::JoinHandle<()>,
    clone_subscribers: Arc<Mutex<CloneSubscribers>>,
    clone_forwarding: tokio::task::JoinHandle<()>,
    invalidation_forwarding: tokio::task::JoinHandle<()>,
}

type SharedConnection = Arc<tokio::sync::RwLock<Option<HeadlessRemoteConnection>>>;

static LOSS_LOG: LazyLock<RemoteLossLog> = LazyLock::new(RemoteLossLog::default);

async fn record_loss(
    catalog: &Mutex<RemoteConnectionCatalog>,
    connection: &SharedConnection,
) -> Option<RemoteLossCause> {
    let cause = match connection.read().await.as_ref()?.loss_cause().await {
        Ok(cause) => cause,
        Err(error) => {
            tracing::warn!(%error, "remote loss cause unavailable");
            return None;
        }
    };
    let session_id = match catalog.lock() {
        Ok(catalog) => catalog.session_id().as_str().to_owned(),
        Err(_) => {
            tracing::error!(state = SESSION_STATE, "state lock poisoned");
            return Some(cause);
        }
    };
    let record = cause.clone();
    match tokio::task::spawn_blocking(move || LOSS_LOG.record(&session_id, &record)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "remote loss was not logged"),
        Err(error) => tracing::warn!(%error, "remote loss log task failed"),
    }
    Some(cause)
}

async fn forward_invalidations(
    mut invalidations: ClientInvalidations,
    catalog: Arc<Mutex<RemoteConnectionCatalog>>,
    events: RepositoryEventHub,
) {
    loop {
        let invalidation = match invalidations.next().await {
            Ok(invalidation) => invalidation,
            Err(error) => {
                tracing::warn!(%error, "remote invalidation stream ended");
                return;
            }
        };
        let event = match catalog.lock() {
            Ok(catalog) => catalog.invalidation(&invalidation),
            Err(_) => {
                tracing::error!(state = SESSION_STATE, "state lock poisoned");
                return;
            }
        };
        match event {
            Ok(event) => {
                if let Err(error) = events.publish(&event) {
                    tracing::warn!(%error, "remote invalidation event delivery failed");
                }
            }
            Err(error) => tracing::warn!(%error, "remote invalidation rejected"),
        }
    }
}

impl HeadlessSession {
    pub fn new(
        mut connection: HeadlessRemoteConnection,
        events: RepositoryEventHub,
        consent: Arc<dyn DaemonDeploymentConsent>,
    ) -> std::result::Result<Self, RemoteConnectError> {
        let frames = connection.take_worker_output()?;
        let clone_progress = connection.take_clone_progress()?;
        let invalidations = connection.take_invalidations()?;
        let clone_subscribers = Arc::new(Mutex::new(CloneSubscribers::default()));
        let clone_forwarding =
            tokio::spawn(forward_clone_progress(clone_progress, Arc::clone(&clone_subscribers)));
        let catalog = Arc::new(Mutex::new(connection.catalog().clone()));
        let invalidation_forwarding = tokio::spawn(forward_invalidations(
            invalidations,
            Arc::clone(&catalog),
            events.clone(),
        ));
        let outputs = Arc::new(Mutex::new(OutputOwner::default()));
        let daemon_version = connection.catalog().daemon_version().to_owned();
        let resource_bundle_status = connection.resource_bundle_status();
        let consent_request = connection.consent_request().clone();
        let connection = Arc::new(tokio::sync::RwLock::new(Some(connection)));
        let forwarding = tokio::spawn({
            let (catalog, outputs) = (Arc::clone(&catalog), Arc::clone(&outputs));
            let connection = Arc::clone(&connection);
            async move {
                let ended = forward_worker_output(&*catalog, &outputs, frames).await;
                match outputs.lock() {
                    Ok(mut owner) => owner.end(ended.to_string()),
                    Err(_) => tracing::error!(state = OUTPUT_STATE, "state lock poisoned"),
                }
                let cause = record_loss(&catalog, &connection).await;
                match catalog.lock() {
                    Ok(catalog) => {
                        for event in
                            catalog.disconnected(RemoteDisconnectReason::TransportLost, cause)
                        {
                            if let Err(error) = events.publish(&event) {
                                tracing::warn!(%error, "remote disconnect event delivery failed");
                            }
                        }
                    }
                    Err(_) => tracing::error!(state = SESSION_STATE, "state lock poisoned"),
                }
            }
        });
        Ok(Self {
            catalog,
            daemon_version,
            resource_bundle_status,
            consent_request,
            connection,
            closing: Cancellation::default(),
            waiting: Mutex::default(),
            consent,
            outputs,
            forwarding,
            clone_subscribers,
            clone_forwarding,
            invalidation_forwarding,
        })
    }

    fn catalog_state(&self) -> Result<MutexGuard<'_, RemoteConnectionCatalog>> {
        self.catalog.lock().map_err(|_| Error::ProcessStateUnavailable {
            state: SESSION_STATE,
            owner: SESSION_OWNER,
        })
    }

    fn catalog_snapshot(&self) -> Result<RemoteConnectionCatalog> {
        Ok(self.catalog_state()?.clone())
    }

    fn attach_registered(
        &self,
        connection: &HeadlessRemoteConnection,
        grant_id: &RemoteGrantId,
        registered: RegisteredRepository,
    ) -> std::result::Result<String, RemoteConnectError> {
        let mut catalog = self.catalog.lock().map_err(|_| RemoteConnectError::SupervisorStopped)?;
        if catalog
            .repositories()
            .iter()
            .any(|known| known.repository_path() == registered.repository_path)
        {
            return Err(Error::Validation { reason: REPOSITORY_ALREADY_GRANTED.to_owned() }.into());
        }
        connection.admit_grant(grant_id.clone())?;
        catalog.add_repository(grant_id.clone(), registered.label, registered.repository_path)
    }

    fn outputs(&self) -> Result<MutexGuard<'_, OutputOwner>> {
        self.outputs.lock().map_err(|_| Error::ProcessStateUnavailable {
            state: OUTPUT_STATE,
            owner: SESSION_OWNER,
        })
    }
}

impl Drop for HeadlessSession {
    fn drop(&mut self) {
        self.forwarding.abort();
        self.clone_forwarding.abort();
        self.invalidation_forwarding.abort();
    }
}

impl RemoteSession for HeadlessSession {
    fn catalog(&self) -> Result<Option<RemoteConnectionCatalog>> {
        self.catalog_snapshot().map(Some)
    }

    fn endpoints(&self) -> Result<Vec<String>> {
        Ok(self
            .catalog_state()?
            .repositories()
            .iter()
            .map(|repository| repository.endpoint().to_owned())
            .collect())
    }

    fn daemon_version(&self) -> String {
        self.daemon_version.clone()
    }

    fn request_cancellable(
        &self,
        endpoint: String,
        operation: RepositoryOperation,
        cancellation: Cancellation,
    ) -> RequestFuture<'_> {
        Box::pin(async move {
            let grant = self
                .catalog_state()?
                .repositories()
                .iter()
                .find(|repository| repository.endpoint() == endpoint)
                .ok_or(Error::RemoteSessionUnavailable)?
                .grant_id()
                .clone();
            let write = matches!(
                operation.method(),
                RpcMethod::RepositoryMutation | RpcMethod::RepositoryTransport
            );
            let token =
                Arc::clone(recover_lock(&self.waiting).entry(endpoint.clone()).or_default());
            let ended = Cancellation::clone(&token);
            let fetch = matches!(
                operation,
                RepositoryOperation::Transport(
                    TransportOperation::Fetch { .. }
                        | TransportOperation::Unshallow { .. }
                        | TransportOperation::FetchMissing { .. }
                )
            );
            let _writing = (write && !fetch).then_some(token);
            let gone = || {
                if !write {
                    return Error::RemotePeerClosed;
                }
                let (code, class) = remote_code(RpcFailureCode::OutcomeUnknown);
                Error::RemoteCall { code, class, message: SESSION_CLOSED_MID_WRITE.to_owned() }
            };
            let connection = self.connection.read().await;
            let live = connection.as_ref().ok_or(Error::RemotePeerClosed)?;
            tokio::select! {
                biased;
                () = self.closing.cancelled() => Err(gone()),
                () = ended.cancelled(), if write => Err(gone()),
                response = live.request_grant(grant, operation, cancellation) => response,
            }
        })
    }

    fn end_waiting(&self, endpoint: &str) -> bool {
        let Some(token) = recover_lock(&self.waiting).remove(endpoint) else { return false };
        let writing = Arc::strong_count(&token) > 1;
        token.request();
        writing
    }

    fn ended(&self) -> bool {
        !self
            .connection
            .try_read()
            .is_ok_and(|connection| connection.as_ref().is_some_and(|live| !live.ended()))
    }

    fn closed_peer_report(&self) -> SessionFuture<'_, Option<String>> {
        Box::pin(async move {
            match self.connection.read().await.as_ref() {
                Some(connection) => connection.daemon_exit_report().map(Some),
                None => Ok(None),
            }
        })
    }

    fn shutdown(&self) -> SessionFuture<'_, ()> {
        Box::pin(async move {
            self.forwarding.abort();
            self.invalidation_forwarding.abort();
            self.closing.request();
            match self.connection.write().await.take() {
                Some(connection) => connection.shutdown().await,
                None => Ok(()),
            }
        })
    }

    fn worker_origin(&self, endpoint: &str) -> Result<RemoteWorkerOrigin> {
        RemoteWorkerOrigin::for_endpoint(&*self.catalog_state()?, endpoint)
    }

    fn resource_bundle_status(&self) -> ResourceBundleStatus {
        self.resource_bundle_status
    }

    fn add_repository(&self, label: ProtocolText, path: String) -> SessionFuture<'_, String> {
        Box::pin(async move {
            self.consent.still_granted(&self.consent_request)?;
            let connection = self.connection.read().await;
            let connection = connection.as_ref().ok_or(Error::RemotePeerClosed)?;
            let operation = RepositoryOperation::LiveControl(LiveOperation::RegisterRepository {
                label,
                label_policy: LabelPolicy::Disambiguate,
                repository_path: path,
            });
            let result = connection.request_host(operation).await.and_then(settle_response)?;
            let RepositoryResult::LiveControl(LiveResult::RepositoryRegistered(registered)) =
                result
            else {
                return Err(RemoteConnectError::InvalidCatalog);
            };
            let grant_id = registered.grant_id.clone().ok_or(RemoteConnectError::InvalidCatalog)?;
            let attached = self.attach_registered(connection, &grant_id, registered);
            let Err(primary) = attached else { return attached };
            let held = self
                .catalog_state()?
                .repositories()
                .iter()
                .any(|known| known.grant_id() == &grant_id);
            if held {
                return Err(primary);
            }
            let release = RepositoryOperation::LiveControl(LiveOperation::ReleaseRepository {
                grant_id: grant_id.clone(),
            });
            let released = connection.request_host(release).await.and_then(settle_response);
            match released.map(drop).and(connection.release_grant(&grant_id)) {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(RemoteConnectError::CleanupFailed {
                    primary: Box::new(primary),
                    cleanup: Box::new(cleanup.into()),
                }),
            }
        })
    }

    fn subscribe_worker_output(&self, send: SendOutput) -> Result<RemoteWorkerSubscription> {
        self.outputs()?.subscribe_channel(send)
    }

    fn acknowledge_worker_output(&self, subscription: u64, delivered: u64) -> Result<()> {
        self.outputs()?.acknowledge(subscription, delivered)
    }

    fn release_worker_output(&self, subscription: u64) -> Result<()> {
        self.outputs()?.unsubscribe(subscription);
        Ok(())
    }

    fn worker_output_ended(&self) -> Result<Option<String>> {
        Ok(self.outputs()?.ended().map(str::to_owned))
    }

    fn subscribe_clone_progress(&self) -> Result<CloneProgressReceiver> {
        let (id, updates) = recover_lock(&self.clone_subscribers).subscribe()?;
        Ok(CloneProgressReceiver { id, router: Arc::downgrade(&self.clone_subscribers), updates })
    }
}

pub struct StagedConnector {
    config: Arc<RemoteTransportConfig>,
    events: RepositoryEventHub,
}

impl StagedConnector {
    pub fn new(config: Arc<RemoteTransportConfig>, events: RepositoryEventHub) -> Self {
        Self { config, events }
    }
}

impl RemoteSessionConnector for StagedConnector {
    fn connect(&self, intent: RemoteConnectIntent) -> SessionFuture<'_, Arc<dyn RemoteSession>> {
        Box::pin(async move {
            let connection = connect_headless_staged(&self.config, intent).await?;
            Ok(Arc::new(HeadlessSession::new(
                connection,
                self.events.clone(),
                Arc::clone(&self.config.consent),
            )?) as Arc<dyn RemoteSession>)
        })
    }
}

pub struct RemoteRepositoryDisplay {
    pub name: String,
    pub location: String,
}

impl RemoteRepositoryDisplay {
    fn of(location: &RemoteRecentLocation, binding: &RemoteRepositoryBinding) -> Result<Self> {
        let path = binding.repository_path();
        let name = binding.label().as_str().to_owned();
        let host = match location.port {
            Some(port) => format!("{}{LOCATION_SEPARATOR}{port}", location.host),
            None => location.host.clone(),
        };
        Ok(Self { name, location: format!("{host}{LOCATION_SEPARATOR}{path}") })
    }
}

pub struct RemoteHostSummary {
    pub daemon_version: String,
    pub repositories: usize,
    pub specs_request: RemoteHostSpecsRequest,
}

struct LiveSession {
    endpoint: String,
    session: Arc<dyn RemoteSession>,
}

type HostKey = (String, Option<String>, Option<u16>);

fn host_key(location: &RemoteRecentLocation) -> HostKey {
    (location.host.clone(), location.user.clone(), location.port)
}

struct DisplacedRepository {
    location: RemoteRecentLocation,
    label: ProtocolText,
}

#[derive(Default)]
struct ReopenState {
    sessions: HashMap<RemoteRecentLocation, LiveSession>,
    unreachable: HashSet<RemoteRecentLocation>,
    unreported_cleanup: HashMap<RemoteRecentLocation, RemoteConnectError>,
    displaced: HashMap<HostKey, Vec<DisplacedRepository>>,
}

pub struct SessionRemoteReopener {
    connector: Arc<dyn RemoteSessionConnector>,
    state: Mutex<ReopenState>,
    host_locks: Mutex<HashMap<HostKey, Arc<tokio::sync::Mutex<()>>>>,
    transport_jobs: Mutex<HashMap<JobId, Weak<Cancellation>>>,
    events: RepositoryEventHub,
    intents: Intents,
}

fn wire_port(port: Option<u16>) -> u16 {
    match port {
        Some(port) => port,
        None => SSH_CONFIG_PORT,
    }
}

fn reconnect_intent(
    recent: &ReconnectableRemoteRecent,
    displaced_label: Option<ProtocolText>,
) -> std::result::Result<RemoteConnectIntent, RemoteConnectError> {
    let label = match displaced_label {
        Some(label) => label,
        None => ProtocolText::try_from(recent.descriptor.label.clone())?,
    };
    RemoteConnectIntent::new(
        recent.descriptor.host.clone(),
        recent.user.clone(),
        wire_port(recent.descriptor.port),
        label,
        recent.descriptor.remote_path.clone(),
    )
}

pub fn consent_target_for_recent(
    path: &str,
) -> std::result::Result<RemoteDeploymentTarget, RemoteConnectError> {
    match remote_recent_target(path)? {
        RemoteRecentTarget::Reconnectable(recent) => RemoteDeploymentTarget::new(
            recent.descriptor.host,
            recent.user,
            wire_port(recent.descriptor.port),
        ),
        RemoteRecentTarget::Session => {
            Err(RemoteConnectError::Protocol(Error::RemoteSessionUnavailable))
        }
    }
}

async fn shutdown_after(
    session: Arc<dyn RemoteSession>,
    primary: RemoteConnectError,
) -> RemoteConnectError {
    match session.shutdown().await {
        Ok(()) => primary,
        Err(cleanup) => RemoteConnectError::CleanupFailed {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        },
    }
}

impl SessionRemoteReopener {
    pub fn new(connector: Arc<dyn RemoteSessionConnector>) -> Self {
        Self::with_events(connector, RepositoryEventHub::default())
    }

    pub fn with_events(
        connector: Arc<dyn RemoteSessionConnector>,
        events: RepositoryEventHub,
    ) -> Self {
        Self {
            connector,
            state: Mutex::new(ReopenState::default()),
            host_locks: Mutex::new(HashMap::new()),
            transport_jobs: Mutex::new(HashMap::new()),
            events,
            intents: Intents::default(),
        }
    }

    fn transport_jobs(&self) -> Result<MutexGuard<'_, HashMap<JobId, Weak<Cancellation>>>> {
        self.transport_jobs.lock().map_err(|_| Error::ProcessStateUnavailable {
            state: TRANSPORT_JOBS_STATE,
            owner: SESSION_OWNER,
        })
    }

    fn register_transport(&self, job: JobId) -> Result<Arc<Cancellation>> {
        let cancellation = Arc::new(Cancellation::default());
        let mut jobs = self.transport_jobs()?;
        jobs.retain(|_, live| live.strong_count() > 0);
        jobs.insert(job, Arc::downgrade(&cancellation));
        Ok(cancellation)
    }

    pub fn staged(config: Arc<RemoteTransportConfig>) -> Self {
        let events = RepositoryEventHub::default();
        Self::with_events(Arc::new(StagedConnector::new(config, events.clone())), events)
    }

    pub fn events(&self) -> &RepositoryEventHub {
        &self.events
    }

    fn state(&self) -> Result<MutexGuard<'_, ReopenState>> {
        self.state.lock().map_err(|_| Error::ProcessStateUnavailable {
            state: SESSION_STATE,
            owner: SESSION_OWNER,
        })
    }

    fn host_lock(
        &self,
        location: &RemoteRecentLocation,
    ) -> std::result::Result<Arc<tokio::sync::Mutex<()>>, RemoteConnectError> {
        let mut locks =
            self.host_locks.lock().map_err(|_| RemoteConnectError::SupervisorStopped)?;
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        Ok(Arc::clone(locks.entry(host_key(location)).or_default()))
    }

    pub fn session(&self, endpoint: &str) -> Result<Option<Arc<dyn RemoteSession>>> {
        Ok(self
            .state()?
            .sessions
            .values()
            .find(|live| live.endpoint == endpoint)
            .map(|live| Arc::clone(&live.session)))
    }

    pub fn location(&self, endpoint: &str) -> Result<RemoteRecentLocation> {
        self.state()?
            .sessions
            .iter()
            .find(|(_, live)| live.endpoint == endpoint)
            .map(|(location, _)| location.clone())
            .ok_or(Error::RemoteSessionUnavailable)
    }

    pub fn repository_display(&self, endpoint: &str) -> Result<RemoteRepositoryDisplay> {
        let state = self.state()?;
        let (location, live) = state
            .sessions
            .iter()
            .find(|(_, live)| live.endpoint == endpoint)
            .ok_or(Error::RemoteSessionUnavailable)?;
        let invalid = || crate::live_jobs::connection_failure(RemoteConnectError::InvalidCatalog);
        let catalog = live.session.catalog()?.ok_or_else(invalid)?;
        let binding = catalog
            .repositories()
            .iter()
            .find(|binding| binding.endpoint() == endpoint)
            .ok_or_else(invalid)?;
        RemoteRepositoryDisplay::of(location, binding)
    }

    pub fn host_summary(&self, endpoint: &str) -> Result<RemoteHostSummary> {
        let state = self.state()?;
        let (location, live) = state
            .sessions
            .iter()
            .find(|(_, live)| live.endpoint == endpoint)
            .ok_or(Error::RemoteSessionUnavailable)?;
        let specs_request = RemoteHostSpecsRequest::new(
            location.host.clone(),
            location.user.clone(),
            wire_port(location.port),
        )
        .map_err(Error::RemoteHostSpecs)?;
        Ok(RemoteHostSummary {
            daemon_version: live.session.daemon_version(),
            repositories: live.session.endpoints()?.len(),
            specs_request,
        })
    }

    pub fn sessions(&self) -> Result<RemoteSessions> {
        let state = self.state()?;
        Ok(RemoteSessions {
            live_endpoints: state
                .sessions
                .values()
                .filter(|live| !live.session.ended())
                .map(|live| live.endpoint.clone())
                .collect(),
            unreachable_locations: state
                .unreachable
                .iter()
                .filter(|location| {
                    !state.sessions.keys().any(|live| host_key(live) == host_key(location))
                })
                .cloned()
                .collect(),
        })
    }

    pub fn live_locations(&self) -> Result<LiveLocations> {
        Ok(self
            .state()?
            .sessions
            .iter()
            .map(|(location, live)| (location.clone(), live.endpoint.clone()))
            .collect())
    }

    pub fn take_cleanup_failures(&self) -> Result<Vec<RemoteConnectError>> {
        Ok(self.state()?.unreported_cleanup.drain().map(|(_, error)| error).collect())
    }

    fn retain_cleanup_failure(
        &self,
        location: RemoteRecentLocation,
        error: RemoteConnectError,
    ) -> std::result::Result<(), RemoteConnectError> {
        let mut state = self.state()?;
        if !state.unreported_cleanup.contains_key(&location)
            && state.unreported_cleanup.len() >= MAX_RETAINED_CLEANUP_FAILURES
        {
            return Err(RemoteConnectError::CleanupRetentionLimitReached);
        }
        state.unreported_cleanup.insert(location, error);
        Ok(())
    }

    pub async fn shutdown_all(&self) -> std::result::Result<(), RemoteConnectError> {
        let sessions: Vec<Arc<dyn RemoteSession>> = {
            let mut state = self.state()?;
            state.displaced.clear();
            let mut distinct: Vec<Arc<dyn RemoteSession>> = Vec::new();
            for (_, live) in state.sessions.drain() {
                if !distinct.iter().any(|known| Arc::ptr_eq(known, &live.session)) {
                    distinct.push(live.session);
                }
            }
            distinct
        };
        let mut failure: Option<RemoteConnectError> = None;
        let outcomes =
            futures_util::future::join_all(sessions.iter().map(|session| session.shutdown())).await;
        for outcome in outcomes {
            if let Err(cleanup) = outcome {
                failure = Some(match failure {
                    Some(primary) => RemoteConnectError::CleanupFailed {
                        primary: Box::new(primary),
                        cleanup: Box::new(cleanup),
                    },
                    None => cleanup,
                });
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn live_endpoint(&self, path: String) -> std::result::Result<String, RemoteConnectError> {
        let live = self.state()?.sessions.values().any(|session| session.endpoint == path);
        if live {
            Ok(path)
        } else {
            Err(RemoteConnectError::Protocol(Error::RemoteSessionUnavailable))
        }
    }

    fn reusable_endpoint(
        &self,
        location: &RemoteRecentLocation,
    ) -> std::result::Result<Option<String>, RemoteConnectError> {
        let state = self.state()?;
        if state.sessions.len() >= MAX_REMOTE_SESSIONS && !state.sessions.contains_key(location) {
            return Err(capacity_reached());
        }
        let live = state.sessions.get(location).filter(|live| !live.session.ended());
        Ok(live.map(|live| live.endpoint.clone()))
    }

    fn admit(
        &self,
        location: RemoteRecentLocation,
        endpoint: &str,
        session: &Arc<dyn RemoteSession>,
    ) -> std::result::Result<(), RemoteConnectError> {
        let mut state = self.state()?;
        if state.sessions.contains_key(&location) {
            return Err(RemoteConnectError::Protocol(Error::Validation {
                reason: SESSION_ALREADY_ADMITTED.to_owned(),
            }));
        }
        state.unreachable.remove(&location);
        if state.sessions.len() >= MAX_REMOTE_SESSIONS {
            return Err(capacity_reached());
        }
        let host = host_key(&location);
        if let Some(displaced) = state.displaced.get_mut(&host) {
            displaced.retain(|known| known.location != location);
            if displaced.is_empty() {
                state.displaced.remove(&host);
            }
        }
        state.sessions.insert(
            location,
            LiveSession { endpoint: endpoint.to_owned(), session: Arc::clone(session) },
        );
        Ok(())
    }

    fn record_reachability(
        &self,
        location: RemoteRecentLocation,
        error: &RemoteConnectError,
    ) -> std::result::Result<(), RemoteConnectError> {
        match error.without_diagnostics() {
            RemoteConnectError::HostUnreachable { .. } => {
                self.state()?.unreachable.insert(location);
            }
            RemoteConnectError::ConsentMissing
            | RemoteConnectError::ConsentArtifactUnapproved
            | RemoteConnectError::Cancelled => {
                self.state()?.unreachable.remove(&location);
            }
            _ => {}
        }
        Ok(())
    }

    async fn connect_path(&self, path: String) -> std::result::Result<String, RemoteConnectError> {
        let recent = match remote_recent_target(&path)? {
            RemoteRecentTarget::Session => return self.live_endpoint(path),
            RemoteRecentTarget::Reconnectable(recent) => recent,
        };
        let location = recent.location();
        if let Some(endpoint) = self.reusable_endpoint(&location)? {
            return Ok(endpoint);
        }
        let host_lock = self.host_lock(&location)?;
        let _host = host_lock.lock().await;
        if let Some(ended) = self.host_session(&location)?.filter(|host| host.ended()) {
            self.discard_session(&ended, &location).await?;
        }
        if let Some(endpoint) = self.reusable_endpoint(&location)? {
            return Ok(endpoint);
        }
        let intent = reconnect_intent(&recent, self.displaced_label(&location)?)?;
        if let Some(host) = self.host_session(&location)? {
            let repository = intent.repository();
            let attached = self
                .attach_repository(
                    location.clone(),
                    &host,
                    repository.label().clone(),
                    repository.path().to_owned(),
                )
                .await;
            match attached {
                Err(_) if host.ended() => {
                    self.discard_session(&host, &location).await?;
                }
                settled => {
                    if let Err(error) = &settled {
                        self.record_reachability(location.clone(), error)?;
                    }
                    return settled;
                }
            }
        }
        let session = match self.connector.connect(intent.clone()).await {
            Ok(session) => session,
            Err(error) => {
                self.record_reachability(location, &error)?;
                return Err(error);
            }
        };
        self.adopt(location, session, intent).await
    }

    async fn discard_session(
        &self,
        session: &Arc<dyn RemoteSession>,
        location: &RemoteRecentLocation,
    ) -> std::result::Result<(), RemoteConnectError> {
        if self.evict_session(session)?
            && let Err(cleanup) = session.shutdown().await
        {
            self.retain_cleanup_failure(location.clone(), cleanup)?;
        }
        Ok(())
    }

    fn displaced_label(&self, location: &RemoteRecentLocation) -> Result<Option<ProtocolText>> {
        Ok(self.state()?.displaced.get(&host_key(location)).and_then(|displaced| {
            displaced
                .iter()
                .find(|known| &known.location == location)
                .map(|known| known.label.clone())
        }))
    }

    fn host_session(
        &self,
        location: &RemoteRecentLocation,
    ) -> std::result::Result<Option<Arc<dyn RemoteSession>>, RemoteConnectError> {
        let host = host_key(location);
        Ok(self
            .state()?
            .sessions
            .iter()
            .find(|(known, _)| host_key(known) == host)
            .map(|(_, live)| Arc::clone(&live.session)))
    }

    async fn attach_repository(
        &self,
        location: RemoteRecentLocation,
        host: &Arc<dyn RemoteSession>,
        label: ProtocolText,
        path: String,
    ) -> std::result::Result<String, RemoteConnectError> {
        let endpoint = host.add_repository(label, path).await?;
        self.admit(location, &endpoint, host)?;
        Ok(endpoint)
    }

    async fn adopt(
        &self,
        location: RemoteRecentLocation,
        session: Arc<dyn RemoteSession>,
        intent: RemoteConnectIntent,
    ) -> std::result::Result<String, RemoteConnectError> {
        let Some(endpoint) = session.endpoints()?.into_iter().next() else {
            return Err(shutdown_after(session, RemoteConnectError::InvalidCatalog).await);
        };
        match self.admit(location.clone(), &endpoint, &session) {
            Ok(()) => {
                self.register_intent(&session, intent)?;
                Ok(endpoint)
            }
            Err(error) => Err(shutdown_after(session, error).await),
        }
    }

    fn register_intent(
        &self,
        session: &Arc<dyn RemoteSession>,
        intent: RemoteConnectIntent,
    ) -> std::result::Result<(), RemoteConnectError> {
        if let Some(catalog) = session.catalog()? {
            self.intents
                .lock()
                .map_err(|_| RemoteConnectError::SupervisorStopped)?
                .insert(catalog_key(&catalog), intent);
        }
        Ok(())
    }

    pub fn supervise(self: &Arc<Self>, runtime: &tokio::runtime::Handle) -> ReconnectSupervision {
        ReconnectSupervision::start(
            runtime,
            self.events.clone(),
            Arc::clone(&self.intents),
            Arc::clone(self) as Arc<dyn ReconnectTarget>,
        )
    }

    async fn reconnect_session(
        &self,
        event: &RemoteRepositoryEvent,
        intent: RemoteConnectIntent,
    ) -> std::result::Result<RemoteConnectionCatalog, RemoteConnectError> {
        let location = RemoteRecentLocation::new(
            intent.host(),
            intent.user(),
            intent.port(),
            intent.repository().path(),
        );
        let host_lock = self.host_lock(&location)?;
        let _host = host_lock.lock().await;
        if let Some(closed) = self.session(event.endpoint())? {
            self.discard_session(&closed, &location).await?;
        }
        match self.host_session(&location)? {
            Some(live) if !live.ended() => {
                return self.restore_displaced(event, &live, &location).await;
            }
            Some(ended) => self.discard_session(&ended, &location).await?,
            None => {}
        }
        let session = match self.connector.connect(intent.clone()).await {
            Ok(session) => session,
            Err(error) => {
                self.record_reachability(location, &error)?;
                return Err(error);
            }
        };
        if session.catalog()?.is_none() {
            return Err(shutdown_after(session, RemoteConnectError::InvalidCatalog).await);
        }
        self.adopt(location.clone(), Arc::clone(&session), intent).await?;
        self.restore_displaced(event, &session, &location).await
    }

    async fn restore_displaced(
        &self,
        event: &RemoteRepositoryEvent,
        host: &Arc<dyn RemoteSession>,
        location: &RemoteRecentLocation,
    ) -> std::result::Result<RemoteConnectionCatalog, RemoteConnectError> {
        let waiting: Vec<(RemoteRecentLocation, ProtocolText)> = self
            .state()?
            .displaced
            .get(&host_key(location))
            .into_iter()
            .flatten()
            .map(|known| (known.location.clone(), known.label.clone()))
            .collect();
        let mut failure = None;
        for (lost, label) in waiting {
            let path = lost.remote_path.clone();
            if let Err(error) = self.attach_repository(lost, host, label, path).await {
                failure.get_or_insert(error);
            }
        }
        let catalog = host.catalog()?.ok_or(RemoteConnectError::InvalidCatalog)?;
        let Some(failure) = failure else { return Ok(catalog) };
        self.events.publish(&event.clone().reconnected(catalog))?;
        Err(failure)
    }

    fn evict_session(&self, session: &Arc<dyn RemoteSession>) -> Result<bool> {
        let mut state = self.state()?;
        let evicted: Vec<(RemoteRecentLocation, String)> = state
            .sessions
            .iter()
            .filter(|(_, live)| Arc::ptr_eq(&live.session, session))
            .map(|(location, live)| (location.clone(), live.endpoint.clone()))
            .collect();
        if evicted.is_empty() {
            return Ok(false);
        }
        let mut displaced = Vec::new();
        if let Some(catalog) = session.catalog()? {
            for (location, endpoint) in &evicted {
                let binding = catalog
                    .repositories()
                    .iter()
                    .find(|binding| binding.endpoint() == endpoint)
                    .ok_or(Error::RemoteSessionUnavailable)?;
                displaced.push(DisplacedRepository {
                    location: location.clone(),
                    label: binding.label().clone(),
                });
            }
        }
        for (location, _) in evicted {
            state.sessions.remove(&location);
            state.unreachable.insert(location);
        }
        for repository in displaced {
            state.displaced.entry(host_key(&repository.location)).or_default().push(repository);
        }
        Ok(true)
    }

    async fn open_endpoint(&self, endpoint: String) -> Result<()> {
        let session = self.session(&endpoint)?.ok_or(Error::RemoteSessionUnavailable)?;
        let probe = RepositoryOperation::Read(ReadOperation::ChangeToken {});
        match session.request(endpoint.clone(), probe).await.and_then(settle_response) {
            Ok(_) => Ok(()),
            Err(Error::RemotePeerClosed) => {
                let primary = closed_peer_failure(session.closed_peer_report().await);
                if self.evict_session(&session)? {
                    match session.shutdown().await {
                        Ok(()) => Err(primary),
                        Err(cleanup) => {
                            Err(primary.with_cleanup(crate::live_jobs::connection_failure(cleanup)))
                        }
                    }
                } else {
                    Err(primary)
                }
            }
            Err(error) => Err(error),
        }
    }
}

fn closed_peer_failure(report: std::result::Result<Option<String>, RemoteConnectError>) -> Error {
    match report {
        Ok(Some(message)) => Error::RemoteCall {
            code: Error::RemotePeerClosed.code(),
            class: Error::RemotePeerClosed.class(),
            message: format!("{}; {DAEMON_DIAGNOSIS_HINT}; {message}", Error::RemotePeerClosed),
        },
        Ok(None) => Error::RemotePeerClosed,
        Err(report_failure) => Error::RemotePeerClosed
            .with_cleanup(crate::live_jobs::connection_failure(report_failure)),
    }
}

fn capacity_reached() -> RemoteConnectError {
    RemoteConnectError::Protocol(Error::Validation { reason: SESSION_CAPACITY_REACHED.to_owned() })
}

impl ReconnectTarget for SessionRemoteReopener {
    fn reconnect<'a>(
        &'a self,
        event: &'a RemoteRepositoryEvent,
        intent: RemoteConnectIntent,
    ) -> SessionFuture<'a, RemoteConnectionCatalog> {
        Box::pin(self.reconnect_session(event, intent))
    }
}

impl RemoteReopener for SessionRemoteReopener {
    fn connect(&self, path: String) -> ConnectFuture<'_> {
        Box::pin(self.connect_path(path))
    }

    fn open(&self, endpoint: String) -> DashboardFuture<'_, ()> {
        Box::pin(self.open_endpoint(endpoint))
    }

    fn read(
        &self,
        endpoint: String,
        operation: ReadOperation,
        lane: JobLane,
    ) -> DashboardFuture<'_, ReadResult> {
        Box::pin(async move {
            let session = self.session(&endpoint)?.ok_or(Error::RemoteSessionUnavailable)?;
            let request = read_request(&operation, lane)?;
            let result = session.request(endpoint, request).await.and_then(settle_response)?;
            settle_read(result, &operation)
        })
    }

    fn index_progress(
        &self,
        endpoint: String,
        seen: Option<u64>,
    ) -> DashboardFuture<'_, Option<u64>> {
        Box::pin(async move {
            let session = self.session(&endpoint)?.ok_or(Error::RemoteSessionUnavailable)?;
            let request = RepositoryOperation::IndexProgress { seen };
            match session.request(endpoint, request).await.and_then(settle_response)? {
                RepositoryResult::IndexProgress { generation } => Ok(generation),
                _ => Err(Error::RemoteTransport { reason: INDEX_RESULT_MISMATCH }),
            }
        })
    }

    fn mutate(
        &self,
        endpoint: String,
        operation: MutationOperation,
    ) -> DashboardFuture<'_, MutationResult> {
        Box::pin(async move {
            let request = mutation_request(&operation)?;
            let session = self.session(&endpoint)?.ok_or(Error::RemoteSessionUnavailable)?;
            let result = session.request(endpoint, request).await.and_then(settle_response)?;
            settle_mutation(result, &operation)
        })
    }

    fn transport(
        &self,
        endpoint: String,
        operation: TransportOperation,
        job: Option<JobId>,
    ) -> DashboardFuture<'_, TransportResult> {
        let request = transport_request(&operation, job.as_ref());
        let registered = job.map(|job| self.register_transport(job)).transpose();
        Box::pin(async move {
            let request = request?;
            let registered = registered?;
            let session = self.session(&endpoint)?.ok_or(Error::RemoteSessionUnavailable)?;
            let response = match registered {
                Some(cancellation) => {
                    session
                        .request_cancellable(endpoint, request, Cancellation::clone(&cancellation))
                        .await
                }
                None => session.request(endpoint, request).await,
            };
            settle_transport(response.and_then(settle_response)?, &operation)
        })
    }

    fn cancel_transport(&self, job: &JobId) -> Result<bool> {
        match self.transport_jobs()?.get(job).and_then(Weak::upgrade) {
            Some(cancellation) => {
                cancellation.request();
                Ok(true)
            }
            None => Ok(false),
        }
    }
}
