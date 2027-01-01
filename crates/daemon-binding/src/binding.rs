use agents::microvm::session::MicroVmWorkerBackend;
use agents::{
    ContainedWorkerBackend, GuestTask, LeaseError, LeaseService, OwnedContainedWorker,
    WorkerAdmission, WorkerOutputReceiver, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile, WorkerStartChecks, WorkerTiming,
    start_owned_contained_worker_with_start_check,
};
use gitvane_core::conflict_agent::{self, PausedNodeTarget};
use shared_errors::{MicroVmRefusal, MicroVmStage, WorkerError, WorkerResult};
use shared_types::flow::{FlowExecution, FlowNode};
use shared_types::remote_leases::{
    LeaseControlOperation, LeaseControlResult, RemoteLeaseId, RemoteLeaseList,
};
use shared_types::remote_protocol::{RequestId, RpcMethod, RpcOperation};
use shared_types::remote_workers::{
    MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION, WorkerControlOperation, WorkerControlResult,
    WorkerOutputFrame, WorkerOutputUpdate, WorkerProfile, WorkerProfileId, WorkerProfileList,
    WorkerTaskId, WorkerTaskInput,
};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::{AgentWorktreeLease, ConfiguredSubtreeRemote};
use workspace_runtime::agent_leases::{
    break_admitted_lease, list_admitted_leases, list_common_leases,
};
use workspace_runtime::agent_run_remote::{self, AgentRunResult, PERSISTENT_AGENT_RUN_HOST};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::build_window::{DueBuildReport, run_all_due_builds};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::flow_service::{FlowService, reconcile_execution};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::live_control::{LiveOperation, LiveResult, wait_engine_commit};
use workspace_runtime::local_check_remote::{LocalCheckOperation, LocalCheckResult};
use workspace_runtime::local_checks::{self, LocalCheckGuest};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::mutations::execute_admitted_guarded_mutation;
use workspace_runtime::repository_lease_admin::{
    RepositoryLeaseHold, RepositoryLeaseState, break_repository_lease, hold_repository_lease,
    inspect_repository_lease, retire_broken_repository_lease,
};
use workspace_runtime::repository_operation::remote_job_id;
pub use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::repository_registry::RegisteredRepository;
use workspace_runtime::transport::{
    SubmoduleSource, TransportAuthority, TransportOperation, execute_admitted_guarded_transport,
};
use workspace_runtime::worker_control::{
    listed_worker, request_worker_stop, worker_owner_present, worker_stop_requested,
};

use watch_binding::DaemonWatchHub;
use workspace_runtime::remote_watch::RemoteWatchOwner;
use workspace_runtime::repository_watch::MAX_SUBSCRIPTIONS;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use gitvane_core::cli_provider::resolve_linked_account;
use gitvane_core::guarded_pull_request::discover_remotes;
use gitvane_core::live_jobs::LiveJobController;
use gitvane_core::pull_request_snapshots::{SnapshotServiceTarget, execute_snapshot_operation};
use gitvane_core::stack_submission_session::{clone_credentials, peer_store_opener};
use providers::transport::SpendCaller;
use providers_remote::{
    Cancellation, CloneProgressReceiver, CloneProgressSink, InvalidationDiscontinuitySource,
    InvalidationReceiver, InvalidationSink, ReadHandler, TerminalReceipt, WorkerFrameReceiver,
    WorkerFrameSink, clone_progress_channel, invalidation_channel, worker_frame_channel,
};
use serde::Serialize;
use shared_errors::{AgentRunError, Error, Result, RunHostUnavailableReason};
use shared_types::endpoint::{FILE_SCHEME, parse_repository_endpoint};
use shared_types::is_relative_address;
use shared_types::remote_catalog::{
    CatalogMethod, GrantedRepository, MAX_GRANTED_REPOSITORIES, RepositoryGrants,
};
use shared_types::remote_events::InvalidationKind;
use shared_types::remote_protocol::{JsonRpcVersion, ProtocolText};
use shared_types::remote_protocol::{
    REMOTE_PROTOCOL_VERSION, RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RpcRequest, ServerWelcome,
};
use shared_types::{JobCancelRequest, JobCancellationReason, JobId};
use store::SqlStore;
use store::engine::RecordVersion;
use tokio::sync::Notify;
use tokio::sync::oneshot;
use tokio::sync::watch;
use workspace_runtime::clone_operation::{
    CloneJobRegistry, CloneOperation, CloneProgressPublisher, CloneResult,
};
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadServices, execute_admitted_read,
    execute_admitted_read_in_lane,
};
use workspace_runtime::repository_registry::RepositoryRegistry;
use workspace_runtime::repository_scope::{RepositoryAdmission, RepositoryScope};

const BUNDLE_HOST_REFUSED: &str =
    "bundle files are read and written only by the invoking local caller, not a host runtime";
const MAX_SESSIONS: usize = MAX_SUBSCRIPTIONS;
const MAX_GRANTS_PER_SESSION: usize = 64;
const MAX_JOBS_PER_SESSION: usize = 32;
const RANDOM_BYTES: usize = 16;
const LOCK_FAILED: &str = "remote session authority is unavailable";
const SESSION_REFUSED: &str = "remote session is not active";
const SETTINGS_STORE_UNAVAILABLE: &str = "repository settings store is unavailable";
const GRANT_REFUSED: &str = "remote repository grant is not active";
const REMOTE_SESSION_STATE: &str = "remote session";
const REMOTE_SESSION_OWNER: &str = "gitvane-daemon";
const LOCAL_SOURCE_REFUSED: &str = "local source has no active repository grant";
const SOURCE_SCHEME_SEPARATOR: &str = "://";
const REPOSITORY_IDENTITY_ENCODING: &str = "remote repository identity is not representable";
const CAPACITY: &str = "remote session authority capacity reached";
const RANDOM_FAILED: &str = "remote authority identifier generation failed";
const DUPLICATE_JOB: &str = "remote request is already executing";
const ENGINE_COMMITS_ABSENT: &str = "engine commit publication is not configured";
const CANCELLED: &str = "remote request was cancelled";
const INDEX_JOIN_FAILED: &str = "remote history index did not stop";
const CONTROL_JOIN_FAILED: &str = "remote control operation did not finish";
const WATCH_FAILED: &str = "remote watcher failed";
const WATCH_NOT_STOPPED: &str = "remote watcher is not stopped";
const WATCH_RESTARTED: &str = "watcher repeatedly requested a restart";
const INDEX_PROGRESS_WAIT: Duration = Duration::from_secs(20);
const WATCH_RETRY_MAX_ATTEMPTS: u32 = 8;
const WATCH_RETRY_INITIAL_BACKOFF: Duration = Duration::from_millis(100);
const WATCH_RETRY_MAX_BACKOFF: Duration = Duration::from_secs(2);
const WATCH_RETRY_HEALTHY_INTERVAL: Duration = Duration::from_secs(30);
const WORKER_CAPACITY: &str = "remote worker capacity reached; launch was not started";
const WORKER_FAILED: &str = "remote worker did not drain cleanly";
const WORKER_SEQUENCE_EXHAUSTED: &str = "remote worker output sequence is exhausted";
const WORKER_AGENT: &str = "remote-worker";
const WORKER_LAUNCH_OPERATION: &str = "remote_worker_launch";
const WORKER_OWNER_PREFIX: &str = "remote";
const SHARED_LEASE_CHECK_INTERVAL: Duration = Duration::from_millis(100);
const CONTAINED_LAUNCH_ACK_WAIT: Duration = Duration::from_secs(45);
const PERSISTENT_CONFLICT_HOST: &str = "persistent conflict agent run host";
const STORE_OPEN_JOIN_FAILED: &str = "state store open did not finish";

