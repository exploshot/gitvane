#[cfg(not(feature = "test-support"))]
use agents::microvm::session::MicroVmWorkerBackend;
use agents::{
    ContainedWorkerBackend, GuestTask, LeaseError, LeaseService, OwnedContainedWorker,
    WorkerAdmission, WorkerOutputReceiver, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile, WorkerStartChecks, WorkerTiming,
    start_owned_contained_worker_with_start_check,
};
#[cfg(feature = "test-support")]
use agents::{OwnedProcess, start_owned_process_with_start_check};
use gitvane_core::conflict_agent::{self, PausedNodeTarget};
use shared_errors::{MicroVmRefusal, MicroVmStage, WorkerError, WorkerResult};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowNode};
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
use workspace_runtime::local_checks::{self, BackendGuest, LocalCheckGuest};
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
    TransportAuthority, TransportOperation, execute_admitted_guarded_transport,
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
use providers::transport::SpendCaller;
use providers_remote::{
    Cancellation, CloneProgressReceiver, CloneProgressSink, InvalidationDiscontinuitySource,
    InvalidationReceiver, InvalidationSink, ReadHandler, TerminalReceipt, WorkerFrameReceiver,
    WorkerFrameSink, clone_progress_channel, invalidation_channel, worker_frame_channel,
};
use serde::Serialize;
use shared_errors::{AgentRunError, Error, Result, RunHostUnavailableReason};
use shared_types::endpoint::{FILE_SCHEME, parse_repository_endpoint};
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
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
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

    fn admit_agents(&self, definition: &FlowDefinition) -> Result<()> {
        self.inner.admit_agents(definition)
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

// see NGG-243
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
    #[cfg(feature = "test-support")]
    before_start: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(feature = "test-support")]
    before_registration: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(feature = "test-support")]
    after_launch: Option<Arc<dyn Fn() + Send + Sync>>,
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
        #[cfg(feature = "test-support")]
        let backend = None;
        #[cfg(not(feature = "test-support"))]
        let backend = Some(Arc::new(MicroVmWorkerBackend::unavailable(missing_worker_vm()))
            as Arc<dyn ContainedWorkerBackend>);
        Ok(Self {
            profiles,
            processes,
            limits,
            ttl,
            heartbeat,
            backend,
            #[cfg(feature = "test-support")]
            before_start: None,
            #[cfg(feature = "test-support")]
            before_registration: None,
            #[cfg(feature = "test-support")]
            after_launch: None,
        })
    }

    pub fn with_contained_backend(mut self, backend: Arc<dyn ContainedWorkerBackend>) -> Self {
        self.backend = Some(backend);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_launch_observers(
        mut self,
        before_start: Option<Arc<dyn Fn() + Send + Sync>>,
        before_registration: Option<Arc<dyn Fn() + Send + Sync>>,
        after_launch: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        self.before_start = before_start;
        self.before_registration = before_registration;
        self.after_launch = after_launch;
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
    Started(Arc<WorkerExecution>),
    Cancelled(Option<Arc<WorkerExecution>>),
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
        ) -> WorkerResult<(WorkerExecution, WorkerOutputReceiver)>,
    ) -> Result<(Arc<WorkerExecution>, WorkerOutputReceiver)> {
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
    process: Arc<WorkerExecution>,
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

enum WorkerExecution {
    Contained(OwnedContainedWorker),
    #[cfg(feature = "test-support")]
    Direct(OwnedProcess),
}

impl WorkerExecution {
    fn wait_started(&self, deadline: Duration) -> std::result::Result<(), WorkerError> {
        match self {
            Self::Contained(worker) => worker.wait_started(deadline),
            #[cfg(feature = "test-support")]
            Self::Direct(_) => Ok(()),
        }
    }

    fn id(&self) -> agents::LeaseId {
        match self {
            Self::Contained(worker) => worker.id(),
            #[cfg(feature = "test-support")]
            Self::Direct(worker) => worker.id(),
        }
    }

    fn cancel(&self) {
        match self {
            Self::Contained(worker) => worker.cancel(),
            #[cfg(feature = "test-support")]
            Self::Direct(worker) => worker.cancel(),
        }
    }

    async fn wait(
        &self,
    ) -> std::result::Result<
        shared_types::remote_workers::WorkerOutcome,
        shared_errors::WorkerProcessWaitError<shared_types::remote_workers::WorkerOutcome>,
    > {
        match self {
            Self::Contained(worker) => worker.wait().await.outcome,
            #[cfg(feature = "test-support")]
            Self::Direct(worker) => worker.wait().await,
        }
    }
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
    transport_credentials: Option<Arc<dyn git_engine::CredentialSource>>,
    agent_runs: Option<Arc<RunServices>>,
    agent_run_host: Option<Arc<AgentRunHost>>,
    preview_mapping_store: Option<Arc<OnDemandSqlStore>>,
    data_dir: workspace_runtime::app_data::DataDirectory,
    open_reviews: Arc<workspace_runtime::open_reviews::OpenReviews>,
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

impl DaemonReadBinding {
    fn track_job(&self, job: &JobId, admission: &RepositoryAdmission) -> Result<JobOwnerLease> {
        let mut owners = lock(&self.job_owners)?;
        owners.retain(|id, owner| {
            owner.active || !matches!(self.scheduler.poll(id), Err(Error::JobNotFound { .. }))
        });
        owners.insert(job.clone(), JobOwner { admission: admission.clone(), active: true });
        Ok(JobOwnerLease {
            owners: Arc::clone(&self.job_owners),
            lifecycle: Arc::clone(&self.lifecycle),
            job: job.clone(),
        })
    }

    fn job_worktree(&self, job: &JobId, admission: &RepositoryAdmission) -> Result<()> {
        let owners = lock(&self.job_owners)?;
        if owners.get(job).is_some_and(|owner| owner.admission.same_grant(admission)) {
            Ok(())
        } else {
            Err(Error::JobNotFound { query_key: job.query_key.clone(), sequence: job.sequence })
        }
    }

    pub fn new(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        data_dir: impl Into<workspace_runtime::app_data::DataDirectory>,
    ) -> Self {
        let data_dir = data_dir.into();
        Self {
            live_jobs: Arc::new(LiveJobController::with_data_dir(
                Arc::clone(&scope),
                data_dir.clone(),
            )),
            engine_commits: None,
            scope,
            scheduler,
            job_owners: Arc::new(Mutex::new(HashMap::new())),
            services,
            leases,
            worker_repository_leases: Arc::new(WorkerRepositoryLeases::default()),
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            lifecycle: Arc::new(Lifecycle::default()),
            watches: None,
            repositories: Arc::new(RepositoryRegistry::empty()),
            workers: None,
            transport_credentials: None,
            agent_runs: None,
            agent_run_host: None,
            preview_mapping_store: None,
            data_dir,
            open_reviews: Arc::default(),
        }
    }

    pub fn with_transport_credentials(
        mut self,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> Self {
        self.transport_credentials = Some(credentials);
        self
    }

    pub fn with_worker_host(mut self, host: WorkerHost) -> Self {
        self.workers = Some(Arc::new(host));
        self
    }

    pub fn with_agent_runs(mut self, services: Arc<RunServices>) -> Self {
        self.agent_runs = Some(services);
        self
    }

    pub fn with_engine_commits(mut self, published: watch::Receiver<RecordVersion>) -> Self {
        self.engine_commits = Some(published);
        self
    }

    pub fn with_agent_run_host(mut self, host: Arc<AgentRunHost>) -> Self {
        self.agent_run_host = Some(host);
        self
    }

    pub fn with_preview_mapping_storage(self, store: Result<Arc<SqlStore>>) -> Self {
        self.with_preview_mapping_opener(move || store.clone())
    }

    async fn settings_store(&self) -> Result<Arc<SqlStore>> {
        match self.preview_mapping_store.as_ref() {
            Some(store) => store.get().await,
            None => Err(Error::Validation { reason: SETTINGS_STORE_UNAVAILABLE.to_owned() }),
        }
    }

    async fn flow_store(&self) -> Result<Arc<SqlStore>> {
        match self.preview_mapping_store.as_ref() {
            Some(store) => store.get().await,
            None => Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionUnavailable }),
        }
    }

    pub fn with_preview_mapping_opener(
        mut self,
        open: impl Fn() -> Result<Arc<SqlStore>> + Send + Sync + 'static,
    ) -> Self {
        self.preview_mapping_store = Some(Arc::new(OnDemandSqlStore::new(Arc::new(open))));
        self
    }

    pub fn with_repositories(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        data_dir: impl Into<workspace_runtime::app_data::DataDirectory>,
        repositories: Vec<(ProtocolText, Arc<RepositoryAdmission>)>,
    ) -> Result<Self> {
        if repositories.len() > MAX_GRANTED_REPOSITORIES {
            return Err(refusal(CAPACITY));
        }
        for (_, admission) in &repositories {
            scope.validate_repository_admission(admission)?;
        }
        let mut binding = Self::new(scope, scheduler, services, leases, data_dir);
        binding.repositories = Arc::new(RepositoryRegistry::new(repositories)?);
        Ok(binding)
    }

    pub fn with_repositories_and_watches(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        data_dir: impl Into<workspace_runtime::app_data::DataDirectory>,
        repositories: Vec<(ProtocolText, Arc<RepositoryAdmission>)>,
    ) -> Result<Self> {
        if repositories.len() > MAX_SUBSCRIPTIONS {
            return Err(refusal(CAPACITY));
        }
        let hub = DaemonWatchHub::new(Arc::clone(&scope), scheduler.clone());
        let mut binding =
            Self::with_repositories(scope, scheduler, services, leases, data_dir, repositories)?;
        binding.watches = Some(hub);
        Ok(binding)
    }

    fn restart_watch(&self, request: &RpcRequest<RepositoryOperation>) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(request)?;
        let Some(reason) = cleanup_lock(&self.lifecycle.watch_exhausted)?.remove(&request.grant_id)
        else {
            return Err(refusal(WATCH_NOT_STOPPED));
        };
        if let Err(error) =
            self.start_watch(&request.session_id, &session, &request.grant_id, &grant)
        {
            record_watch_exhaustion(&self.lifecycle, &session, &request.grant_id, reason)?;
            return Err(error);
        }
        session.invalidations.publish_resync_after_restart(
            &session.id,
            &session.incarnation,
            &request.grant_id,
        )?;
        Ok(RepositoryResult::WatchRestarted)
    }

    async fn index_progress(
        &self,
        request: &RpcRequest<RepositoryOperation>,
        seen: Option<u64>,
        cancellation: &Cancellation,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(request)?;
        let _operation = GrantOperation::begin(Arc::clone(&grant))?;
        let index =
            self.services.history_index.as_ref().ok_or(Error::HistoryIndexServiceStopped)?;
        let mut progress = index.subscribe_progress();
        let changed = async {
            progress
                .wait_for(|generations| index_generation(generations) != seen)
                .await
                .map(|generations| index_generation(&generations))
        };
        let generation = tokio::select! {
            generation = changed => generation.map_err(|_| Error::HistoryIndexServiceStopped)?,
            _ = tokio::time::sleep(INDEX_PROGRESS_WAIT) => seen,
            _ = cancellation.cancelled() => {
                return Err(job_cancelled(&job_id(&session, &request.id.value().to_string())));
            }
            _ = session.closed.cancelled() => return Err(session_unavailable()),
            _ = grant.revoked.cancelled() => return Err(grant_unavailable()),
        };
        Ok(RepositoryResult::IndexProgress { generation })
    }

    fn start_watches(&self, session_id: &RemoteSessionId, session: &Arc<Session>) -> Result<()> {
        let grants = lock(&session.grants)?;
        for (grant_id, grant) in grants.iter() {
            self.start_watch(session_id, session, grant_id, grant)?;
        }
        Ok(())
    }

    fn start_watch(
        &self,
        session_id: &RemoteSessionId,
        session: &Arc<Session>,
        grant_id: &RemoteGrantId,
        grant: &Arc<Grant>,
    ) -> Result<()> {
        let Some(hub) = &self.watches else { return Ok(()) };
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| refusal(SESSION_REFUSED))?;
        self.lifecycle
            .watches
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_SUBSCRIPTIONS).then_some(count + 1)
            })
            .map_err(|_| refusal(CAPACITY))?;
        let repository = BoundRepository { session: Arc::clone(session), grant: Arc::clone(grant) };
        let owner = RemoteWatchOwner {
            session: session_id.clone(),
            incarnation: session.incarnation.clone(),
            grant: grant_id.clone(),
        };
        let hub = hub.clone();
        let lifecycle = Arc::clone(&self.lifecycle);
        let registration =
            WatchRegistration { lifecycle: Arc::clone(&lifecycle), completed: false };
        runtime.spawn(async move {
            let mut registration = registration;
            let result = run_watch_with_retry(&repository, || {
                let repository = repository.clone();
                let hub = hub.clone();
                let owner = owner.clone();
                async move {
                    let Some(lease) = hub.start(repository.clone(), owner).await? else {
                        return Ok(WatchOutcome::Revoked);
                    };
                    lease.wait_until_revoked(&repository).await?;
                    if repository.checkpoint().is_err() {
                        return Ok(WatchOutcome::Revoked);
                    }
                    Ok(WatchOutcome::Restart)
                }
            })
            .await;
            let notified = match &result {
                Err(Error::RemoteWatchRetriesExhausted { reason, .. }) => {
                    if record_watch_exhaustion(
                        &lifecycle,
                        &repository.session,
                        &owner.grant,
                        reason.clone(),
                    )
                    .is_err()
                    {
                        lifecycle.cleanup_failed.store(true, Ordering::Release);
                    }
                    repository.session.invalidations.publish_discontinuity(
                        &owner.session,
                        &owner.incarnation,
                        &owner.grant,
                        InvalidationKind::WatchStopped,
                    )
                }
                _ => Ok(()),
            };
            if result.is_err() && !matches!(result, Err(Error::RemoteWatchRetriesExhausted { .. }))
            {
                lifecycle.watch_failed.store(true, Ordering::Release);
            }
            if notified.is_err() {
                lifecycle.cleanup_failed.store(true, Ordering::Release);
            }
            registration.completed = true;
        });
        Ok(())
    }

    fn fence_history_owners(&self, scope: &str) {
        if let Some(history) = &self.services.history_index {
            history.cancel_owner_scope(scope);
        }
    }

    async fn join_history_owners(&self, scope: String) -> Result<()> {
        let Some(history) = self.services.history_index.clone() else { return Ok(()) };
        match tokio::task::spawn_blocking(move || history.stop_owner_scope(&scope)).await {
            Ok(result) => result,
            Err(_) => Err(refusal(INDEX_JOIN_FAILED)),
        }
    }

    pub async fn shutdown_and_drain(&self) -> Result<()> {
        self.lifecycle.closed.store(true, Ordering::Release);
        let exhausted_watch =
            cleanup_lock(&self.lifecycle.watch_exhausted)?.values().next().cloned();
        let sessions: Vec<_> = cleanup_lock(&self.sessions)?
            .iter()
            .map(|(id, session)| (id.clone(), session_owner_scope(id, &session.incarnation)))
            .collect();
        let mut index_stopped = Ok(());
        for (id, _) in &sessions {
            if let Err(error) = self.close_session(id)
                && index_stopped.is_ok()
            {
                index_stopped = Err(error);
            }
        }
        for (_, scope) in sessions {
            let outcome = self.join_history_owners(scope).await;
            if index_stopped.is_ok() {
                index_stopped = outcome;
            }
        }
        loop {
            let notified = self.lifecycle.watches_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lifecycle.watches.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }
        loop {
            let notified = self.lifecycle.workers_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lifecycle.workers.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }
        self.scheduler.shutdown()?;
        loop {
            let notified = self.lifecycle.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.lifecycle.jobs.load(Ordering::Acquire) == 0 {
                if self.lifecycle.cleanup_failed.load(Ordering::Acquire) {
                    return Err(Error::RemoteCleanupLockPoisoned);
                }
                if let Some(reason) = exhausted_watch {
                    return Err(Error::RemoteWatchRetriesExhausted {
                        attempts: WATCH_RETRY_MAX_ATTEMPTS,
                        reason,
                    });
                }
                if self.lifecycle.watch_failed.load(Ordering::Acquire) {
                    return Err(refusal(WATCH_FAILED));
                }
                if self.lifecycle.worker_failed.load(Ordering::Acquire) {
                    if let Some(error) = cleanup_lock(&self.lifecycle.worker_failure_reason)?.take()
                    {
                        return Err(error);
                    }
                    return Err(refusal(WORKER_FAILED));
                }
                return index_stopped;
            }
            notified.await;
        }
    }

    pub fn active_workers(&self, session_id: &RemoteSessionId) -> Result<usize> {
        let session = lock(&self.sessions)?
            .get(session_id)
            .cloned()
            .ok_or_else(|| refusal(SESSION_REFUSED))?;
        let workers = lock(&session.workers)?;
        Ok(workers.active.len())
    }

    #[cfg(feature = "test-support")]
    pub fn pending_workers(&self, session_id: &RemoteSessionId) -> Result<usize> {
        let session = lock(&self.sessions)?
            .get(session_id)
            .cloned()
            .ok_or_else(|| refusal(SESSION_REFUSED))?;
        let workers = lock(&session.workers)?;
        Ok(workers.pending.len())
    }

    pub async fn grant_repository(
        &self,
        session_id: &RemoteSessionId,
        path: &Path,
    ) -> Result<RemoteGrantId> {
        self.grant_labelled(session_id, path, None).await
    }

    async fn grant_labelled(
        &self,
        session_id: &RemoteSessionId,
        path: &Path,
        label: Option<ProtocolText>,
    ) -> Result<RemoteGrantId> {
        let session = self.session(session_id)?;
        let key = format!("grant:{}", random_id()?);
        let cancellation = Cancellation::default();
        let _lease = job_lease(
            Arc::clone(&self.lifecycle),
            Arc::clone(&session),
            key.clone(),
            cancellation.clone(),
        )?;
        let job = job_id(&session, &key);
        let path = path.to_path_buf();
        let scope = Arc::clone(&self.scope);
        let admission =
            self.scheduler.run(GitOperationKind::Read, None, Some(job.clone()), move |_| {
                let admission = scope.admit(&path)?;
                Ok(Admitted {
                    canonical: admission.canonical().to_path_buf(),
                    admission: Arc::new(admission),
                })
            });
        let admitted = cancellable(
            &self.scheduler,
            &job,
            RpcMethod::RepositoryRead,
            false,
            cancellation,
            admission,
        )
        .await?;
        let repository_path = admitted
            .admission
            .canonical()
            .to_str()
            .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?
            .to_owned();
        let id = RemoteGrantId::try_from(random_id()?)?;
        let mut grants = lock(&session.grants)?;
        ensure_active(&session)?;
        if grants.len() >= MAX_GRANTS_PER_SESSION {
            return Err(refusal(CAPACITY));
        }
        if grants.contains_key(&id) {
            return Err(refusal(RANDOM_FAILED));
        }
        let grant = Arc::new(Grant {
            admission: admitted.admission,
            repository_path,
            active: AtomicBool::new(true),
            operations: AtomicUsize::new(0),
            operations_drained: Notify::new(),
            revoked: Cancellation::default(),
            withdrawn: Cancellation::default(),
            label,
        });
        grants.insert(id.clone(), Arc::clone(&grant));
        if let Err(error) = self.start_watch(session_id, &session, &id, &grant) {
            grants.remove(&id);
            grant.active.store(false, Ordering::Release);
            grant.revoked.request();
            return Err(error);
        }
        Ok(id)
    }

    pub async fn revoke_grant(
        &self,
        session_id: &RemoteSessionId,
        grant_id: &RemoteGrantId,
    ) -> Result<bool> {
        let session = self.session(session_id)?;
        let owner = history_owner(session_id, &session.incarnation, grant_id)?;
        let (grant, mut workers, forget_result) = {
            let mut grants = lock(&session.grants)?;
            ensure_active(&session)?;
            let Some(grant) = grants.get(grant_id).cloned() else { return Ok(false) };
            grant.withdrawn.request();
            let forget_result = session.invalidations.forget_grant(grant_id);
            let workers = cancel_workers(&session, Some(grant_id), Some(&grant));
            grants.remove(grant_id);
            cleanup_lock(&self.lifecycle.watch_exhausted)?.remove(grant_id);
            (grant, workers?, forget_result)
        };
        self.fence_history_owners(owner.key());
        grant.drain().await;
        workers.extend(cancel_workers(&session, Some(grant_id), None)?);
        let mut teardown_error = None;
        for worker in workers {
            if let Err(error) = worker.wait().await
                && teardown_error.is_none()
            {
                teardown_error = Some(error);
            }
        }
        forget_result?;
        if let Some(error) = teardown_error {
            return Err(error);
        }
        Ok(true)
    }

    fn run_host(&self) -> Result<&Arc<AgentRunHost>> {
        self.agent_run_host.as_ref().ok_or_else(|| Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable {
                required: PERSISTENT_AGENT_RUN_HOST.to_owned(),
                micro_vm_refusal: None,
            },
        })
    }

    fn flow_runner(&self, grant: Arc<Grant>) -> Result<(Arc<DaemonFlowRunner>, Arc<SqlStore>)> {
        let (runs, store) = self.run_host()?.current()?;
        let guest = self.workers.as_ref().and_then(|host| host.backend.as_ref()).map(|backend| {
            Arc::new(BackendGuest::new(Arc::clone(backend))) as Arc<dyn LocalCheckGuest>
        });
        let runner = Arc::new(DaemonFlowRunner {
            inner: Arc::new(
                LiveFlowRunner::new(runs, Arc::clone(&store), guest).with_repository_admission(
                    Arc::clone(&self.scope),
                    Arc::clone(&grant.admission),
                ),
            ),
            lifecycle: Arc::clone(&self.lifecycle),
            operation: GrantOperation::begin(grant)?,
            _running: Arc::clone(&self.lifecycle.flow_runners),
        });
        Ok((runner, store))
    }

    pub async fn has_running_work(&self) -> Result<bool> {
        if self.lifecycle.jobs.load(Ordering::Acquire) > 0
            || Arc::strong_count(&self.lifecycle.flow_runners) > 1
        {
            return Ok(true);
        }
        match self.run_host()?.current() {
            Ok((runs, _)) => runs.has_running_work().await,
            Err(Error::AgentRunHostUnavailable { reason }) => {
                Ok(reason == RunHostUnavailableReason::Starting)
            }
            Err(Error::PeerDatabaseNewer { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn run_due_builds(
        &self,
        clock: &(dyn Fn() -> jiff::Timestamp + Sync),
    ) -> Result<DueBuildReport> {
        let _registration = WorkerRegistration::new(Arc::clone(&self.lifecycle));
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(session_unavailable());
        }
        let (_, store) = self.run_host()?.current()?;
        let runner_for = |path: &str| -> Result<Arc<dyn FlowNodeRunner>> {
            let admission = Arc::new(self.scope.admit(Path::new(path))?);
            let repository_path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?
                .to_owned();
            let grant = Arc::new(Grant {
                admission,
                repository_path,
                active: AtomicBool::new(true),
                operations: AtomicUsize::new(0),
                operations_drained: Notify::new(),
                revoked: Cancellation::default(),
                withdrawn: Cancellation::default(),
                label: None,
            });
            let (runner, _) = self.flow_runner(grant)?;
            Ok(runner)
        };
        run_all_due_builds(store, &runner_for, &self.scope, clock).await
    }

    pub fn host_grant(&self, session_id: &RemoteSessionId) -> Result<RemoteGrantId> {
        let session = self.session(session_id)?;
        ensure_active(&session)?;
        Ok(session.host_grant.clone())
    }

    fn session(&self, id: &RemoteSessionId) -> Result<Arc<Session>> {
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(session_unavailable());
        }
        let session = lock(&self.sessions)?.get(id).cloned().ok_or_else(session_unavailable)?;
        ensure_active(&session)?;
        Ok(session)
    }

    pub fn capture_grant(
        &self,
        session_id: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
        grant_id: &RemoteGrantId,
    ) -> Result<BoundRepository> {
        let session = self.session(session_id)?;
        if &session.incarnation != incarnation {
            return Err(session_unavailable());
        }
        let grant = lock(&session.grants)?.get(grant_id).cloned().ok_or_else(grant_unavailable)?;
        let bound = BoundRepository { session, grant };
        bound.checkpoint()?;
        Ok(bound)
    }

    fn grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> Result<(Arc<Session>, Arc<Grant>)> {
        if request.protocol_version != REMOTE_PROTOCOL_VERSION
            || request.method != request.params.method()
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let bound =
            self.capture_grant(&request.session_id, &request.incarnation, &request.grant_id)?;
        Ok((bound.session, bound.grant))
    }

    fn mutation_source_grant(
        &self,
        session: &Session,
        destination: &Grant,
        operation: &mut RepositoryOperation,
    ) -> Result<Option<(GrantOperation, String)>> {
        let url = match operation {
            RepositoryOperation::Mutation(MutationOperation::AddSubtree { request }) => {
                Some(subtree_source_url(
                    destination,
                    &mut request.remote_url,
                    &mut request.configured_remote,
                )?)
            }
            RepositoryOperation::Mutation(MutationOperation::PullSubtree { request }) => {
                Some(subtree_source_url(
                    destination,
                    &mut request.remote_url,
                    &mut request.configured_remote,
                )?)
            }
            RepositoryOperation::Transport(TransportOperation::PushSubtree { request }) => {
                Some(subtree_source_url(
                    destination,
                    &mut request.remote_url,
                    &mut request.configured_remote,
                )?)
            }
            RepositoryOperation::Mutation(MutationOperation::UpdateSubmoduleToRecordedCommit {
                submodule_path,
            }) => {
                let path = destination.admission.canonical();
                workspace_runtime::subproject_path::validate_subproject_path(
                    path,
                    Path::new(submodule_path),
                )?;
                let repository =
                    path.to_str().ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?;
                Some(
                    git_engine::submodule_update_source(repository, submodule_path)?
                        .ok_or_else(|| refusal(LOCAL_SOURCE_REFUSED))?,
                )
            }
            _ => return Ok(None),
        };
        let Some(url) = url else { return Ok(None) };
        let source = self.local_source_grant(session, &url)?;
        if matches!(
            operation,
            RepositoryOperation::Mutation(
                MutationOperation::UpdateSubmoduleToRecordedCommit { .. }
            )
        ) && source.is_none()
        {
            return Err(refusal(LOCAL_SOURCE_REFUSED));
        }
        Ok(source)
    }

    fn local_source_grant(
        &self,
        session: &Session,
        url: &str,
    ) -> Result<Option<(GrantOperation, String)>> {
        let path = if Path::new(url).is_absolute() {
            PathBuf::from(url)
        } else if url
            .split_once(SOURCE_SCHEME_SEPARATOR)
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(FILE_SCHEME))
        {
            parse_repository_endpoint(url)?
                .local_path()
                .ok_or_else(|| refusal(LOCAL_SOURCE_REFUSED))?
                .to_path_buf()
        } else if git_engine::remote_credential_identity(url)?.is_some() {
            return Ok(None);
        } else {
            return Err(refusal(LOCAL_SOURCE_REFUSED));
        };
        let canonical = path
            .canonicalize()
            .map_err(|_| Error::RepositoryPathUnavailable { path: path.clone() })?;
        let grants = lock(&session.grants)?;
        let source = grants
            .values()
            .find(|grant| {
                grant.admission.canonical() == canonical.as_path()
                    && grant.active.load(Ordering::SeqCst)
            })
            .cloned()
            .ok_or(Error::RepositoryNotInSession { path: Some(path) })?;
        drop(grants);
        self.scope.validate_repository_admission(&source.admission)?;
        let canonical =
            canonical.to_str().ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?.to_owned();
        GrantOperation::begin(source).map(|guard| Some((guard, canonical)))
    }

    fn host_session(&self, request: &RpcRequest<RepositoryOperation>) -> Result<Arc<Session>> {
        if request.protocol_version != REMOTE_PROTOCOL_VERSION
            || request.method != request.params.method()
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let session = self.session(&request.session_id)?;
        if session.incarnation != request.incarnation || session.host_grant != request.grant_id {
            return Err(refusal(GRANT_REFUSED));
        }
        Ok(session)
    }

    async fn execute_host_clone(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let session = self.host_session(&request)?;
        let key = request.id.value().to_string();
        let _lease =
            job_lease(Arc::clone(&self.lifecycle), Arc::clone(&session), key, cancellation)?;
        let RepositoryOperation::HostClone(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        let result = match operation {
            CloneOperation::Start(clone_request) => {
                ensure_active(&session)?;
                clone_request.ensure_network_transport()?;
                ensure_clone_destination_outside_grants(&self.scope, clone_request.destination())?;
                let job_id = RemoteCloneJobId::try_from(random_id()?)?;
                let publisher: Arc<dyn CloneProgressPublisher> =
                    Arc::new(DaemonCloneProgress(session.clone_progress.clone()));
                let scope = Arc::clone(&self.scope);
                CloneResult::Start(session.clone_jobs.start_with_run(
                    job_id,
                    clone_request,
                    publisher,
                    move |process, progress| {
                        process.run_with_parent_guard(progress, |destination, parent| {
                            scope.guard_clone_destination(Path::new(destination.as_str()), parent)
                        })
                    },
                )?)
            }
            CloneOperation::Cancel(job_id) => {
                ensure_active(&session)?;
                CloneResult::Cancel(session.clone_jobs.cancel(&job_id)?)
            }
        };
        Ok(RepositoryResult::HostClone(result))
    }

    async fn labelled_grant(
        &self,
        session_id: &RemoteSessionId,
        registered: &RegisteredRepository,
    ) -> Result<RemoteGrantId> {
        let existing = lock(&self.session(session_id)?.grants)?
            .iter()
            .find(|(_, grant)| {
                grant.label.as_ref() == Some(&registered.label)
                    && grant.repository_path == registered.repository_path
            })
            .map(|(grant_id, _)| grant_id.clone());
        if let Some(grant_id) = existing {
            return Ok(grant_id);
        }
        self.grant_labelled(
            session_id,
            Path::new(&registered.repository_path),
            Some(registered.label.clone()),
        )
        .await
    }

    async fn execute_live_control(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        self.host_session(&request)?;
        let RepositoryOperation::LiveControl(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        if let LiveOperation::Flow { grant_id, repository_path, operation } = operation {
            let bound = self.capture_grant(&request.session_id, &request.incarnation, &grant_id)?;
            if bound.grant.repository_path != repository_path {
                return Err(Error::RepositoryNotInSession { path: None });
            }
            let method = operation.method();
            let repository_request = RpcRequest {
                jsonrpc: request.jsonrpc,
                protocol_version: request.protocol_version,
                session_id: request.session_id,
                incarnation: request.incarnation,
                id: request.id,
                grant_id,
                method,
                params: RepositoryOperation::Flow(operation),
            };
            let result = Box::pin(self.execute_flow(repository_request, cancellation)).await?;
            let RepositoryResult::Flow(result) = result else {
                return Err(refusal(SESSION_REFUSED));
            };
            return Ok(RepositoryResult::LiveControl(LiveResult::Flow(Box::new(result))));
        }
        if let LiveOperation::RegisterRepository { label, label_policy, repository_path } =
            operation
        {
            let registry = Arc::clone(&self.repositories);
            let scope = Arc::clone(&self.scope);
            let registered = tokio::task::spawn_blocking(move || {
                registry.register(&scope, label, label_policy, &repository_path)
            })
            .await
            .map_err(|_| refusal(CONTROL_JOIN_FAILED))??;
            let grant_id = self.labelled_grant(&request.session_id, &registered).await?;
            return Ok(RepositoryResult::LiveControl(LiveResult::RepositoryRegistered(
                RegisteredRepository { grant_id: Some(grant_id), ..registered },
            )));
        }
        if let LiveOperation::ReleaseRepository { grant_id } = operation {
            if grant_id == self.host_grant(&request.session_id)? {
                return Err(refusal(GRANT_REFUSED));
            }
            if !self.revoke_grant(&request.session_id, &grant_id).await? {
                return Err(Error::RepositoryNotInSession { path: None });
            }
            return Ok(RepositoryResult::LiveControl(LiveResult::RepositoryReleased));
        }
        if let LiveOperation::EngineCommit { after } = operation {
            let Some(mut published) = self.engine_commits.clone() else {
                return Err(refusal(ENGINE_COMMITS_ABSENT));
            };
            let counter = tokio::select! {
                counter = wait_engine_commit(&mut published, after) => counter?,
                () = cancellation.cancelled() => return Err(refusal(CANCELLED)),
            };
            return Ok(RepositoryResult::LiveControl(LiveResult::EngineCommit { counter }));
        }
        self.live_jobs.execute(operation).await.map(RepositoryResult::LiveControl)
    }

    async fn execute_local_check(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(&request)?;
        let operation_guard = GrantOperation::begin(Arc::clone(&grant))?;
        self.scope.validate_repository_admission(&grant.admission)?;
        let stop =
            RequestStop { job: job_id(&session, &request.id.value().to_string()), cancellation };
        let RepositoryOperation::LocalCheck(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        stop.checkpoint()?;
        let store = self.flow_store().await?;
        stop.checkpoint()?;
        self.scope.validate_repository_admission(&grant.admission)?;
        operation_guard.checkpoint()?;
        let repository_path = grant.repository_path.clone();
        let result = match operation {
            LocalCheckOperation::Set { definition } => {
                local_checks::put_local_check_definition(
                    &store,
                    shared_types::PutLocalCheckDefinitionRequest { repository_path, definition },
                )
                .await?;
                LocalCheckResult::Set
            }
            LocalCheckOperation::List => LocalCheckResult::List(
                local_checks::list_local_check_definitions(
                    &store,
                    shared_types::ListLocalCheckDefinitionsRequest { repository_path },
                )
                .await?,
            ),
            LocalCheckOperation::Remove { name } => LocalCheckResult::Remove(
                local_checks::remove_local_check_definition(
                    &store,
                    shared_types::RemoveLocalCheckDefinitionRequest { repository_path, name },
                )
                .await?,
            ),
        };
        Ok(RepositoryResult::LocalCheck(result))
    }

    async fn execute_pull_request_snapshot(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(&request)?;
        let operation_guard = GrantOperation::begin(Arc::clone(&grant))?;
        self.scope.validate_repository_admission(&grant.admission)?;
        let stop =
            RequestStop { job: job_id(&session, &request.id.value().to_string()), cancellation };
        let RepositoryOperation::PullRequestSnapshot(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        stop.checkpoint()?;
        let store = self.flow_store().await?;
        stop.checkpoint()?;
        self.scope.validate_repository_admission(&grant.admission)?;
        operation_guard.checkpoint()?;
        let discovery =
            discover_remotes(grant.admission.canonical(), grant.admission.common()).await?;
        let linked = resolve_linked_account(&store, discovery).await?;
        let target = SnapshotServiceTarget {
            scheduler: self.scheduler.clone(),
            app_data_dir: self.data_dir.path()?.to_path_buf(),
            store,
            open_reviews: Arc::clone(&self.open_reviews),
        };
        execute_snapshot_operation(target, &linked, None, SpendCaller::Daemon, operation)
            .await
            .map(RepositoryResult::PullRequestSnapshot)
    }

    async fn execute_flow(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(&request)?;
        let _operation_guard = GrantOperation::begin(Arc::clone(&grant))?;
        self.scope.validate_repository_admission(&grant.admission)?;
        let stop =
            RequestStop { job: job_id(&session, &request.id.value().to_string()), cancellation };
        let RepositoryOperation::Flow(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        stop.checkpoint()?;
        let result = match operation {
            FlowOperation::Get { id } => {
                let store = self.flow_store().await?;
                require_flow_grant(&store.get_flow_execution(id.clone()).await?, &grant)?;
                FlowResult::Execution(reconcile_execution(&store, id).await?)
            }
            FlowOperation::List { flow_id, offset } => {
                let store = self.flow_store().await?;
                let listed = store.list_flow_executions_page(flow_id, offset).await?;
                let listed_len = listed.len();
                let mut executions = Vec::new();
                for execution in listed {
                    if execution.package.repository_path == grant.repository_path {
                        executions.push(reconcile_execution(&store, execution.id).await?);
                    }
                }
                let next_offset = if listed_len == store::FLOW_EXECUTION_PAGE_SIZE {
                    let listed_len = u64::try_from(listed_len)
                        .map_err(|_| Error::Flow { reason: shared_errors::FlowRejection::Size })?;
                    Some(
                        offset
                            .checked_add(listed_len)
                            .ok_or(Error::Flow { reason: shared_errors::FlowRejection::Size })?,
                    )
                } else {
                    None
                };
                FlowResult::List { executions, next_offset }
            }
            FlowOperation::ForRun { run_id } => {
                shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
                let store = self.flow_store().await?;
                let execution = store.get_flow_execution_for_run(run_id).await?;
                let execution = match execution {
                    Some(execution) => {
                        require_flow_grant(&execution, &grant)?;
                        Some(reconcile_execution(&store, execution.id).await?)
                    }
                    None => None,
                };
                FlowResult::ForRun(execution)
            }
            operation => {
                let (runner, store) = self.flow_runner(Arc::clone(&grant))?;
                let service = FlowService::new(Arc::clone(&store), runner);
                match operation {
                    FlowOperation::Start { flow_id, version, mut package, definition } => {
                        package.repository_path.clone_from(&grant.repository_path);
                        let definition = definition.ok_or(Error::Flow {
                            reason: shared_errors::FlowRejection::Identity,
                        })?;
                        FlowResult::Execution(
                            service
                                .start_remote(flow_id, version, package, Some(definition))
                                .await?,
                        )
                    }
                    FlowOperation::Approve { id, expected_revision } => {
                        require_flow_grant(&store.get_flow_execution(id.clone()).await?, &grant)?;
                        FlowResult::Execution(service.approve_remote(id, expected_revision).await?)
                    }
                    FlowOperation::Reject { id, expected_revision } => {
                        require_flow_grant(&store.get_flow_execution(id.clone()).await?, &grant)?;
                        FlowResult::Execution(service.reject_remote(id, expected_revision).await?)
                    }
                    FlowOperation::Resume { id, expected_revision } => {
                        require_flow_grant(&store.get_flow_execution(id.clone()).await?, &grant)?;
                        FlowResult::Execution(service.resume_remote(id, expected_revision).await?)
                    }
                    FlowOperation::Stop { id, expected_revision } => {
                        require_flow_grant(&store.get_flow_execution(id.clone()).await?, &grant)?;
                        FlowResult::Execution(service.stop_remote(id, expected_revision).await?)
                    }
                    FlowOperation::Get { .. }
                    | FlowOperation::List { .. }
                    | FlowOperation::ForRun { .. } => {
                        return Err(Error::Flow {
                            reason: shared_errors::FlowRejection::Checkpoint,
                        });
                    }
                }
            }
        };
        Ok(RepositoryResult::Flow(result))
    }

    fn lease_control(
        &self,
        bound: &BoundRepository,
        operation: LeaseControlOperation,
        stop: &RequestStop,
    ) -> Result<LeaseControlResult> {
        bound.checkpoint()?;
        let admission = bound.admission();
        self.scope.validate_repository_admission(&admission)?;
        match operation {
            LeaseControlOperation::List {} => Ok(LeaseControlResult::Listed {
                leases: RemoteLeaseList::try_from(self.list_worker_leases(admission)?)?,
            }),
            LeaseControlOperation::ListRepository {} => Ok(LeaseControlResult::Listed {
                leases: RemoteLeaseList::try_from(self.list_repository_leases(&admission)?)?,
            }),
            LeaseControlOperation::Break { lease_id } => {
                stop.checkpoint()?;
                let local = list_admitted_leases(&admission, &self.leases)?
                    .iter()
                    .any(|lease| lease.lease_id == lease_id.as_str());
                if local {
                    break_admitted_lease(&admission, lease_id.as_str(), &self.leases)?;
                } else {
                    let shared =
                        inspect_repository_lease(Arc::clone(&self.scope), Arc::clone(&admission))?;
                    let worker = match shared.as_ref() {
                        Some(view) if worker_repository_lease(view) => {
                            if view.worktree_path.as_path() == admission.canonical()
                                || worker_owner_present(&admission)?
                            {
                                listed_worker(&admission)?
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    if !worker.as_ref().is_some_and(|entry| {
                        entry.lease_id == lease_id.as_str()
                            && entry
                                .owner
                                .starts_with(&format!("{WORKER_OWNER_PREFIX}{OWNER_SEPARATOR}"))
                    }) {
                        return Err(Error::AgentLeaseNotFound {
                            lease_id: lease_id.as_str().to_owned(),
                        });
                    }
                    request_worker_stop(&admission, lease_id.as_str())?;
                }
                Ok(LeaseControlResult::BreakRequested { lease_id })
            }
        }
    }

    fn list_repository_leases(
        &self,
        admission: &Arc<RepositoryAdmission>,
    ) -> Result<Vec<AgentWorktreeLease>> {
        let mut listed = list_common_leases(admission, &self.leases)?;
        for worker in self.list_worker_leases(Arc::clone(admission))? {
            if !listed.iter().any(|lease| lease.lease_id == worker.lease_id) {
                listed.push(worker);
            }
        }
        Ok(listed)
    }

    fn list_worker_leases(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Vec<AgentWorktreeLease>> {
        let mut listed = list_admitted_leases(&admission, &self.leases)?;
        let shared = inspect_repository_lease(Arc::clone(&self.scope), Arc::clone(&admission))?;
        if let Some(view) = shared
            && listed.is_empty()
            && worker_repository_lease(&view)
            && (view.worktree_path.as_path() == admission.canonical()
                || worker_owner_present(&admission)?)
            && let Some(worker) = listed_worker(&admission)?
            && worker.owner.starts_with(&format!("{WORKER_OWNER_PREFIX}{OWNER_SEPARATOR}"))
        {
            listed.push(worker);
        }
        Ok(listed)
    }

    fn worker_control(
        &self,
        authority: LaunchAuthority,
        operation: WorkerControlOperation,
    ) -> Result<WorkerControlResult> {
        match operation {
            WorkerControlOperation::ListProfiles {} => {
                authority.bound.checkpoint()?;
                let profiles = match &self.workers {
                    Some(host) => host.configured_profiles()?,
                    None => WorkerProfileList::try_from(Vec::new())?,
                };
                Ok(WorkerControlResult::ProfilesListed { profiles })
            }
            WorkerControlOperation::Launch { profile_id, task_id, input } => {
                let lease_id = self.launch(authority, &profile_id, &task_id, input)?;
                Ok(WorkerControlResult::Launched { profile_id, task_id, lease_id })
            }
        }
    }

    // see NGG-243
    fn launch(
        &self,
        authority: LaunchAuthority,
        profile_id: &WorkerProfileId,
        task_id: &WorkerTaskId,
        input: WorkerTaskInput,
    ) -> Result<RemoteLeaseId> {
        let LaunchAuthority { bound, session_id, grant_id, key, stop, abort } = authority;
        launch_checkpoint(&bound, &abort, &stop)?;
        let host = self.workers.as_ref().ok_or_else(guest_profile_unavailable)?;
        let profile =
            host.processes.get(profile_id).cloned().ok_or_else(guest_profile_unavailable)?;
        let backend = host.backend.as_ref().cloned();
        if backend.is_none() && !cfg!(feature = "test-support") {
            return Err(missing_worker_vm());
        }
        let task = if let Some(backend) = &backend {
            let task = GuestTask::new(WorkerProcessLaunch {
                profile: Arc::clone(&profile),
                input: Some(input.clone()),
                limits: host.limits,
            })
            .map_err(worker_error)?;
            backend.preflight(&task).map_err(worker_error)?;
            Some(task)
        } else {
            None
        };
        let gate = LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases));
        let worktree = gate.admit_worktree(bound.admission())?;
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| refusal(SESSION_REFUSED))?;
        let owner = worker_owner(&bound.session, &grant_id);
        let mut workers = lock(&bound.session.workers)?;
        launch_checkpoint(&bound, &abort, &stop)?;
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(stop.cancelled());
        }
        if workers.active.len() + workers.pending.len() >= MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION {
            return Err(refusal(WORKER_CAPACITY));
        }
        if workers.active.contains_key(&key) || workers.pending.contains_key(&key) {
            return Err(refusal(DUPLICATE_JOB));
        }
        workers
            .pending
            .insert(key, PendingWorkerEntry { grant: grant_id.clone(), abort: Arc::clone(&abort) });
        drop(workers);
        let _reservation = WorkerReservation { session: Arc::clone(&bound.session), key };
        let repository_lease = self.worker_repository_lease(bound.admission(), &owner, task_id)?;
        let timing = WorkerTiming { ttl: host.ttl, heartbeat_interval: host.heartbeat };
        let admission = (|| {
            launch_checkpoint(&bound, &abort, &stop)?;
            if self.lifecycle.closed.load(Ordering::Acquire) {
                return Err(stop.cancelled());
            }
            Ok(())
        })();
        if let Err(error) = admission {
            remove_worker_repository_lease(
                &self.worker_repository_leases,
                bound.grant.admission.common(),
                &repository_lease,
            )?;
            return Err(error);
        }
        #[cfg(feature = "test-support")]
        if let Some(observer) = &host.before_start {
            observer();
        }
        let started =
            abort.start(&stop, &bound, |before_spawn, worker_start| match (backend, task) {
                (Some(backend), Some(task)) => start_owned_contained_worker_with_start_check(
                    WorkerAdmission {
                        service: Arc::clone(&self.leases),
                        worktree,
                        owner: owner.to_owned(),
                        task: task_id.as_str().to_owned(),
                        timing,
                    },
                    task,
                    backend,
                    WorkerStartChecks { before_spawn, worker_start },
                )
                .map(|(worker, output)| (WorkerExecution::Contained(worker), output)),
                #[cfg(feature = "test-support")]
                (None, None) => start_owned_process_with_start_check(
                    WorkerAdmission {
                        service: Arc::clone(&self.leases),
                        worktree,
                        owner: owner.to_owned(),
                        task: task_id.as_str().to_owned(),
                        timing,
                    },
                    WorkerProcessLaunch { profile, input: Some(input), limits: host.limits },
                    WorkerStartChecks { before_spawn, worker_start },
                )
                .map(|(worker, output)| (WorkerExecution::Direct(worker), output)),
                _ => Err(WorkerError::Operation(missing_worker_vm())),
            });
        let (process, output) = match started {
            Ok(started) => started,
            Err(error) => {
                remove_worker_repository_lease(
                    &self.worker_repository_leases,
                    bound.grant.admission.common(),
                    &repository_lease,
                )?;
                return Err(error);
            }
        };
        #[cfg(feature = "test-support")]
        if let Some(observer) = &host.before_registration {
            observer();
        }
        let lease = RemoteLeaseId::try_from(process.id().to_hex());
        let teardown =
            Arc::new(WorkerTeardown { result: Mutex::new(None), notified: Notify::new() });
        let (activate, activation) = oneshot::channel();
        let stream = match &lease {
            Ok(lease) => Some(FrameStream {
                session_id,
                incarnation: bound.session.incarnation.clone(),
                grant_id: grant_id.clone(),
                lease: lease.clone(),
                sequence: 0,
            }),
            Err(_) => {
                process.cancel();
                None
            }
        };
        if let Err(error) = abort.register_activation(stream.as_ref().map(|_| activate)) {
            process.cancel();
            return Err(error);
        }
        let mut workers = match lock(&bound.session.workers) {
            Ok(workers) => workers,
            Err(error) => {
                abort.cancel()?;
                return Err(error);
            }
        };
        workers.pending.remove(&key);
        workers.active.insert(
            key,
            WorkerEntry {
                grant: grant_id.clone(),
                abort: Arc::clone(&abort),
                teardown: Arc::clone(&teardown),
            },
        );
        let readiness = Arc::clone(&process);
        let forwarder = Forwarder {
            bound: bound.clone(),
            grant_id,
            key,
            stream,
            process,
            leases: Arc::clone(&self.leases),
            scope: Arc::clone(&self.scope),
            repository_lease,
            output,
            activation,
            cancelled: abort.cancelled.clone(),
            _registration: WorkerRegistration::new(Arc::clone(&self.lifecycle)),
            repository_leases: Arc::clone(&self.worker_repository_leases),
            teardown,
        };
        let lifecycle = Arc::clone(&self.lifecycle);
        runtime.spawn(forward(forwarder, lifecycle));
        drop(workers);
        let lease = lease?;
        if let Err(error) = launch_checkpoint(&bound, &abort, &stop) {
            abort.cancel()?;
            return Err(error);
        }
        if let Err(error) = readiness.wait_started(CONTAINED_LAUNCH_ACK_WAIT) {
            abort.cancel()?;
            launch_checkpoint(&bound, &abort, &stop)?;
            return Err(worker_start_error(error, &bound));
        }
        if let Err(error) = launch_checkpoint(&bound, &abort, &stop) {
            abort.cancel()?;
            return Err(error);
        }
        Ok(lease)
    }

    fn worker_repository_lease(
        &self,
        admission: Arc<RepositoryAdmission>,
        owner: &str,
        task_id: &WorkerTaskId,
    ) -> Result<Arc<RepositoryLeaseHold>> {
        self.worker_repository_leases.with_claim(admission.common(), || {
            let existing = {
                let mut state = lock(&self.worker_repository_leases.state)?;
                state.held.retain(|_, lease| lease.strong_count() > 0);
                state.held.get(admission.common()).and_then(Weak::upgrade)
            };
            if let Some(existing) = existing {
                let current =
                    inspect_repository_lease(Arc::clone(&self.scope), Arc::clone(&admission))?;
                if current.as_ref().is_some_and(|view| {
                    view.lease_id == existing.view().lease_id
                        && view.state == RepositoryLeaseState::Active
                }) {
                    return Ok(existing);
                }
                return Err(Error::RepositoryLeaseStateUnavailable);
            }
            let permit = Arc::new(hold_repository_lease(
                Arc::clone(&self.scope),
                Arc::clone(&admission),
                owner,
                task_id.as_str(),
            )?);
            lock(&self.worker_repository_leases.state)?
                .held
                .insert(admission.common().to_path_buf(), Arc::downgrade(&permit));
            Ok(permit)
        })
    }
}

fn ensure_clone_destination_outside_grants(
    scope: &RepositoryScope,
    destination: &shared_types::remote_clone::CloneDestination,
) -> Result<()> {
    let canonical_parent = Path::new(destination.parent()).canonicalize().map_err(|_| {
        Error::RemoteClone { reason: shared_errors::RemoteCloneRefusal::InvalidDestination }
    })?;
    let canonical_destination = canonical_parent.join(destination.final_segment());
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
    process: &WorkerExecution,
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
    let waited = process.wait().await;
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

// see NGG-243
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

// see NGG-243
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
    if matches!(&error, WorkerError::Lease(LeaseError::AuthorityRefused | LeaseError::Fenced))
        && path.to_str().is_some_and(|text| {
            git_engine::repository_metadata(text)
                .err()
                .is_some_and(|cause| shared_errors::is_repository_unavailable_code(cause.code()))
        })
    {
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

impl ReadHandler for DaemonReadBinding {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()> {
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut sessions = lock(&self.sessions)?;
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(refusal(SESSION_REFUSED));
        }
        if sessions.len() >= MAX_SESSIONS {
            return Err(refusal(CAPACITY));
        }
        if sessions.contains_key(&welcome.session_id) {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut grants = BTreeMap::new();
        for (label, admission) in self.repositories.snapshot()? {
            let id = RemoteGrantId::try_from(random_id()?)?;
            if grants
                .insert(
                    id,
                    Arc::new(Grant {
                        admission: Arc::clone(&admission),
                        repository_path: admission
                            .local()
                            .to_str()
                            .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?
                            .to_owned(),
                        active: AtomicBool::new(true),
                        operations: AtomicUsize::new(0),
                        operations_drained: Notify::new(),
                        revoked: Cancellation::default(),
                        withdrawn: Cancellation::default(),
                        label: Some(label),
                    }),
                )
                .is_some()
            {
                return Err(refusal(RANDOM_FAILED));
            }
        }
        let host_grant = RemoteGrantId::try_from(random_id()?)?;
        if grants.contains_key(&host_grant) {
            return Err(refusal(RANDOM_FAILED));
        }
        let (invalidations, invalidation_receiver) = invalidation_channel();
        let (worker_output, worker_output_receiver) = worker_frame_channel();
        let (clone_progress, clone_progress_receiver) =
            clone_progress_channel(welcome.session_id.clone(), welcome.incarnation.clone());
        let session = Arc::new(Session {
            id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant,
            namespace: random_id()?,
            active: AtomicBool::new(true),
            closed: Cancellation::default(),
            invalidations,
            invalidation_receiver: Mutex::new(Some(invalidation_receiver)),
            grants: Mutex::new(grants),
            jobs: Mutex::new(BTreeMap::new()),
            clone_jobs: Arc::new(CloneJobRegistry::new()),
            clone_progress,
            clone_progress_receiver: Mutex::new(Some(clone_progress_receiver)),
            worker_output,
            worker_output_receiver: Mutex::new(Some(worker_output_receiver)),
            workers: Mutex::new(WorkerSlots::default()),
            cleanup_failed: Arc::clone(&self.lifecycle.cleanup_failed),
        });
        if let Err(error) = self.start_watches(&welcome.session_id, &session) {
            session.active.store(false, Ordering::Release);
            session.closed.request();
            return Err(error);
        }
        sessions.insert(welcome.session_id.clone(), session);
        Ok(())
    }

    fn session_closed(&self, id: &RemoteSessionId) {
        if self.close_session(id).is_err() {
            self.lifecycle.cleanup_failed.store(true, Ordering::Release);
        }
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        let session = self.session(&welcome.session_id)?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || session.incarnation != welcome.incarnation
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let grants = lock(&session.grants)?;
        ensure_active(&session)?;
        let repositories = grants
            .iter()
            .filter_map(|(grant_id, grant)| {
                grant.label.as_ref().map(|label| GrantedRepository {
                    grant_id: grant_id.clone(),
                    label: label.clone(),
                    repository_path: grant.repository_path.clone(),
                })
            })
            .collect();
        let catalog = RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: session.host_grant.clone(),
            repositories,
        };
        catalog.validate()?;
        Ok(Some(catalog))
    }

    fn take_invalidations(&self, welcome: &ServerWelcome) -> Result<Option<InvalidationReceiver>> {
        self.take_receiver(welcome, |session| &session.invalidation_receiver)
    }

    fn take_clone_progress(
        &self,
        welcome: &ServerWelcome,
    ) -> Result<Option<CloneProgressReceiver>> {
        self.take_receiver(welcome, |session| &session.clone_progress_receiver)
    }

    fn take_worker_output(&self, welcome: &ServerWelcome) -> Result<Option<WorkerFrameReceiver>> {
        self.take_receiver(welcome, |session| &session.worker_output_receiver)
    }

    fn response_delivered(
        &self,
        session_id: &RemoteSessionId,
        id: RequestId,
        delivered: bool,
    ) -> Result<()> {
        let session = lock(&self.sessions)?
            .get(session_id)
            .cloned()
            .ok_or_else(|| refusal(SESSION_REFUSED))?;
        let abort = {
            let workers = lock(&session.workers)?;
            workers.active.get(&id).map(|entry| Arc::clone(&entry.abort))
        };
        let Some(abort) = abort else { return Ok(()) };
        abort.activate(delivered)
    }

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if matches!(
            request.params,
            RepositoryOperation::HostClone(_) | RepositoryOperation::LiveControl(_)
        ) {
            self.host_session(request)?;
        } else {
            self.grant(request)?;
        }
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> Result<Self::Output> {
        if matches!(request.params, RepositoryOperation::HostClone(_)) {
            return self.execute_host_clone(request, cancellation).await;
        }
        if matches!(request.params, RepositoryOperation::LiveControl(_)) {
            return Box::pin(self.execute_live_control(request, cancellation)).await;
        }
        if matches!(request.params, RepositoryOperation::RestartWatch) {
            return self.restart_watch(&request);
        }
        if let RepositoryOperation::IndexProgress { seen } = request.params {
            return self.index_progress(&request, seen, &cancellation).await;
        }
        if matches!(request.params, RepositoryOperation::LocalCheck(_)) {
            return Box::pin(self.execute_local_check(request, cancellation)).await;
        }
        if matches!(request.params, RepositoryOperation::PullRequestSnapshot(_)) {
            return Box::pin(self.execute_pull_request_snapshot(request, cancellation)).await;
        }
        if matches!(request.params, RepositoryOperation::Flow(_)) {
            return Box::pin(self.execute_flow(request, cancellation)).await;
        }
        let (session, grant) = self.grant(&request)?;
        let operation_guard = GrantOperation::begin(Arc::clone(&grant))?;
        let mut request = request;
        let source_guard = self.mutation_source_grant(&session, &grant, &mut request.params)?;
        if let Some((_, canonical)) = &source_guard {
            match &mut request.params {
                RepositoryOperation::Mutation(MutationOperation::AddSubtree { request }) => {
                    pin_subtree_source(
                        canonical,
                        &mut request.remote_url,
                        &mut request.configured_remote,
                    )
                }
                RepositoryOperation::Mutation(MutationOperation::PullSubtree { request }) => {
                    pin_subtree_source(
                        canonical,
                        &mut request.remote_url,
                        &mut request.configured_remote,
                    )
                }
                RepositoryOperation::Transport(TransportOperation::PushSubtree { request }) => {
                    pin_subtree_source(
                        canonical,
                        &mut request.remote_url,
                        &mut request.configured_remote,
                    )
                }
                RepositoryOperation::Mutation(
                    MutationOperation::UpdateSubmoduleToRecordedCommit { .. },
                ) => {}
                _ => return Err(refusal(LOCAL_SOURCE_REFUSED)),
            }
        }
        let submodule_source = match &request.params {
            RepositoryOperation::Mutation(MutationOperation::UpdateSubmoduleToRecordedCommit {
                ..
            }) => source_guard.as_ref().map(|(_, source)| source.clone()),
            _ => None,
        };
        let stop = RequestStop {
            job: job_id(&session, &request.id.value().to_string()),
            cancellation: cancellation.clone(),
        };
        let request = match request.params {
            RepositoryOperation::PreviewMapping => {
                let store = match self.preview_mapping_store.as_ref() {
                    Some(store) => Some(store.get().await?),
                    None => None,
                };
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    let outcome = match store.as_ref() {
                        Some(store) => workspace_runtime::preview_mapping::read_repository(
                            store,
                            grant.admission.local(),
                        ),
                        None => shared_types::preview::PreviewMappingOutcome::Unavailable(
                            shared_types::preview::PreviewMappingUnavailable::Storage,
                        ),
                    };
                    Ok(RepositoryResult::PreviewMapping(outcome))
                });
            }
            RepositoryOperation::Settings(RepositorySettingsOperation::Show) => {
                let store = self.settings_store().await?;
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    let settings = workspace_runtime::repository_settings::execute(
                        &store,
                        grant.admission.common(),
                        RepositorySettingsOperation::Show,
                    )?;
                    Ok(RepositoryResult::Settings(settings))
                });
            }
            RepositoryOperation::JobProgress(job) => {
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    self.job_worktree(&job, &grant.admission)?;
                    self.scheduler
                        .poll_for_repository(&job, grant.admission.common())
                        .map(RepositoryResult::JobProgress)
                });
            }
            RepositoryOperation::JobCancel(request) => {
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    self.job_worktree(&request.job, &grant.admission)?;
                    self.scheduler
                        .cancel_for_repository(&request, grant.admission.common())
                        .map(RepositoryResult::JobCancel)
                });
            }
            RepositoryOperation::LeaseControl(operation) => {
                stop.checkpoint()?;
                let bound = BoundRepository { session, grant };
                let binding = self.clone();
                return tokio::task::spawn_blocking(move || {
                    let _operation_guard = operation_guard;
                    binding.lease_control(&bound, operation, &stop)
                })
                .await
                .map_err(|_| refusal(CONTROL_JOIN_FAILED))?
                .map(RepositoryResult::LeaseControl);
            }
            RepositoryOperation::WorkerControl(operation) => {
                stop.checkpoint()?;
                let abort = Arc::new(LaunchAbort::default());
                let mut guard = LaunchAbortGuard { abort: Arc::clone(&abort), armed: true };
                let authority = LaunchAuthority {
                    bound: BoundRepository { session, grant },
                    session_id: request.session_id,
                    grant_id: request.grant_id,
                    key: request.id,
                    stop,
                    abort,
                };
                let binding = self.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let _operation_guard = operation_guard;
                    let result = binding.worker_control(authority, operation);
                    #[cfg(feature = "test-support")]
                    if result.is_ok()
                        && let Some(observer) =
                            binding.workers.as_ref().and_then(|host| host.after_launch.as_ref())
                    {
                        observer();
                    }
                    result
                })
                .await
                .map_err(|_| refusal(CONTROL_JOIN_FAILED))?
                .map(RepositoryResult::WorkerControl);
                guard.armed = false;
                return result;
            }
            RepositoryOperation::AgentRun(operation) => {
                stop.checkpoint()?;
                let services = match &self.agent_run_host {
                    Some(host) => host.current()?.0,
                    None => {
                        Arc::clone(self.agent_runs.as_ref().ok_or_else(|| Error::AgentRun {
                            reason: shared_errors::AgentRunError::IsolationUnavailable {
                                required: PERSISTENT_AGENT_RUN_HOST.to_owned(),
                                micro_vm_refusal: None,
                            },
                        })?)
                    }
                };
                let result: AgentRunResult =
                    Box::pin(agent_run_remote::execute(&services, &grant.admission, operation))
                        .await?;
                return Ok(RepositoryResult::AgentRun(result));
            }
            RepositoryOperation::ConflictDispatch {
                operation_id,
                branch_name,
                account_id,
                model_id,
            } => {
                stop.checkpoint()?;
                let (services, store) = match &self.agent_run_host {
                    Some(host) => host.current()?,
                    None => {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::IsolationUnavailable {
                                required: PERSISTENT_CONFLICT_HOST.to_owned(),
                                micro_vm_refusal: None,
                            },
                        });
                    }
                };
                let admission = self.scope.admit(grant.admission.local())?;
                let repository = ConflictAgentAdmission::new(Arc::clone(&self.scope), admission)?;
                let checkpoint = || conflict_dispatch_checkpoint(&session, &operation_guard, &stop);
                let run = Box::pin(conflict_agent::dispatch(
                    store.as_ref(),
                    &services,
                    PausedNodeTarget {
                        repository: &repository,
                        operation_id,
                        branch_name: &branch_name,
                    },
                    account_id,
                    model_id,
                    checkpoint,
                ))
                .await?;
                return Ok(RepositoryResult::ConflictDispatch(run));
            }
            params => RpcRequest { params, ..request },
        };
        refuse_bundle_operation(&request.params)?;
        let key = request.id.value().to_string();
        let _lease = job_lease(
            Arc::clone(&self.lifecycle),
            Arc::clone(&session),
            key.clone(),
            cancellation.clone(),
        )?;
        let job = job_id(&session, &key);
        let _owner = self.track_job(&job, &grant.admission)?;
        let scope = Arc::clone(&self.scope);
        let admission = Arc::clone(&grant.admission);
        let owner = history_owner(&request.session_id, &request.incarnation, &request.grant_id)?;
        let publication_admission = match (&request.params, &source_guard) {
            (
                RepositoryOperation::Transport(TransportOperation::PushSubtree { .. }),
                Some((destination, _)),
            ) => Arc::clone(&destination.grant.admission),
            _ => Arc::clone(&admission),
        };
        let source_scope = Arc::clone(&scope);
        let checkpoint = move || {
            ensure_active(&session)?;
            operation_guard.checkpoint()?;
            if let Some((source, _)) = &source_guard {
                source.checkpoint()?;
                source.grant.admission.with_binding(|| {
                    source_scope.validate_repository_admission(&source.grant.admission)
                })?;
            }
            Ok(())
        };
        let method = request.params.method();
        let pull = matches!(
            &request.params,
            RepositoryOperation::Transport(
                TransportOperation::Pull { .. } | TransportOperation::PullAbortingConflicts { .. },
            )
        );
        let gate =
            Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&self.leases)));
        let future = async {
            match request.params {
                RepositoryOperation::Read(operation) => execute_admitted_read(
                    ReadAuthority::new(scope, admission, owner),
                    &self.scheduler,
                    self.services.clone(),
                    operation,
                    Some(job.clone()),
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                    checkpoint,
                )
                .await
                .map(RepositoryResult::Read),
                RepositoryOperation::ReadInLane { operation, lane } => {
                    execute_admitted_read_in_lane(
                        ReadAuthority::new(scope, admission, owner),
                        &self.scheduler,
                        self.services.clone(),
                        workspace_runtime::reads::LaneReadRequest {
                            operation,
                            job: Some(job.clone()),
                            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                            lane,
                        },
                        checkpoint,
                    )
                    .await
                    .map(RepositoryResult::Read)
                }
                RepositoryOperation::Mutation(operation) => execute_admitted_guarded_mutation(
                    scope,
                    &self.scheduler,
                    admission,
                    gate,
                    workspace_runtime::mutations::AdmittedMutationRequest {
                        operation,
                        job: Some(job.clone()),
                        environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                        submodule_source,
                        data_dir: self.data_dir.path()?.to_path_buf(),
                    },
                    checkpoint,
                )
                .await
                .map(RepositoryResult::Mutation),
                RepositoryOperation::Settings(operation) => {
                    let store = self.settings_store().await?;
                    workspace_runtime::repository_settings::execute_admitted_guarded_set(
                        scope,
                        &self.scheduler,
                        admission,
                        gate,
                        workspace_runtime::repository_settings::AdmittedRepositorySettingsSet {
                            store,
                            operation,
                            job: job.clone(),
                        },
                        checkpoint,
                    )
                    .await
                    .map(RepositoryResult::Settings)
                }
                RepositoryOperation::Transport(operation) => {
                    let credentials = self
                        .transport_credentials
                        .as_ref()
                        .ok_or_else(|| refusal(SESSION_REFUSED))?;
                    execute_admitted_guarded_transport(
                        TransportAuthority::new(
                            scope,
                            admission,
                            Arc::clone(credentials),
                            Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
                            self.data_dir.path()?.to_path_buf(),
                        )
                        .with_publication_admission(publication_admission),
                        &self.scheduler,
                        operation,
                        Some(job.clone()),
                        gate,
                        git_engine::GitEnvironmentPolicy::ScrubInherited,
                        move |_| checkpoint(),
                    )
                    .await
                    .map(RepositoryResult::Transport)
                }
                RepositoryOperation::HostClone(_)
                | RepositoryOperation::LiveControl(_)
                | RepositoryOperation::PreviewMapping
                | RepositoryOperation::RestartWatch
                | RepositoryOperation::IndexProgress { .. }
                | RepositoryOperation::JobProgress(_)
                | RepositoryOperation::JobCancel(_)
                | RepositoryOperation::LeaseControl(_)
                | RepositoryOperation::WorkerControl(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::AgentRun(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::Flow(_)
                | RepositoryOperation::LocalCheck(_)
                | RepositoryOperation::PullRequestSnapshot(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::ConflictDispatch { .. } => Err(refusal(SESSION_REFUSED)),
            }
        };
        cancellable(&self.scheduler, &job, method, pull, cancellation, future).await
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
    let source = git_engine::subtree_source(
        repository,
        remote_url,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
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
    let mut bytes = [0u8; RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| refusal(RANDOM_FAILED))?;
    let mut text = String::with_capacity(RANDOM_BYTES * 2);
    for byte in bytes {
        text.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        text.push(HEX_DIGITS[(byte & 15) as usize] as char);
    }
    Ok(text)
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