const OWNER_SEPARATOR: char = ':';

type SqlStoreOpener = dyn Fn() -> Result<Arc<SqlStore>> + Send + Sync;

struct OnDemandSqlStore {
    open: Arc<SqlStoreOpener>,
    store: tokio::sync::OnceCell<Arc<SqlStore>>,
}

impl OnDemandSqlStore {
    fn new(open: Arc<SqlStoreOpener>) -> Self {
        Self { open, store: tokio::sync::OnceCell::new() }
    }

    async fn get(&self) -> Result<Arc<SqlStore>> {
        let store =
            self.store.get_or_try_init(|| open_retrying_store_busy(Arc::clone(&self.open))).await?;
        Ok(Arc::clone(store))
    }
}

async fn open_retrying_store_busy(open: Arc<SqlStoreOpener>) -> Result<Arc<SqlStore>> {
    let mut attempt = 0_u32;
    loop {
        let opener = Arc::clone(&open);
        let outcome = tokio::task::spawn_blocking(move || (*opener)())
            .await
            .map_err(|_| refusal(STORE_OPEN_JOIN_FAILED))?;
        match outcome {
            Err(Error::StoreBusy { .. }) if attempt < store::STORE_BUSY_RETRIES => {
                attempt = attempt.saturating_add(1);
                tokio::time::sleep(store::store_busy_backoff(attempt)).await;
            }
            outcome => return outcome,
        }
    }
}

pub struct AgentRunHost {
    state: std::sync::RwLock<AgentRunHostState>,
}

enum AgentRunHostState {
    Unavailable(RunHostUnavailableReason),
    DatabaseIncompatible { version_found: u32, version_expected: u32 },
    HeldByOtherVersion { holders: String },
    Ready(Arc<RunServices>, Arc<SqlStore>),
}

impl Default for AgentRunHost {
    fn default() -> Self {
        Self {
            state: std::sync::RwLock::new(AgentRunHostState::Unavailable(
                RunHostUnavailableReason::Starting,
            )),
        }
    }
}

impl AgentRunHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn recover<F, Fut, R>(&self, mut initialize: F, mut report: R) -> Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<(Arc<RunServices>, Arc<SqlStore>)>>,
        R: FnMut(&Error),
    {
        let mut attempts = 0_u32;
        loop {
            match initialize().await {
                Ok((services, store)) => return self.ready(services, store),
                Err(error) => {
                    self.unavailable(&error)?;
                    report(&error);
                }
            }
            attempts = attempts.saturating_add(1);
            tokio::time::sleep(store::store_busy_backoff(attempts)).await;
        }
    }

    pub fn unavailable(&self, error: &Error) -> Result<()> {
        let unavailable = match error {
            Error::PeerDatabaseNewer { version_found, version_expected } => {
                AgentRunHostState::DatabaseIncompatible {
                    version_found: *version_found,
                    version_expected: *version_expected,
                }
            }
            Error::StoreBusy { .. } => {
                AgentRunHostState::Unavailable(RunHostUnavailableReason::StoreBusy)
            }
            Error::StoreHeldByOtherVersion { holders } => {
                AgentRunHostState::HeldByOtherVersion { holders: holders.clone() }
            }
            _ => AgentRunHostState::Unavailable(RunHostUnavailableReason::InitializationFailed),
        };
        let mut state = self.state.write().map_err(|_| Error::AgentRunHostUnavailable {
            reason: RunHostUnavailableReason::InitializationFailed,
        })?;
        *state = unavailable;
        Ok(())
    }

    pub fn ready(&self, services: Arc<RunServices>, store: Arc<SqlStore>) -> Result<()> {
        let mut state = self.state.write().map_err(|_| Error::AgentRunHostUnavailable {
            reason: RunHostUnavailableReason::InitializationFailed,
        })?;
        *state = AgentRunHostState::Ready(services, store);
        Ok(())
    }

    pub fn current(&self) -> Result<(Arc<RunServices>, Arc<SqlStore>)> {
        let state = self.state.read().map_err(|_| Error::AgentRunHostUnavailable {
            reason: RunHostUnavailableReason::InitializationFailed,
        })?;
        match &*state {
            AgentRunHostState::Unavailable(reason) => {
                Err(Error::AgentRunHostUnavailable { reason: *reason })
            }
            AgentRunHostState::DatabaseIncompatible { version_found, version_expected } => {
                Err(Error::PeerDatabaseNewer {
                    version_found: *version_found,
                    version_expected: *version_expected,
                })
            }
            AgentRunHostState::HeldByOtherVersion { holders } => {
                Err(Error::StoreHeldByOtherVersion { holders: holders.clone() })
            }
            AgentRunHostState::Ready(services, store) => {
                Ok((Arc::clone(services), Arc::clone(store)))
            }
        }
    }
}

fn history_owner(
    session: &RemoteSessionId,
    incarnation: &RemoteIncarnationId,
    grant: &RemoteGrantId,
) -> Result<HistoryOwner> {
    HistoryOwner::new(format!("{}{}", session_owner_scope(session, incarnation), grant.as_str()))
}

fn session_owner_scope(session: &RemoteSessionId, incarnation: &RemoteIncarnationId) -> String {
    format!("{}{OWNER_SEPARATOR}{}{OWNER_SEPARATOR}", session.as_str(), incarnation.as_str())
}

struct Grant {
    admission: Arc<RepositoryAdmission>,
    repository_path: String,
    active: AtomicBool,
    operations: AtomicUsize,
    operations_drained: Notify,
    revoked: Cancellation,
    withdrawn: Cancellation,
    label: Option<ProtocolText>,
}

fn require_flow_grant(execution: &FlowExecution, grant: &Grant) -> Result<()> {
    if execution.package.repository_path == grant.repository_path {
        Ok(())
    } else {
        Err(Error::RepositoryNotInSession { path: None })
    }
}

struct GrantOperation {
    grant: Arc<Grant>,
}

impl GrantOperation {
    fn begin(grant: Arc<Grant>) -> Result<Self> {
        grant.operations.fetch_add(1, Ordering::SeqCst);
        let operation = Self { grant };
        operation.checkpoint()?;
        Ok(operation)
    }

    fn checkpoint(&self) -> Result<()> {
        if self.grant.active.load(Ordering::SeqCst) { Ok(()) } else { Err(grant_unavailable()) }
    }
}

impl Drop for GrantOperation {
    fn drop(&mut self) {
        self.grant.operations.fetch_sub(1, Ordering::SeqCst);
        self.grant.operations_drained.notify_waiters();
    }
}

struct DaemonFlowRunner {
    inner: Arc<dyn FlowNodeRunner>,
    lifecycle: Arc<Lifecycle>,
    operation: GrantOperation,
    _running: Arc<()>,
}

impl FlowNodeRunner for DaemonFlowRunner {
    fn admit_repository(&self, repository_path: &str) -> Result<()> {
        if self.cancel_requested() {
            return Err(grant_unavailable());
        }
        self.inner.admit_repository(repository_path)
    }

    fn admit_agents(&self, execution: &FlowExecution) -> Result<()> {
        self.inner.admit_agents(execution)
    }

    fn cancel_requested(&self) -> bool {
        self.lifecycle.closed.load(Ordering::Acquire) || self.operation.grant.withdrawn.requested()
    }

    fn revoked<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(self.operation.grant.withdrawn.cancelled())
    }

    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            self.admit_repository(&execution.package.repository_path)?;
            self.inner.execute(node, execution, progress).await
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.admit_repository(&execution.package.repository_path)?;
            self.inner.integrate(execution, progress).await
        })
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.inner.cleanup_stopped(execution)
    }
}

impl Grant {
    fn shared(
        admission: Arc<RepositoryAdmission>,
        repository_path: String,
        label: Option<ProtocolText>,
    ) -> Arc<Self> {
        Arc::new(Self {
            admission,
            repository_path,
            active: AtomicBool::new(true),
            operations: AtomicUsize::new(0),
            operations_drained: Notify::new(),
            revoked: Cancellation::default(),
            withdrawn: Cancellation::default(),
            label,
        })
    }

    async fn drain(&self) {
        loop {
            let notified = self.operations_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.operations.load(Ordering::SeqCst) == 0 {
                return;
            }
            notified.await;
        }
    }
}
struct Session {
    id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    host_grant: RemoteGrantId,
    namespace: String,
    active: AtomicBool,
    closed: Cancellation,
    invalidations: InvalidationSink,
    invalidation_receiver: Mutex<Option<InvalidationReceiver>>,
    grants: Mutex<BTreeMap<RemoteGrantId, Arc<Grant>>>,
    jobs: Mutex<BTreeMap<String, Cancellation>>,
    clone_jobs: Arc<CloneJobRegistry>,
    clone_progress: CloneProgressSink,
    clone_progress_receiver: Mutex<Option<CloneProgressReceiver>>,
    worker_output: WorkerFrameSink,
    worker_output_receiver: Mutex<Option<WorkerFrameReceiver>>,
    workers: Mutex<WorkerSlots>,
    cleanup_failed: Arc<AtomicBool>,
}

struct WorkerEntry {
    grant: RemoteGrantId,
    abort: Arc<LaunchAbort>,
    teardown: Arc<WorkerTeardown>,
}

struct PendingWorkerEntry {
    grant: RemoteGrantId,
    abort: Arc<LaunchAbort>,
}

#[derive(Default)]
struct WorkerSlots {
    active: BTreeMap<RequestId, WorkerEntry>,
    pending: BTreeMap<RequestId, PendingWorkerEntry>,
}

struct WorkerReservation {
    session: Arc<Session>,
    key: RequestId,
}

impl Drop for WorkerReservation {
    fn drop(&mut self) {
        match cleanup_lock(&self.session.workers) {
            Ok(mut workers) => {
                workers.pending.remove(&self.key);
            }
            Err(_) => self.session.cleanup_failed.store(true, Ordering::Release),
        }
    }
}

struct WorkerTeardown {
    result: Mutex<Option<Result<()>>>,
    notified: Notify,
}

#[derive(Default)]
struct WorkerRepositoryLeaseState {
    held: BTreeMap<PathBuf, Weak<RepositoryLeaseHold>>,
    busy: BTreeSet<PathBuf>,
}

#[derive(Default)]
struct WorkerRepositoryLeases {
    state: Mutex<WorkerRepositoryLeaseState>,
    ready: Condvar,
}

impl WorkerRepositoryLeases {
    fn with_claim<T>(&self, common: &Path, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut state = lock(&self.state)?;
        while state.busy.contains(common) {
            state = self.ready.wait(state).map_err(|_| refusal(LOCK_FAILED))?;
        }
        state.busy.insert(common.to_path_buf());
        drop(state);
        let result = operation();
        let mut state = lock(&self.state)?;
        state.busy.remove(common);
        self.ready.notify_all();
        result
    }
}

impl WorkerTeardown {
    async fn wait(&self) -> Result<()> {
        loop {
            let notified = self.notified.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(result) = cleanup_lock(&self.result)?.as_ref() {
                return result.clone();
            }
            notified.await;
        }
    }

    fn complete(&self, result: Result<()>) -> Result<()> {
        *cleanup_lock(&self.result)? = Some(result);
        self.notified.notify_waiters();
        Ok(())
    }
}

pub struct WorkerHost {
    profiles: WorkerProfileList,
    processes: BTreeMap<WorkerProfileId, Arc<WorkerProcessProfile>>,
    limits: WorkerProcessLimits,
    ttl: Duration,
    heartbeat: Duration,
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
}
impl WorkerHost {
    pub fn new(
        profiles: Vec<(WorkerProfile, WorkerProcessProfile)>,
        limits: WorkerProcessLimits,
        ttl: Duration,
        heartbeat: Duration,
    ) -> Result<Self> {
        let mut processes = BTreeMap::new();
        let mut listed = Vec::with_capacity(profiles.len());
        for (profile, process) in profiles {
            processes.insert(profile.profile_id.clone(), Arc::new(process));
            listed.push(profile);
        }
        let profiles = WorkerProfileList::try_from(listed)?;
        let backend = Some(Arc::new(MicroVmWorkerBackend::unavailable(missing_worker_vm()))
            as Arc<dyn ContainedWorkerBackend>);
        Ok(Self { profiles, processes, limits, ttl, heartbeat, backend })
    }

    pub fn with_contained_backend(mut self, backend: Arc<dyn ContainedWorkerBackend>) -> Self {
        self.backend = Some(backend);
        self
    }

    fn configured_profiles(&self) -> Result<WorkerProfileList> {
        Ok(self.profiles.clone())
    }
}

struct LaunchAuthority {
    bound: BoundRepository,
    session_id: RemoteSessionId,
    grant_id: RemoteGrantId,
    key: RequestId,
    stop: RequestStop,
    abort: Arc<LaunchAbort>,
}

#[derive(Default)]
struct LaunchAbort {
    cancelled: Cancellation,
    state: Mutex<LaunchAbortState>,
    ready: Condvar,
}

struct LaunchAbortState {
    phase: LaunchPhase,
    activation: Option<oneshot::Sender<()>>,
}

enum LaunchPhase {
    Pending,
    Started(Arc<OwnedContainedWorker>),
    Cancelled(Option<Arc<OwnedContainedWorker>>),
}

impl Default for LaunchAbortState {
    fn default() -> Self {
        Self { phase: LaunchPhase::Pending, activation: None }
    }
}

impl LaunchAbort {
    fn checkpoint(&self, stop: &RequestStop) -> Result<()> {
        if matches!(&lock(&self.state)?.phase, LaunchPhase::Cancelled(_)) {
            return Err(stop.cancelled());
        }
        stop.checkpoint()
    }

    fn worker_start(&self) -> WorkerResult<()> {
        let mut state = lock(&self.state).map_err(WorkerError::Operation)?;
        loop {
            match &state.phase {
                LaunchPhase::Pending => {
                    state = self
                        .ready
                        .wait(state)
                        .map_err(|_| WorkerError::Operation(refusal(LOCK_FAILED)))?;
                }
                LaunchPhase::Started(_) => return Ok(()),
                LaunchPhase::Cancelled(_) => return Err(WorkerError::Cancelled),
            }
        }
    }

    fn start(
        self: &Arc<Self>,
        stop: &RequestStop,
        bound: &BoundRepository,
        start: impl FnOnce(
            &dyn Fn() -> WorkerResult<()>,
            Arc<dyn Fn() -> WorkerResult<()> + Send + Sync>,
        ) -> WorkerResult<(OwnedContainedWorker, WorkerOutputReceiver)>,
    ) -> Result<(Arc<OwnedContainedWorker>, WorkerOutputReceiver)> {
        launch_checkpoint(bound, self, stop)?;
        let before_spawn = || {
            launch_checkpoint(bound, self, stop).map_err(|error| match error {
                Error::JobCancelled { .. } => WorkerError::Cancelled,
                other => WorkerError::Operation(other),
            })
        };
        let worker_gate = Arc::clone(self);
        let worker_start: Arc<dyn Fn() -> WorkerResult<()> + Send + Sync> =
            Arc::new(move || worker_gate.worker_start());
        let (process, output) =
            start(&before_spawn, worker_start).map_err(|error| match error {
                WorkerError::Cancelled => stop.cancelled(),
                other => worker_start_error(other, bound),
            })?;
        let process = Arc::new(process);
        {
            let mut state = lock(&self.state)?;
            state.phase = match &state.phase {
                LaunchPhase::Pending => LaunchPhase::Started(Arc::clone(&process)),
                LaunchPhase::Cancelled(_) => {
                    process.cancel();
                    LaunchPhase::Cancelled(Some(Arc::clone(&process)))
                }
                LaunchPhase::Started(_) => return Err(refusal(LOCK_FAILED)),
            };
            self.ready.notify_all();
        }
        if !bound.session.active.load(Ordering::Acquire)
            || !bound.grant.active.load(Ordering::Acquire)
            || stop.cancellation.requested()
        {
            process.cancel();
        }
        Ok((process, output))
    }

    fn register_activation(&self, activation: Option<oneshot::Sender<()>>) -> Result<()> {
        let mut state = lock(&self.state)?;
        if !matches!(&state.phase, LaunchPhase::Cancelled(_)) {
            state.activation = activation;
        }
        Ok(())
    }

    fn activate(&self, delivered: bool) -> Result<()> {
        let mut state = lock(&self.state)?;
        if let Some(activate) = state.activation.take()
            && (!delivered
                || matches!(&state.phase, LaunchPhase::Cancelled(_))
                || activate.send(()).is_err())
        {
            match &state.phase {
                LaunchPhase::Started(process) | LaunchPhase::Cancelled(Some(process)) => {
                    process.cancel();
                }
                LaunchPhase::Pending | LaunchPhase::Cancelled(None) => {}
            }
        }
        Ok(())
    }

    fn cancel(&self) -> Result<()> {
        let mut state = lock(&self.state)?;
        self.cancelled.request();
        let process = match &state.phase {
            LaunchPhase::Started(process) | LaunchPhase::Cancelled(Some(process)) => {
                process.cancel();
                Some(Arc::clone(process))
            }
            LaunchPhase::Pending | LaunchPhase::Cancelled(None) => None,
        };
        state.phase = LaunchPhase::Cancelled(process);
        self.ready.notify_all();
        Ok(())
    }
}

fn launch_checkpoint(
    bound: &BoundRepository,
    abort: &LaunchAbort,
    stop: &RequestStop,
) -> Result<()> {
    if !bound.session.active.load(Ordering::Acquire) {
        return Err(stop.cancelled());
    }
    if !bound.grant.active.load(Ordering::Acquire) {
        return Err(Error::RemoteGrantRevoked);
    }
    abort.checkpoint(stop)
}

struct LaunchAbortGuard {
    abort: Arc<LaunchAbort>,
    armed: bool,
}

impl Drop for LaunchAbortGuard {
    fn drop(&mut self) {
        if self.armed
            && let Err(error) = self.abort.cancel()
        {
            eprintln!("worker launch cancellation failed: {error}");
        }
    }
}

struct RequestStop {
    job: JobId,
    cancellation: Cancellation,
}
impl RequestStop {
    fn checkpoint(&self) -> Result<()> {
        if !self.cancellation.requested() {
            return Ok(());
        }
        Err(self.cancelled())
    }

    fn cancelled(&self) -> Error {
        job_cancelled(&self.job)
    }
}

fn conflict_dispatch_checkpoint(
    session: &Session,
    operation: &GrantOperation,
    stop: &RequestStop,
) -> Result<()> {
    ensure_active(session)?;
    operation.checkpoint()?;
    stop.checkpoint()
}

struct Forwarder {
    bound: BoundRepository,
    grant_id: RemoteGrantId,
    key: RequestId,
    stream: Option<FrameStream>,
    process: Arc<OwnedContainedWorker>,
    leases: Arc<LeaseService>,
    scope: Arc<RepositoryScope>,
    repository_lease: Arc<RepositoryLeaseHold>,
    output: WorkerOutputReceiver,
    activation: oneshot::Receiver<()>,
    cancelled: Cancellation,
    _registration: WorkerRegistration,
    repository_leases: Arc<WorkerRepositoryLeases>,
    teardown: Arc<WorkerTeardown>,
}

struct FrameStream {
    session_id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    grant_id: RemoteGrantId,
    lease: RemoteLeaseId,
    sequence: u64,
}
impl FrameStream {
    fn frame(&self, update: WorkerOutputUpdate) -> Result<WorkerOutputFrame> {
        let sequence =
            self.sequence.checked_add(1).ok_or_else(|| refusal(WORKER_SEQUENCE_EXHAUSTED))?;
        Ok(WorkerOutputFrame::new(
            self.session_id.clone(),
            self.incarnation.clone(),
            self.grant_id.clone(),
            self.lease.clone(),
            RequestId::new(sequence)?,
            update,
        ))
    }
    async fn send(&mut self, sink: &WorkerFrameSink, update: WorkerOutputUpdate) -> Result<()> {
        let frame = self.frame(update)?;
        let sequence = frame.sequence().value();
        sink.send(frame).await?;
        self.sequence = sequence;
        Ok(())
    }
}

struct WorkerRegistration(Arc<Lifecycle>);
impl WorkerRegistration {
    fn new(lifecycle: Arc<Lifecycle>) -> Self {
        lifecycle.workers.fetch_add(1, Ordering::AcqRel);
        Self(lifecycle)
    }
}
impl Drop for WorkerRegistration {
    fn drop(&mut self) {
        self.0.workers.fetch_sub(1, Ordering::AcqRel);
        self.0.workers_drained.notify_waiters();
    }
}

#[derive(Clone)]
struct DaemonCloneProgress(CloneProgressSink);

impl CloneProgressPublisher for DaemonCloneProgress {
    fn publish(
        &self,
        job_id: RemoteCloneJobId,
        update: shared_types::remote_clone::CloneJobUpdate,
    ) -> Result<()> {
        self.0.publish(job_id, update)
    }
}

#[derive(Clone)]
pub struct BoundRepository {
    session: Arc<Session>,
    grant: Arc<Grant>,
}
impl BoundRepository {
    pub fn admission(&self) -> Arc<RepositoryAdmission> {
        Arc::clone(&self.grant.admission)
    }
    pub fn checkpoint(&self) -> Result<()> {
        ensure_active(&self.session)?;
        if !self.grant.active.load(Ordering::Acquire) {
            return Err(grant_unavailable());
        }
        Ok(())
    }
    pub fn invalidations(&self) -> Result<InvalidationSink> {
        self.checkpoint()?;
        Ok(self.session.invalidations.clone())
    }
    pub async fn revoked(&self) {
        tokio::select! { _ = self.session.closed.cancelled() => {}, _ = self.grant.revoked.cancelled() => {} }
    }
}

#[derive(Clone)]
pub struct DaemonReadBinding {
    scope: Arc<RepositoryScope>,
    live_jobs: Arc<LiveJobController>,
    engine_commits: Option<watch::Receiver<RecordVersion>>,
    scheduler: GitScheduler,
    job_owners: Arc<Mutex<HashMap<JobId, JobOwner>>>,
    services: ReadServices,
    leases: Arc<LeaseService>,
    worker_repository_leases: Arc<WorkerRepositoryLeases>,
    sessions: Arc<Mutex<BTreeMap<RemoteSessionId, Arc<Session>>>>,
    lifecycle: Arc<Lifecycle>,
    watches: Option<DaemonWatchHub>,
    repositories: Arc<RepositoryRegistry>,
    workers: Option<Arc<WorkerHost>>,
    transport_credentials: Option<Arc<dyn engine_git::CredentialSource>>,
    agent_run_host: Option<Arc<AgentRunHost>>,
    preview_mapping_store: Option<Arc<OnDemandSqlStore>>,
    data_dir: workspace_runtime::app_data::DataDirectory,
    open_reviews: Arc<workspace_runtime::open_reviews::OpenReviews>,
    lfs_uploads: lfs_uploads::LfsUploads,
}

struct JobOwner {
    admission: RepositoryAdmission,
    active: bool,
}

struct JobOwnerLease {
    owners: Arc<Mutex<HashMap<JobId, JobOwner>>>,
    lifecycle: Arc<Lifecycle>,
    job: JobId,
}

impl Drop for JobOwnerLease {
    fn drop(&mut self) {
        match self.owners.lock() {
            Ok(mut owners) => {
                if let Some(owner) = owners.get_mut(&self.job) {
                    owner.active = false;
                }
            }
            Err(_) => self.lifecycle.cleanup_failed.store(true, Ordering::Release),
        }
    }
}

#[derive(Default)]
struct Lifecycle {
    closed: AtomicBool,
    jobs: AtomicUsize,
    drained: Notify,
    watches: AtomicUsize,
    watches_drained: Notify,
    watch_failed: AtomicBool,
    watch_exhausted: Mutex<BTreeMap<RemoteGrantId, String>>,
    workers: AtomicUsize,
    workers_drained: Notify,
    worker_failed: AtomicBool,
    worker_failure_reason: Mutex<Option<Error>>,
    cleanup_failed: Arc<AtomicBool>,
    flow_runners: Arc<()>,
}

enum WatchOutcome {
    Restart,
    Revoked,
}

async fn run_watch_with_retry<F, Fut>(repository: &BoundRepository, mut watch: F) -> Result<()>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<WatchOutcome>>,
{
    let mut attempts = 0;
    loop {
        if repository.checkpoint().is_err() {
            return Ok(());
        }
        let started = tokio::time::Instant::now();
        let outcome = watch().await;
        if started.elapsed() >= WATCH_RETRY_HEALTHY_INTERVAL {
            attempts = 0;
        }
        if repository.checkpoint().is_err() {
            return outcome.map(|_| ());
        }
        let last_error = match outcome {
            Ok(WatchOutcome::Revoked) => return Ok(()),
            Ok(WatchOutcome::Restart) => None,
            Err(error) => Some(error),
        };
        attempts += 1;
        if attempts >= WATCH_RETRY_MAX_ATTEMPTS {
            let reason = match last_error {
                Some(error) => error.to_string(),
                None => WATCH_RESTARTED.to_owned(),
            };
            return Err(Error::RemoteWatchRetriesExhausted { attempts, reason });
        }
        let multiplier = 1 << (attempts - 1);
        let delay =
            WATCH_RETRY_INITIAL_BACKOFF.saturating_mul(multiplier).min(WATCH_RETRY_MAX_BACKOFF);
        tokio::select! {
            _ = tokio::time::sleep(delay) => {},
            _ = repository.revoked() => return Ok(()),
        }
    }
}

struct WatchRegistration {
    lifecycle: Arc<Lifecycle>,
    completed: bool,
}
impl Drop for WatchRegistration {
    fn drop(&mut self) {
        if !self.completed {
            self.lifecycle.watch_failed.store(true, Ordering::Release);
        }
        self.lifecycle.watches.fetch_sub(1, Ordering::AcqRel);
        self.lifecycle.watches_drained.notify_waiters();
    }
}

struct JobLease {
    lifecycle: Arc<Lifecycle>,
    session: Arc<Session>,
    key: String,
}
impl Drop for JobLease {
    fn drop(&mut self) {
        match cleanup_lock(&self.session.jobs) {
            Ok(mut jobs) => {
                if let Some(cancellation) = jobs.remove(&self.key) {
                    cancellation.request();
                }
            }
            Err(_) => self.lifecycle.cleanup_failed.store(true, Ordering::Release),
        }
        self.lifecycle.jobs.fetch_sub(1, Ordering::AcqRel);
        self.lifecycle.drained.notify_waiters();
    }
}

#[derive(Clone, Serialize)]
struct Admitted {
    canonical: std::path::PathBuf,
    #[serde(skip)]
    admission: Arc<RepositoryAdmission>,
}

fn ensure_clone_destination_outside_grants(
    scope: &RepositoryScope,
    destination: &shared_types::remote_clone::CloneDestination,
) -> Result<()> {
    let canonical_destination =
        workspace_runtime::local_clone::canonicalize_clone_destination(destination)?;
    if scope.list()?.iter().any(|(_, entry)| {
        canonical_destination.starts_with(&entry.canonical)
            || entry.canonical.starts_with(&canonical_destination)
    }) {
        return Err(Error::RemoteClone {
            reason: shared_errors::RemoteCloneRefusal::InvalidDestination,
        });
    }
    Ok(())
}

fn remove_worker_repository_lease(
    repository_leases: &WorkerRepositoryLeases,
    common: &Path,
    repository_lease: &Arc<RepositoryLeaseHold>,
) -> Result<()> {
    repository_leases.with_claim(common, || {
        let mut state = lock(&repository_leases.state)?;
        if Arc::strong_count(repository_lease) == 1
            && state
                .held
                .get(common)
                .and_then(Weak::upgrade)
                .is_some_and(|existing| Arc::ptr_eq(&existing, repository_lease))
        {
            state.held.remove(common);
        }
        Ok(())
    })
}

fn worker_repository_lease(
    view: &workspace_runtime::repository_lease_admin::RepositoryLeaseView,
) -> bool {
    view.state == RepositoryLeaseState::Active
        && view.owner.starts_with(&format!("{WORKER_OWNER_PREFIX}{OWNER_SEPARATOR}"))
}

fn fence_worker_if_lease_revoked(
    scope: &Arc<RepositoryScope>,
    bound: &BoundRepository,
    repository_lease: &RepositoryLeaseHold,
    leases: &LeaseService,
    process: &OwnedContainedWorker,
) -> Result<bool> {
    let inspection: Result<bool> = (|| {
        let current = inspect_repository_lease(Arc::clone(scope), bound.admission())?;
        let shared_active = current.is_some_and(|view| {
            view.lease_id == repository_lease.view().lease_id
                && view.state == RepositoryLeaseState::Active
        });
        let stop_requested = worker_stop_requested(&bound.admission(), &process.id().to_hex())?;
        Ok(shared_active && !stop_requested)
    })();
    if !matches!(inspection, Ok(true)) {
        if let Err(error) = leases.break_lease(process.id()) {
            eprintln!("remote worker lease fence: {error}");
        }
        process.cancel();
    }
    inspection
}

async fn forward(forwarder: Forwarder, lifecycle: Arc<Lifecycle>) {
    let Forwarder {
        bound,
        grant_id,
        key,
        mut stream,
        process,
        leases,
        scope,
        repository_lease,
        mut output,
        activation,
        cancelled,
        _registration,
        repository_leases,
        teardown,
    } = forwarder;
    let sink = bound.session.worker_output.clone();
    let activated = tokio::select! {
        biased;
        result = activation => result.is_ok(),
        _ = cancelled.cancelled() => false,
    };
    if !activated {
        process.cancel();
        stream = None;
    }
    let mut cancellation_observed = !activated;
    let mut terminal = None;
    let mut fence_error = None;
    let mut lease_check = tokio::time::interval(SHARED_LEASE_CHECK_INTERVAL);
    loop {
        let update = tokio::select! {
            biased;
            _ = cancelled.cancelled(), if !cancellation_observed => {
                cancellation_observed = true;
                process.cancel();
                continue;
            }
            _ = lease_check.tick() => {
                if let Err(error) = fence_worker_if_lease_revoked(&scope, &bound, &repository_lease, &leases, &process)
                    && fence_error.is_none()
                {
                    fence_error = Some(error);
                }
                continue;
            }
            update = output.recv() => update,
        };
        let Some(update) = update else { break };
        if update.is_terminal() {
            terminal = Some(update);
            continue;
        }
        if bound.checkpoint().is_err() {
            process.cancel();
            continue;
        }
        let Some(active) = stream.as_mut() else { continue };
        let sent = {
            let sending = active.send(&sink, update);
            tokio::pin!(sending);
            loop {
                tokio::select! {
                    biased;
                    _ = cancelled.cancelled(), if !cancellation_observed => {
                        cancellation_observed = true;
                        process.cancel();
                        break Ok(());
                    }
                    _ = bound.revoked() => {
                        process.cancel();
                        break Ok(());
                    }
                    _ = lease_check.tick() => {
                        match fence_worker_if_lease_revoked(&scope, &bound, &repository_lease, &leases, &process) {
                            Ok(true) => {},
                            Ok(false) => break Ok(()),
                            Err(error) => {
                                if fence_error.is_none() {
                                    fence_error = Some(error);
                                }
                                break Ok(());
                            }
                        }
                    }
                    result = &mut sending => break result,
                }
            }
        };
        if sent.is_err() {
            process.cancel();
            stream = None;
            eprintln!(
                "remote invalidation discontinuity source={} grant={}",
                InvalidationDiscontinuitySource::WorkerStreamFailure,
                grant_id.as_str()
            );
            if bound.session.invalidations.discontinue().is_err() {
                lifecycle.cleanup_failed.store(true, Ordering::Release);
            }
        }
    }
    let waited = process.wait().await.outcome;
    let missing_terminal = terminal.is_none();
    if missing_terminal {
        let outcome = match &waited {
            Err(error) if agents::cancellation_refusal(&error.error) => {
                shared_types::remote_workers::WorkerOutcome::Fenced {}
            }
            _ => shared_types::remote_workers::WorkerOutcome::LaunchFailed {},
        };
        terminal = Some(WorkerOutputUpdate::Finished { outcome });
    }
    let released = finish_worker_repository_lease(
        &repository_leases,
        repository_lease,
        &leases,
        &scope,
        &bound,
    );
    let missing_terminal_failed = missing_terminal
        && !matches!(&waited, Err(error) if agents::cancellation_refusal(&error.error));
    let completion_failed = worker_completion_failed(terminal.as_ref(), &waited);
    let release_failed = repository_lease_release_failed(&released);
    let failed =
        fence_error.is_some() || missing_terminal_failed || completion_failed || release_failed;
    if let Some(error) = &fence_error {
        eprintln!("remote worker lease inspection: {error}");
        match cleanup_lock(&lifecycle.worker_failure_reason) {
            Ok(mut reason) => {
                if reason.is_none() {
                    *reason = Some(error.clone());
                }
            }
            Err(_) => lifecycle.cleanup_failed.store(true, Ordering::Release),
        }
    }
    if let Err(error) = &waited {
        eprintln!("remote worker completion: {error}");
    }
    if let Err(error) = &released {
        eprintln!("remote worker repository lease completion: {error}");
    }
    if failed {
        lifecycle.worker_failed.store(true, Ordering::Release);
    }
    let teardown_result = if let Some(error) = fence_error {
        Err(error)
    } else if completion_failed {
        match waited {
            Err(error) if !agents::cancellation_refusal(&error.error) => {
                Err(worker_error(*error.error))
            }
            _ => Err(refusal(WORKER_FAILED)),
        }
    } else if release_failed {
        released
    } else if missing_terminal_failed {
        Err(refusal(WORKER_FAILED))
    } else {
        Ok(())
    };
    if teardown.complete(teardown_result).is_err() {
        lifecycle.cleanup_failed.store(true, Ordering::Release);
    }
    let receipt = slot_release(Arc::clone(&bound.session), key, grant_id);
    match (stream.as_mut(), terminal) {
        (Some(active), Some(update)) => match active.frame(update) {
            Ok(frame) => sink.send_terminal(frame, receipt).await,
            Err(_) => receipt.complete(false),
        },
        (None, _) => receipt.complete(true),
        _ => receipt.complete(false),
    }
}

fn finish_worker_repository_lease(
    repository_leases: &WorkerRepositoryLeases,
    repository_lease: Arc<RepositoryLeaseHold>,
    leases: &LeaseService,
    scope: &Arc<RepositoryScope>,
    bound: &BoundRepository,
) -> Result<()> {
    repository_leases.with_claim(bound.grant.admission.common(), || {
        if Arc::strong_count(&repository_lease) != 1 {
            drop(repository_lease);
            return Ok(());
        }
        lock(&repository_leases.state)?.held.remove(bound.grant.admission.common());
        let admission = bound.admission();
        let completion = (|| -> Result<bool> {
            let snapshot =
                leases.snapshot().map_err(|error| worker_error(WorkerError::Lease(error)))?;
            if snapshot.iter().any(|entry| entry.common.as_path() == admission.common()) {
                break_repository_lease(
                    Arc::clone(scope),
                    Arc::clone(&admission),
                    &repository_lease.view().lease_id,
                )?;
                return Err(Error::RepositoryLeaseStateUnavailable);
            }
            let broken = inspect_repository_lease(Arc::clone(scope), Arc::clone(&admission))?
                .is_some_and(|view| {
                    view.lease_id == repository_lease.view().lease_id
                        && view.state == RepositoryLeaseState::Broken
                });
            if broken {
                retire_broken_repository_lease(
                    Arc::clone(scope),
                    admission,
                    &repository_lease.view().lease_id,
                )?;
            }
            Ok(broken)
        })();
        match completion {
            Ok(true) => {
                drop(repository_lease);
                Ok(())
            }
            Ok(false) => {
                let hold = Arc::try_unwrap(repository_lease).map_err(|_| refusal(WORKER_FAILED))?;
                hold.release()
            }
            Err(error) => {
                std::mem::forget(repository_lease);
                Err(error)
            }
        }
    })
}

fn worker_completion_failed(
    terminal: Option<&WorkerOutputUpdate>,
    waited: &std::result::Result<
        shared_types::remote_workers::WorkerOutcome,
        shared_errors::WorkerProcessWaitError<shared_types::remote_workers::WorkerOutcome>,
    >,
) -> bool {
    if terminal.is_none() {
        return true;
    }
    match waited {
        Ok(_) => false,
        Err(error) if error.outcome.is_some() && advisory_release_failure(&error.error) => false,
        Err(error) => !agents::cancellation_refusal(&error.error),
    }
}

fn repository_lease_release_failed(released: &Result<()>) -> bool {
    !matches!(released, Ok(()) | Err(Error::RepositoryLeaseFenced { .. }))
}

fn advisory_release_failure(error: &WorkerError) -> bool {
    matches!(error, WorkerError::Operation(shared_errors::Error::Repo { operation, .. })
        if *operation == shared_errors::AGENT_LEASE_ADVISORY_OPERATION)
}

fn slot_release(session: Arc<Session>, key: RequestId, grant: RemoteGrantId) -> TerminalReceipt {
    TerminalReceipt::new(move |written| {
        match cleanup_lock(&session.workers) {
            Ok(mut workers) => {
                workers.active.remove(&key);
            }
            Err(_) => session.cleanup_failed.store(true, Ordering::Release),
        }
        if !written {
            eprintln!(
                "remote invalidation discontinuity source={} grant={}",
                InvalidationDiscontinuitySource::WorkerStreamFailure,
                grant.as_str()
            );
            if session.invalidations.discontinue().is_err() {
                session.cleanup_failed.store(true, Ordering::Release);
            }
        }
    })
}

fn cancel_workers(
    session: &Session,
    grant: Option<&RemoteGrantId>,
    deactivate: Option<&Grant>,
) -> Result<Vec<Arc<WorkerTeardown>>> {
    if let Some(deactivate) = deactivate {
        deactivate.active.store(false, Ordering::SeqCst);
        deactivate.revoked.request();
    }
    let workers = cleanup_lock(&session.workers)?;
    let pending: Vec<_> = workers
        .pending
        .values()
        .filter(|entry| grant.is_none_or(|grant| &entry.grant == grant))
        .map(|entry| Arc::clone(&entry.abort))
        .collect();
    let active: Vec<_> = workers
        .active
        .values()
        .filter(|entry| grant.is_none_or(|grant| &entry.grant == grant))
        .map(|entry| (Arc::clone(&entry.abort), Arc::clone(&entry.teardown)))
        .collect();
    let mut cancellation_error = None;
    for abort in pending {
        if let Err(error) = abort.cancel()
            && cancellation_error.is_none()
        {
            cancellation_error = Some(error);
        }
    }
    let mut teardown = Vec::with_capacity(active.len());
    for (abort, completion) in active {
        if let Err(error) = abort.cancel()
            && cancellation_error.is_none()
        {
            cancellation_error = Some(error);
        }
        teardown.push(completion);
    }
    drop(workers);
    if let Some(error) = cancellation_error {
        return Err(error);
    }
    Ok(teardown)
}

fn worker_owner(session: &Session, grant: &RemoteGrantId) -> String {
    format!(
        "{WORKER_OWNER_PREFIX}{OWNER_SEPARATOR}{}{OWNER_SEPARATOR}{}",
        session.namespace,
        grant.as_str()
    )
}

fn worker_error(error: WorkerError) -> Error {
    if let Some(repository_error) = error.repository_unavailable() {
        return repository_error;
    }
    match error {
        WorkerError::Lease(LeaseError::OccupiedByAgent { worktree, owner, task_id }) => {
            Error::WorktreeOccupiedByAgent {
                worktree_path: worktree.display().to_string(),
                owner,
                task_id,
            }
        }
        WorkerError::Operation(error) => error,
        WorkerError::AdvisoryLockTimedOut => Error::AgentLeaseAdvisoryBusy,
        error @ (WorkerError::StoppingFailed { .. } | WorkerError::ReleaseFailed { .. })
            if contains_only_advisory_lock_timeouts(&error) =>
        {
            Error::AgentLeaseAdvisoryBusy
        }
        WorkerError::StoppingFailed { cause, completion }
            if agents::cancellation_refusal(&cause)
                && !contains_advisory_lock_timeout(&completion) =>
        {
            worker_error(*completion)
        }
        other => Error::Agent {
            agent: WORKER_AGENT.to_owned(),
            operation: WORKER_LAUNCH_OPERATION,
            detail: other.to_string(),
        },
    }
}

fn worker_start_error(error: WorkerError, bound: &BoundRepository) -> Error {
    let admission = bound.admission();
    let path = admission.local();
    if path.to_str().is_some_and(|text| {
        engine_git::repository_metadata(text)
            .err()
            .is_some_and(|cause| shared_errors::is_repository_unavailable_code(cause.code()))
    }) {
        Error::RepositoryPathUnavailable { path: path.to_path_buf() }
    } else {
        worker_error(error)
    }
}

fn contains_advisory_lock_timeout(error: &WorkerError) -> bool {
    match error {
        WorkerError::AdvisoryLockTimedOut => true,
        WorkerError::StoppingFailed { cause, completion } => {
            contains_advisory_lock_timeout(cause) || contains_advisory_lock_timeout(completion)
        }
        WorkerError::ReleaseFailed { cause, release } => {
            contains_advisory_lock_timeout(cause) || contains_advisory_lock_timeout(release)
        }
        _ => false,
    }
}

fn contains_only_advisory_lock_timeouts(error: &WorkerError) -> bool {
    match error {
        WorkerError::AdvisoryLockTimedOut => true,
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            contains_only_advisory_lock_timeouts(cause)
                && contains_only_advisory_lock_timeouts(completion)
        }
        _ => false,
    }
}

fn missing_worker_vm() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    }
}

fn guest_profile_unavailable() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

impl DaemonReadBinding {
    pub fn close_session(&self, id: &RemoteSessionId) -> Result<()> {
        let mut sessions = cleanup_lock(&self.sessions)?;
        if let Some(session) = sessions.remove(id) {
            session.active.store(false, Ordering::Release);
            session.closed.request();
            session.invalidations.close()?;
            let owned = session_owner_scope(id, &session.incarnation);
            let mut cleanup_error = None;
            match cleanup_lock(&session.grants) {
                Ok(mut grants) => {
                    for grant in grants.values() {
                        grant.active.store(false, Ordering::Release);
                        grant.revoked.request();
                    }
                    match cleanup_lock(&self.lifecycle.watch_exhausted) {
                        Ok(mut exhausted) => {
                            exhausted.retain(|grant_id, _| !grants.contains_key(grant_id))
                        }
                        Err(error) => cleanup_error = Some(error),
                    }
                    grants.clear();
                }
                Err(error) => cleanup_error = Some(error),
            }
            if let Err(error) = cancel_workers(&session, None, None)
                && cleanup_error.is_none()
            {
                cleanup_error = Some(error);
            }
            match cleanup_lock(&session.worker_output_receiver) {
                Ok(mut receiver) => *receiver = None,
                Err(error) => {
                    if cleanup_error.is_none() {
                        cleanup_error = Some(error);
                    }
                }
            }
            match cleanup_lock(&session.jobs) {
                Ok(jobs) => {
                    for cancellation in jobs.values() {
                        cancellation.request();
                    }
                }
                Err(error) => {
                    if cleanup_error.is_none() {
                        cleanup_error = Some(error);
                    }
                }
            }
            if let Err(error) = session.clone_jobs.cancel_all()
                && cleanup_error.is_none()
            {
                cleanup_error = Some(error);
            }
            self.fence_history_owners(&owned);
            self.lfs_uploads.forget(id);
            if let Some(error) = cleanup_error {
                self.lifecycle.cleanup_failed.store(true, Ordering::Release);
                return Err(error);
            }
        }
        Ok(())
    }

    fn take_receiver<T>(
        &self,
        welcome: &ServerWelcome,
        field: impl FnOnce(&Session) -> &Mutex<Option<T>>,
    ) -> Result<Option<T>> {
        let session = self.session(&welcome.session_id)?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || session.incarnation != welcome.incarnation
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut receiver = lock(field(session.as_ref()))?;
        ensure_active(&session)?;
        Ok(receiver.take())
    }
}

fn job_cancelled(job: &JobId) -> Error {
    Error::JobCancelled {
        query_key: job.query_key.clone(),
        sequence: job.sequence,
        reason: CANCELLED.to_owned(),
        cause: shared_errors::JobCancellationCause::RequestedByUser,
    }
}

fn index_generation(generations: &HashMap<String, u64>) -> Option<u64> {
    Some(generations.values().sum())
}

fn job_id(session: &Session, key: &str) -> JobId {
    remote_job_id(&session.id, key)
}
fn job_lease(
    lifecycle: Arc<Lifecycle>,
    session: Arc<Session>,
    key: String,
    cancellation: Cancellation,
) -> Result<JobLease> {
    {
        let mut jobs = lock(&session.jobs)?;
        ensure_active(&session)?;
        if jobs.len() >= MAX_JOBS_PER_SESSION {
            return Err(refusal(CAPACITY));
        }
        if jobs.contains_key(&key) {
            return Err(refusal(DUPLICATE_JOB));
        }
        jobs.insert(key.clone(), cancellation);
        lifecycle.jobs.fetch_add(1, Ordering::AcqRel);
    }
    Ok(JobLease { lifecycle, session, key })
}
async fn cancellable<T>(
    scheduler: &GitScheduler,
    job: &JobId,
    method: RpcMethod,
    pull: bool,
    cancellation: Cancellation,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    if cancellation.requested() {
        return Err(job_cancelled(job));
    }
    tokio::pin!(future);
    tokio::select! {
        biased;
        result = &mut future => result,
        _ = cancellation.cancelled() => {
            let cancellation_result = match method {
                RpcMethod::RepositoryRead => scheduler.cancel(&JobCancelRequest { job: job.clone(), reason: JobCancellationReason::RequestedByUser }).map(|_| ()),
                RpcMethod::RepositoryMutation => scheduler.cancel_queued_mutation(job).map(|_| ()),
                RpcMethod::RepositoryTransport if pull => scheduler.cancel(&JobCancelRequest { job: job.clone(), reason: JobCancellationReason::RequestedByUser }).map(|_| ()),
                RpcMethod::RepositoryTransport => scheduler.cancel_queued_mutation(job).map(|_| ()),
                RpcMethod::HostClone
                | RpcMethod::HostLiveControl
                | RpcMethod::RepositoryJobProgress
                | RpcMethod::RepositoryJobCancel
                | RpcMethod::RepositoryLeaseControl
                | RpcMethod::RepositoryWorkerControl
                | RpcMethod::RepositoryAgentRun
                | RpcMethod::RepositoryConflictDispatch => Ok(()),
            };
            let result = future.await;
            cancellation_result?;
            result
        }
    }
}
fn ensure_active(session: &Session) -> Result<()> {
    if session.active.load(Ordering::Acquire) { Ok(()) } else { Err(session_unavailable()) }
}

fn session_unavailable() -> Error {
    Error::ProcessStateUnavailable { state: REMOTE_SESSION_STATE, owner: REMOTE_SESSION_OWNER }
}

fn subtree_source_url(
    destination: &Grant,
    remote_url: &mut String,
    configured_remote: &mut Option<ConfiguredSubtreeRemote>,
) -> Result<String> {
    let repository = destination
        .admission
        .canonical()
        .to_str()
        .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?;
    let source = engine_git::subtree_source(
        repository,
        remote_url,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )?;
    remote_url.clone_from(&source.url);
    *configured_remote = source.configured_remote;
    Ok(source.url)
}

fn pin_subtree_source(
    canonical: &str,
    remote_url: &mut String,
    configured_remote: &mut Option<ConfiguredSubtreeRemote>,
) {
    *remote_url = canonical.to_owned();
    *configured_remote = None;
}

fn grant_unavailable() -> Error {
    Error::RepositoryNotInSession { path: None }
}
fn random_id() -> Result<String> {
    workspace_runtime::random_hex::random_hex::<RANDOM_BYTES>().map_err(|_| refusal(RANDOM_FAILED))
}
fn record_watch_exhaustion(
    lifecycle: &Lifecycle,
    session: &Session,
    grant_id: &RemoteGrantId,
    reason: String,
) -> Result<()> {
    let grants = cleanup_lock(&session.grants)?;
    if grants.get(grant_id).is_some_and(|grant| grant.active.load(Ordering::Acquire)) {
        cleanup_lock(&lifecycle.watch_exhausted)?.insert(grant_id.clone(), reason);
    }
    Ok(())
}
fn cleanup_lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| Error::RemoteCleanupLockPoisoned)
}
fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| refusal(LOCK_FAILED))
}
fn refuse_bundle_operation(operation: &RepositoryOperation) -> Result<()> {
    let file = match operation {
        RepositoryOperation::Read(ReadOperation::BundleVerify { file })
        | RepositoryOperation::ReadInLane {
            operation: ReadOperation::BundleVerify { file }, ..
        } => file,
        RepositoryOperation::Mutation(MutationOperation::BundleCreate { request }) => &request.file,
        RepositoryOperation::Mutation(MutationOperation::BundleFetch { request }) => &request.file,
        _ => return Ok(()),
    };
    Err(Error::BundleRefused { file: file.clone(), detail: BUNDLE_HOST_REFUSED.to_owned() })
}

fn refusal(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
