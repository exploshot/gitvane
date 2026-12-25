use std::any::Any;
use std::cell::Cell;
#[cfg(unix)]
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shared_errors::{
    AgentBusRejection, AgentRunError, Error, FlowRejection, RelaySpaceError, Result,
};
use shared_types::agent_runtime::{AgentRunId, RunState};
use shared_types::{
    ConditionalValidatorRecord, LocalCheckDefinition, LocalCheckRun, LocalCheckVerdict,
    LocalCommitOid, LocalPullRequestId, LocalRepositoryIdentity, PrInboxFilter, PrInboxStateScope,
    PrQuery, PrQueryState, ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPage,
    ReviewAnalysisScope, ReviewDensity, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    SetReviewNodesExpandedRequest, ViewerTeams,
};
use shared_types::{DroppedEntityChange, NewDroppedEntityChange};
use tokio::sync::{oneshot, watch};

use crate::StoreHandle;
use crate::durable_blob;
use crate::durable_engine::DurableEngine;
use crate::engine::{Engine, REPOSITORY_CONFIGURATION, RecordKey, Snapshot, WriteSet};
use crate::local_pull_request_projection;
use crate::pr_inbox_filters::{self, SavedPrInboxFilterLoad, SavedPrInboxFilterRecord};
use crate::secure_fs::create_private_directory;
use crate::settings_file::{self, SettingsMigrationReport};
use crate::sql::bus::{
    self, BusClock, StoredBusAck, StoredBusClaim, StoredBusConversationRow, StoredBusDelivery,
    StoredBusMailbox, StoredBusMailboxRevision, StoredBusPageRow, StoredBusReceiptState,
    StoredBusRetentionOutcome, StoredBusRunPrincipal, StoredBusSend, StoredBusSendContext,
    StoredBusSendDecision, StoredBusSendOutcome, StoredBusSendRequest, SystemBusClock,
};
use crate::sql::conditional_validators;
use crate::sql::error::{bounded_value, sql_err, sql_failure};
use crate::sql::filter::{SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::job_budget::{JobKind, measure_job};
use crate::sql::lane_queue::{LaneQueue, LaneRefusal};
use crate::sql::local_checks;
use crate::sql::open::{
    GuiOwnerLock, ReviewSubmissionLock, acquire_gui_owner_lock, acquire_review_submission_lock,
    durable_engine_path, sidecar_path,
};
use crate::sql::presets::PresetSeedOutcome;
use crate::sql::profile_changes::{ProfileChangeFeed, ProfileChangeWatcher};
use crate::sql::provider_account_teams::{self, ProviderAccountTeamRefresh};
use crate::sql::pull_request_cache::{
    self, ProviderAccountRegistration, PullRequestCacheCursor, PullRequestCacheRegistration,
    PullRequestCacheSnapshot, PullRequestCacheTargetCursor, PullRequestCacheTargets,
    RegisteredPullRequestCache,
};
use crate::sql::pull_request_inbox::{
    self, PullRequestInboxListing, PullRequestInboxObservation, PullRequestInboxPageOutcome,
    PullRequestInboxState, PullRequestInboxSweep, PullRequestInboxSweepFinish,
    PullRequestInboxSweepOutcome,
};
use crate::sql::pull_request_inbox_poll::{self, PullRequestInboxPollClaim};
use crate::sql::pull_request_sync::{
    PullRequestPage, PullRequestPageOutcome, PullRequestSyncScope, PullRequestSyncState,
};
use crate::sql::records::{
    DraftCommentRecord, LocalPullRequestProjectionRecord, ProviderAccountRecord,
    ProviderRepositoryListing, ProviderRepositoryRecord, PullRequestRecord,
    RepositoryProviderLinkOutcome, RepositoryProviderLinkRecord, RepositoryRecord,
    ReviewDraftRecord, StoredDraftComment, WorktreeRecord,
};
use crate::sql::repositories::pr_query::{SavedPrViewMatchCount, SavedPrViewMatches};
use crate::sql::repositories::pull_request::HeadReconciliation;
use crate::sql::repositories::review_analysis::{
    self, ReviewComparisonCapture, ReviewPageCache, ReviewPublicationBaseline,
    ReviewPublicationSelector,
};
use crate::sql::stack_group::StackGroup;
use crate::sql::stack_records::{
    StackEdgeRecord, StackImportApplication, StackImportRecord, StackOperationRecord,
    StackOperationStateRecord, StackOperationStepRecord, StackRecord, StackRestackCompletion,
    StackWithImport,
};
use crate::sql::store;
use crate::sql::subjects::STORE_SUBJECT;
use crate::sql::team_spaces::SpaceKey;
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, LocalDirectoryPath, OutboxState, ProviderHost,
    PullRequestInboxBucket, PullRequestState, PullRequestSyncFailure, RecordId, StoredProviderKind,
    StoredStackStepState,
};
pub(crate) use payload::{PayloadBytes, payload_bytes_of};
use shared_types::repository_configuration::RepositoryConfiguration;
use writer_batch::{WriterJob, WriterQueue, batched_job};

pub const WORKER_QUEUE_CAPACITY: u32 = 256;
const READER_POOL_SIZE: usize = 4;
pub const WRITER_BATCH_JOB_LIMIT: usize = 32;
pub const WRITER_BATCH_BYTE_LIMIT: usize = 1024 * 1024;
const READ_QUEUE_CAPACITY: u32 = 256;
const MAINTENANCE_QUEUE_CAPACITY: u32 = 64;
const READER_THREAD_NAME: &str = "ngg-sql-reader";
const WRITER_LANE_COUNT: usize = 2;
const READER_LANE_COUNT: usize = 1;
const READER_LANE: usize = 0;

const WORKER_THREAD_NAME: &str = "ngg-sql-store";
const DISPATCH_OPERATION: &str = "sql_store_dispatch";
const PROFILE_CHANGES_OPERATION: &str = "sql_profile_changes";
const SPAWN_OPERATION: &str = "sql_store_spawn";
const WORKER_STOPPED: &str = "sql store worker is no longer running";
const RESPONSE_LOST: &str = "sql store worker dropped the response channel";
const RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION: &str =
    "sql_store_recover_interrupted_review_draft_submissions";
const RECOVERY_WATCHER_THREAD_NAME: &str = "ngg-review-draft-recovery";
const UNREPRESENTABLE_SWEEP_TIMESTAMP: &str =
    "sweep timestamp is unrepresentable as i64 unix seconds";
const JOB_PANICKED: &str = "sql store job panicked and was contained";
const UNRENDERABLE_PANIC: &str = "panic payload is not renderable as text";
const REVIEW_ANALYSIS_DECODE_OPERATION: &str = "review_analysis_decode";
const RECOVERY_RETRY_INTERVAL: Duration = Duration::from_millis(25);
const _: () = assert!(WORKER_QUEUE_CAPACITY > 0);
const _: () = assert!(WRITER_BATCH_JOB_LIMIT > 2);
const _: () = assert!(READ_QUEUE_CAPACITY > 0);
const _: () = assert!(MAINTENANCE_QUEUE_CAPACITY > 0);
const _: () = assert!(READER_POOL_SIZE > 0);

type Job = Box<dyn FnOnce(&mut WorkerState) + Send>;
type ReadJob = Box<dyn FnOnce(&ReaderState) + Send>;

#[derive(Clone, Copy)]
enum WriterLane {
    Interactive = 0,
    Maintenance = 1,
}

impl WriterLane {
    const fn job_kind(self) -> JobKind {
        match self {
            Self::Interactive => JobKind::Write,
            Self::Maintenance => JobKind::Maintenance,
        }
    }
}

mod gui_bus;
mod payload;
mod provider_sync;
mod repository_records;
mod review;
mod stacks;
mod writer_batch;

struct PoolLifecycle {
    closed: AtomicBool,
}

impl PoolLifecycle {
    fn new() -> Self {
        Self { closed: AtomicBool::new(false) }
    }

    fn ensure_open(&self) -> Result<()> {
        (!self.closed.load(Ordering::SeqCst)).then_some(()).ok_or(Error::StoreClosed)
    }
}

struct ReaderState {
    lifecycle: Arc<PoolLifecycle>,
}

impl ReaderState {
    fn ensure_open(&self) -> Result<()> {
        self.lifecycle.ensure_open()
    }
}

struct WorkerState {
    path: PathBuf,
    gui_owner_lock: Option<GuiOwnerLock>,
    closed: bool,
    lifecycle: Arc<PoolLifecycle>,
}

impl WorkerState {
    fn ensure_open(&self) -> Result<()> {
        self.lifecycle.ensure_open()
    }

    fn close(&mut self) -> Result<()> {
        self.lifecycle.closed.store(true, Ordering::SeqCst);
        self.closed = true;
        self.gui_owner_lock = None;
        Ok(())
    }
}

thread_local! {
    static ON_STORE_WORKER: Cell<bool> = const { Cell::new(false) };
}

type CompanionRightsObserver = Box<dyn Fn() -> Result<()> + Send + Sync>;

type RunStateObserver = Box<dyn Fn(AgentRunId, RunState) -> Result<()> + Send + Sync>;

pub struct SqlStore {
    path: PathBuf,
    settings_migration: SettingsMigrationReport,
    durable: Arc<DurableEngine>,
    writer_lanes: Arc<WriterQueue>,
    read_lane: Arc<LaneQueue<ReadJob, READER_LANE_COUNT>>,
    worker: Option<std::thread::JoinHandle<()>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    recovery_watcher: Option<RecoveryWatcher>,
    bus_enabled: bool,
    review_page_cache: Arc<Mutex<ReviewPageCache>>,
    bus_receipt_changes: watch::Sender<u64>,
    pub(crate) profile_changes: ProfileChangeWatcher,
    multiplan_changes: Arc<tokio::sync::Notify>,
    run_state_observers: Mutex<Vec<RunStateObserver>>,
    companion_rights_observers: Mutex<Vec<CompanionRightsObserver>>,
    issue_cache: OnceLock<Arc<StoreHandle>>,
}

pub struct ProfileChanges {
    revisions: watch::Receiver<u64>,
    store: Arc<SqlStore>,
}

impl ProfileChanges {
    pub async fn changed(&mut self) -> Result<()> {
        self.revisions.changed().await.map_err(sql_err(PROFILE_CHANGES_OPERATION, STORE_SUBJECT))
    }
}

impl Drop for ProfileChanges {
    fn drop(&mut self) {
        self.store.profile_changes.deactivate();
    }
}

pub struct ReviewSubmissionGuard {
    _lock: ReviewSubmissionLock,
}

struct RecoveryWatcher {
    stopped: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl RecoveryWatcher {
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

pub struct FileGuard {
    #[cfg(unix)]
    _lock: std::os::fd::OwnedFd,
}

pub struct FlowExecutionDriverLock {
    #[cfg(unix)]
    _file: FlowExecutionFileLock,
}

pub struct FlowExecutionDecisionLock {
    #[cfg(unix)]
    _file: FlowExecutionFileLock,
}

const FLOW_EXECUTION_DRIVER_LOCK_OPERATION: &str = "sql_flow_execution_driver_lock";
const FLOW_EXECUTION_DECISION_LOCK_OPERATION: &str = "sql_flow_execution_decision_lock";
#[cfg(unix)]
const FLOW_EXECUTION_WAIT_THREAD_NAME: &str = "ngg-flow-lock-wait";
#[cfg(unix)]
static FLOW_EXECUTION_LOCK_COORDINATOR: OnceLock<FlowExecutionLockCoordinator> = OnceLock::new();
#[cfg(unix)]
struct FlowExecutionLockCoordinator {
    state: Mutex<FlowExecutionLockCoordinatorState>,
}
#[cfg(unix)]
struct FlowExecutionLockCoordinatorState {
    waits: HashMap<PathBuf, FlowExecutionLockWaitState>,
}
#[cfg(unix)]
struct FlowExecutionLockWaitState {
    running: bool,
    waiters: VecDeque<oneshot::Sender<std::result::Result<std::os::fd::OwnedFd, String>>>,
}
#[cfg(unix)]
struct FlowExecutionFileLock {
    lock: Option<std::os::fd::OwnedFd>,
}
#[cfg(not(unix))]
struct FlowExecutionFileLock;
#[cfg(unix)]
impl Drop for FlowExecutionFileLock {
    fn drop(&mut self) {
        release_flow_execution_file_lock(&self.lock);
        drop(self.lock.take());
    }
}
#[cfg(unix)]
fn release_flow_execution_file_lock(lock: &Option<std::os::fd::OwnedFd>) {
    if let Some(lock) = lock
        && rustix::fs::flock(lock, rustix::fs::FlockOperation::Unlock).is_err()
    {
        std::process::abort();
    }
}

#[cfg(unix)]
const FLOW_EXECUTION_DRIVER_LOCK_PREFIX: &str = "-flow-execution-";
const FLOW_EXECUTION_DRIVER_LOCK_SUFFIX: &str = ".lock";
const FLOW_EXECUTION_DECISION_LOCK_SUFFIX: &str = "-decision.lock";

#[cfg(unix)]
fn flow_execution_lock_path(path: &Path, id: AgentRunId, suffix: &str) -> PathBuf {
    sidecar_path(path, &format!("{FLOW_EXECUTION_DRIVER_LOCK_PREFIX}{}{suffix}", id.to_hex()))
}

#[cfg(unix)]
fn flow_execution_lock_coordinator() -> &'static FlowExecutionLockCoordinator {
    FLOW_EXECUTION_LOCK_COORDINATOR.get_or_init(|| FlowExecutionLockCoordinator {
        state: Mutex::new(FlowExecutionLockCoordinatorState { waits: HashMap::new() }),
    })
}

#[cfg(unix)]
fn try_acquire_flow_execution_file_lock(
    lock_path: &Path,
    operation: &'static str,
) -> Result<Option<std::os::fd::OwnedFd>> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    crate::secure_fs::create_private_file(lock_path)?;
    let lock = open(lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(operation, STORE_SUBJECT))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(lock)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(sql_err(operation, STORE_SUBJECT)(error)),
    }
}

#[cfg(unix)]
fn acquire_flow_execution_file_lock(
    path: &Path,
    id: AgentRunId,
    suffix: &str,
    operation: &'static str,
) -> Result<Option<FlowExecutionFileLock>> {
    let lock_path = flow_execution_lock_path(path, id, suffix);
    try_acquire_flow_execution_file_lock(&lock_path, operation)
        .map(|lock| lock.map(|lock| FlowExecutionFileLock { lock: Some(lock) }))
}

#[cfg(unix)]
fn acquire_flow_execution_driver_lock(
    path: &Path,
    id: AgentRunId,
) -> Result<Option<FlowExecutionDriverLock>> {
    acquire_flow_execution_file_lock(
        path,
        id,
        FLOW_EXECUTION_DRIVER_LOCK_SUFFIX,
        FLOW_EXECUTION_DRIVER_LOCK_OPERATION,
    )
    .map(|lock| lock.map(|file| FlowExecutionDriverLock { _file: file }))
}

#[cfg(unix)]
fn acquire_flow_execution_decision_lock(
    path: &Path,
    id: AgentRunId,
) -> Result<Option<FlowExecutionDecisionLock>> {
    acquire_flow_execution_file_lock(
        path,
        id,
        FLOW_EXECUTION_DECISION_LOCK_SUFFIX,
        FLOW_EXECUTION_DECISION_LOCK_OPERATION,
    )
    .map(|lock| lock.map(|file| FlowExecutionDecisionLock { _file: file }))
}

#[cfg(not(unix))]
fn acquire_flow_execution_driver_lock(
    _path: &Path,
    _id: AgentRunId,
) -> Result<Option<FlowExecutionDriverLock>> {
    Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
}

#[cfg(not(unix))]
fn acquire_flow_execution_decision_lock(
    _path: &Path,
    _id: AgentRunId,
) -> Result<Option<FlowExecutionDecisionLock>> {
    Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
}

const PROVIDER_REPOSITORY_LOCK_OPERATION: &str = "sql_provider_repository_lock";
const PROVIDER_REPOSITORY_LOCK_PREFIX: &str = "-provider-repository-";
const SPACE_LOCK_OPERATION: &str = "space_lock";
const SPACE_LOCK_PREFIX: &str = "-space-";
const SPACE_LOCK_ATTEMPTS: usize = 100;
const SPACE_LOCK_RETRY: Duration = Duration::from_millis(100);
const FILE_LOCK_OPERATION: &str = "file_lock";
const FILE_LOCK_SUFFIX: &str = ".lock";
#[cfg(not(unix))]
const FILE_LOCK_UNSUPPORTED: &str = "cross-process locking requires unix";

#[cfg(unix)]
fn open_lock_file(
    path: &Path,
    name: &str,
    operation: &'static str,
) -> Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open};

    let lock_path = sidecar_path(path, &format!("{name}{FILE_LOCK_SUFFIX}"));
    crate::secure_fs::create_private_file(&lock_path)?;
    open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(operation, STORE_SUBJECT))
}

#[cfg(unix)]
fn acquire_file_guard(path: &Path, name: &str, operation: &'static str) -> Result<FileGuard> {
    use rustix::fs::{FlockOperation, flock};

    let lock = open_lock_file(path, name, operation)?;
    flock(&lock, FlockOperation::LockExclusive).map_err(sql_err(operation, STORE_SUBJECT))?;
    Ok(FileGuard { _lock: lock })
}

#[cfg(unix)]
fn try_file_guard(path: &Path, name: &str, operation: &'static str) -> Result<Option<FileGuard>> {
    use rustix::fs::{FlockOperation, flock};

    let lock = open_lock_file(path, name, operation)?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(FileGuard { _lock: lock })),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(sql_err(operation, STORE_SUBJECT)(error)),
    }
}

#[cfg(not(unix))]
fn try_file_guard(_path: &Path, _name: &str, operation: &'static str) -> Result<Option<FileGuard>> {
    Err(sql_failure(operation, STORE_SUBJECT, FILE_LOCK_UNSUPPORTED.to_owned()))
}

#[cfg(not(unix))]
fn acquire_file_guard(_path: &Path, _name: &str, operation: &'static str) -> Result<FileGuard> {
    Err(sql_failure(operation, STORE_SUBJECT, FILE_LOCK_UNSUPPORTED.to_owned()))
}

#[cfg(unix)]
fn run_flow_execution_lock_wait(
    lock_path: PathBuf,
    operation: &'static str,
    coordinator: &'static FlowExecutionLockCoordinator,
) {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    loop {
        let acquired = (|| -> Result<std::os::fd::OwnedFd> {
            crate::secure_fs::create_private_file(&lock_path)?;
            let lock =
                open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
                    .map_err(sql_err(operation, STORE_SUBJECT))?;
            flock(&lock, FlockOperation::LockExclusive)
                .map_err(sql_err(operation, STORE_SUBJECT))?;
            Ok(lock)
        })();
        let mut state = match coordinator.state.lock() {
            Ok(state) => state,
            Err(_) => std::process::abort(),
        };
        let Some(wait) = state.waits.get_mut(&lock_path) else {
            std::process::abort();
        };
        match acquired {
            Ok(mut lock) => {
                while let Some(waiter) = wait.waiters.pop_front() {
                    match waiter.send(Ok(lock)) {
                        Ok(()) => break,
                        Err(Ok(returned)) => lock = returned,
                        Err(Err(_)) => std::process::abort(),
                    }
                }
                wait.waiters.retain(|waiter| !waiter.is_closed());
                if !wait.waiters.is_empty() {
                    continue;
                }
            }
            Err(error) => {
                let message = error.to_string();
                for waiter in wait.waiters.drain(..) {
                    let _cancelled = waiter.send(Err(message.clone()));
                }
            }
        }
        state.waits.remove(&lock_path);
        return;
    }
}

#[cfg(unix)]
async fn wait_for_flow_execution_lock<T: Send + 'static>(
    path: PathBuf,
    id: AgentRunId,
    suffix: &str,
    operation: &'static str,
    acquire: fn(&Path, AgentRunId) -> Result<Option<T>>,
    wrap: fn(FlowExecutionFileLock) -> T,
) -> Result<T> {
    let lock_path = flow_execution_lock_path(&path, id, suffix);
    if let Some(lock) = acquire(&path, id)? {
        return Ok(lock);
    }
    let coordinator = flow_execution_lock_coordinator();
    let (sender, receiver) = oneshot::channel();
    {
        let mut state = coordinator.state.lock().map_err(sql_err(operation, STORE_SUBJECT))?;
        let wait = state.waits.entry(lock_path.clone()).or_insert_with(|| {
            FlowExecutionLockWaitState { running: false, waiters: VecDeque::new() }
        });
        wait.waiters.retain(|waiter| !waiter.is_closed());
        wait.waiters.push_back(sender);
        if !wait.running {
            let thread_path = lock_path.clone();
            let started = std::thread::Builder::new()
                .name(FLOW_EXECUTION_WAIT_THREAD_NAME.to_owned())
                .spawn(move || run_flow_execution_lock_wait(thread_path, operation, coordinator));
            match started {
                Ok(_worker) => wait.running = true,
                Err(error) => {
                    wait.waiters.pop_back();
                    if wait.waiters.is_empty() {
                        state.waits.remove(&lock_path);
                    }
                    return Err(sql_err(operation, STORE_SUBJECT)(error));
                }
            }
        }
    }
    let lock = receiver
        .await
        .map_err(sql_err(operation, STORE_SUBJECT))?
        .map_err(|message| sql_failure(operation, STORE_SUBJECT, message))?;
    Ok(wrap(FlowExecutionFileLock { lock: Some(lock) }))
}

#[cfg(not(unix))]
async fn wait_for_flow_execution_lock<T: Send + 'static>(
    path: PathBuf,
    id: AgentRunId,
    _suffix: &str,
    _operation: &'static str,
    acquire: fn(&Path, AgentRunId) -> Result<Option<T>>,
    _wrap: fn(FlowExecutionFileLock) -> T,
) -> Result<T> {
    acquire(&path, id)?.ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
}

impl SqlStore {
    pub fn multiplan_changes(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.multiplan_changes)
    }

    pub fn attach_issue_cache(&self, cache: Arc<StoreHandle>) -> Result<()> {
        self.issue_cache.set(cache).map_err(|_| Error::IssueCacheAlreadyAttached)
    }

    pub fn reconcile_issue_cache(&self) -> Result<crate::Reconciliation> {
        crate::issue_cache_store::reconcile(self, &*self.issue_cache()?)
    }

    pub(crate) fn purge_issue_cache(&self, connection_id: &str) -> Result<()> {
        self.issue_cache.get().map_or(Ok(()), |cache| {
            crate::issue_cache_store::purge_connection(cache, connection_id)
        })
    }

    pub(crate) fn issue_cache(&self) -> Result<Arc<StoreHandle>> {
        self.issue_cache.get().map(Arc::clone).ok_or(Error::IssueCacheUnavailable)
    }

    pub(crate) fn durable(&self) -> &DurableEngine {
        &self.durable
    }

    pub(crate) fn durable_handle(&self) -> Arc<DurableEngine> {
        Arc::clone(&self.durable)
    }

    pub fn try_lock_flow_execution_decision(
        &self,
        id: &str,
    ) -> Result<Option<FlowExecutionDecisionLock>> {
        let id = AgentRunId::try_from(id.to_owned())
            .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
        acquire_flow_execution_decision_lock(&self.path, id)
    }

    pub async fn wait_for_flow_execution_decision_lock(
        &self,
        id: String,
    ) -> Result<FlowExecutionDecisionLock> {
        let id = AgentRunId::try_from(id)
            .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
        wait_for_flow_execution_lock(
            self.path.clone(),
            id,
            FLOW_EXECUTION_DECISION_LOCK_SUFFIX,
            FLOW_EXECUTION_DECISION_LOCK_OPERATION,
            acquire_flow_execution_decision_lock,
            |_file| FlowExecutionDecisionLock {
                #[cfg(unix)]
                _file,
            },
        )
        .await
    }

    pub fn try_lock_flow_execution_driver(
        &self,
        id: &str,
    ) -> Result<Option<FlowExecutionDriverLock>> {
        let id = AgentRunId::try_from(id.to_owned())
            .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
        acquire_flow_execution_driver_lock(&self.path, id)
    }

    pub async fn wait_for_flow_execution_driver_lock(
        &self,
        id: String,
    ) -> Result<FlowExecutionDriverLock> {
        let id = AgentRunId::try_from(id)
            .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
        wait_for_flow_execution_lock(
            self.path.clone(),
            id,
            FLOW_EXECUTION_DRIVER_LOCK_SUFFIX,
            FLOW_EXECUTION_DRIVER_LOCK_OPERATION,
            acquire_flow_execution_driver_lock,
            |_file| FlowExecutionDriverLock {
                #[cfg(unix)]
                _file,
            },
        )
        .await
    }

    pub async fn lock_provider_repository(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<FileGuard> {
        let name = format!("{PROVIDER_REPOSITORY_LOCK_PREFIX}{}", provider_repository_id.as_str());
        self.lock_file(move |path| {
            acquire_file_guard(path, &name, PROVIDER_REPOSITORY_LOCK_OPERATION)
        })
        .await
    }

    pub async fn lock_space(&self, space: &SpaceKey) -> Result<FileGuard> {
        let name = format!("{SPACE_LOCK_PREFIX}{:032x}", u128::from_be_bytes(*space));
        for _ in 0..SPACE_LOCK_ATTEMPTS {
            let name = name.clone();
            let guard = self
                .lock_file(move |path| try_file_guard(path, &name, SPACE_LOCK_OPERATION))
                .await?;
            if let Some(guard) = guard {
                return Ok(guard);
            }
            tokio::time::sleep(SPACE_LOCK_RETRY).await;
        }
        Err(Error::RelaySpace { reason: RelaySpaceError::Busy })
    }

    async fn lock_file<T: Send + 'static>(
        &self,
        lock: impl FnOnce(&Path) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || lock(&path))
            .await
            .map_err(|error| sql_failure(FILE_LOCK_OPERATION, STORE_SUBJECT, error.to_string()))?
    }
}

pub struct GuiBusStore {
    store: Arc<SqlStore>,
    clock: Arc<dyn BusClock>,
}

pub fn contain_job_panic<T, F>(work: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(outcome) => outcome,
        Err(payload) => Err(sql_failure(
            DISPATCH_OPERATION,
            STORE_SUBJECT,
            format!("{JOB_PANICKED}: {}", panic_detail(payload)),
        )),
    }
}

fn panic_detail(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        return bounded_value(message);
    }
    if let Some(message) = payload.downcast_ref::<String>() {
        return bounded_value(message);
    }
    UNRENDERABLE_PANIC.to_string()
}

pub fn open_app_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    create_private_directory(app_data_dir)?;
    crate::sql::network_mount::ensure_local_filesystem(app_data_dir)?;
    let path = durable_engine_path(app_data_dir);
    let gui_owner_lock = acquire_gui_owner_lock(&path)?;
    let mut sql_store = start_store(path, Some(gui_owner_lock))?;
    let deferred_recovery = match acquire_review_submission_lock(&sql_store.path, true) {
        Ok(_submission_lock) => {
            let durable = sql_store.durable_handle();
            if store::has_interrupted_review_draft_submissions(&durable.snapshot()?)? {
                store::recover_interrupted_review_draft_submissions(
                    &durable,
                    recovery_timestamp()?,
                )?;
            }
            false
        }
        Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => true,
        Err(error) => return Err(error),
    };
    if deferred_recovery {
        sql_store.recovery_watcher = Some(start_recovery_watcher(&sql_store)?);
    }
    Ok(sql_store)
}

fn recovery_timestamp() -> Result<i64> {
    let swept_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(sql_err(RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION, STORE_SUBJECT))?;
    i64::try_from(swept_at.as_secs()).map_err(|_| {
        sql_failure(
            RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION,
            STORE_SUBJECT,
            UNREPRESENTABLE_SWEEP_TIMESTAMP.to_string(),
        )
    })
}

fn start_recovery_watcher(sql_store: &SqlStore) -> Result<RecoveryWatcher> {
    let writer_lanes = Arc::clone(&sql_store.writer_lanes);
    let path = sql_store.path.clone();
    let durable = sql_store.durable_handle();
    let stopped = Arc::new(AtomicBool::new(false));
    let watcher_stopped = Arc::clone(&stopped);
    let (status_sender, _) = watch::channel(Ok(false));
    let worker = std::thread::Builder::new()
        .name(RECOVERY_WATCHER_THREAD_NAME.to_string())
        .spawn(move || {
            while !watcher_stopped.load(Ordering::SeqCst) {
                match acquire_review_submission_lock(&path, true) {
                    Ok(lock) => {
                        let job_stopped = Arc::clone(&watcher_stopped);
                        let job_durable = Arc::clone(&durable);
                        let (responder, response) = std::sync::mpsc::sync_channel(1);
                        let job: Job = Box::new(move |state| {
                            let result = if !job_stopped.load(Ordering::SeqCst) && !state.closed {
                                recovery_timestamp()
                                    .and_then(|swept_at| {
                                        store::recover_interrupted_review_draft_submissions(
                                            &job_durable,
                                            swept_at,
                                        )
                                    })
                                    .map(|_| true)
                            } else {
                                Ok(false)
                            };
                            drop(responder.send(result));
                            drop(lock);
                        });
                        match writer_lanes
                            .push(WriterLane::Interactive as usize, WriterJob::exclusive(job))
                        {
                            Ok(()) => {}
                            Err(LaneRefusal::Saturated { .. }) => {
                                std::thread::sleep(RECOVERY_RETRY_INTERVAL);
                                continue;
                            }
                            Err(LaneRefusal::Closed) => {
                                drop(status_sender.send_replace(Err(sql_failure(
                                    DISPATCH_OPERATION,
                                    STORE_SUBJECT,
                                    WORKER_STOPPED.to_string(),
                                ))));
                                return;
                            }
                        }
                        match response.recv() {
                            Ok(Ok(recovered)) => {
                                drop(status_sender.send_replace(Ok(recovered)));
                                return;
                            }
                            Ok(Err(error)) => {
                                drop(status_sender.send_replace(Err(error)));
                            }
                            Err(error) => {
                                drop(status_sender.send_replace(Err(sql_failure(
                                    RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION,
                                    STORE_SUBJECT,
                                    error.to_string(),
                                ))));
                                return;
                            }
                        }
                    }
                    Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => {}
                    Err(error) => {
                        drop(status_sender.send_replace(Err(error)));
                    }
                }
                std::thread::sleep(RECOVERY_RETRY_INTERVAL);
            }
        })
        .map_err(sql_err(SPAWN_OPERATION, STORE_SUBJECT))?;
    Ok(RecoveryWatcher { stopped, worker: Some(worker) })
}

pub fn open_peer_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    create_private_directory(app_data_dir)?;
    crate::sql::network_mount::ensure_local_filesystem(app_data_dir)?;
    start_store(durable_engine_path(app_data_dir), None)
}

pub fn open_cli_bus_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    let mut store = open_peer_sql_store(app_data_dir)?;
    store.bus_enabled = true;
    Ok(store)
}

fn start_store(path: PathBuf, gui_owner_lock: Option<GuiOwnerLock>) -> Result<SqlStore> {
    crate::secure_fs::create_private_file(&path)?;
    let durable = Arc::new(DurableEngine::open(&path)?);
    let writer_lanes =
        Arc::new(LaneQueue::new([WORKER_QUEUE_CAPACITY, MAINTENANCE_QUEUE_CAPACITY]));
    let read_lane = Arc::new(LaneQueue::new([READ_QUEUE_CAPACITY]));
    let lifecycle = Arc::new(PoolLifecycle::new());
    let (bus_receipt_changes, _) = watch::channel(0);
    let bus_enabled = gui_owner_lock.is_some();
    let worker = spawn_worker(
        Arc::clone(&writer_lanes),
        WorkerState {
            path: path.clone(),
            gui_owner_lock,
            closed: false,
            lifecycle: Arc::clone(&lifecycle),
        },
    )?;
    let readers = spawn_readers(&read_lane, &lifecycle)?;
    let profile_changes = ProfileChangeWatcher::new(Arc::clone(&durable));
    let mut store = SqlStore {
        path,
        durable,
        writer_lanes,
        read_lane,
        worker: Some(worker),
        readers,
        recovery_watcher: None,
        bus_enabled,
        review_page_cache: Arc::new(Mutex::new(ReviewPageCache::default())),
        bus_receipt_changes,
        profile_changes,
        multiplan_changes: Arc::default(),
        run_state_observers: Mutex::new(Vec::new()),
        companion_rights_observers: Mutex::new(Vec::new()),
        issue_cache: OnceLock::new(),
        settings_migration: SettingsMigrationReport::default(),
    };
    store.settings_migration = settings_file::migrate_records(&store);
    Ok(store)
}

fn spawn_worker(
    writer_lanes: Arc<WriterQueue>,
    mut state: WorkerState,
) -> Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(WORKER_THREAD_NAME.to_string())
        .spawn(move || {
            ON_STORE_WORKER.set(true);
            writer_batch::run_writer_loop(&writer_lanes, &mut state);
        })
        .map_err(sql_err(SPAWN_OPERATION, STORE_SUBJECT))
}

fn spawn_readers(
    read_lane: &Arc<LaneQueue<ReadJob, READER_LANE_COUNT>>,
    lifecycle: &Arc<PoolLifecycle>,
) -> Result<Vec<std::thread::JoinHandle<()>>> {
    (0..READER_POOL_SIZE)
        .map(|_| {
            let read_lane = Arc::clone(read_lane);
            let state = ReaderState { lifecycle: Arc::clone(lifecycle) };
            std::thread::Builder::new()
                .name(READER_THREAD_NAME.to_string())
                .spawn(move || {
                    ON_STORE_WORKER.set(true);
                    while let Some(job) = read_lane.pop() {
                        job(&state);
                    }
                })
                .map_err(sql_err(SPAWN_OPERATION, STORE_SUBJECT))
        })
        .collect()
}

impl Drop for SqlStore {
    fn drop(&mut self) {
        if let Some(watcher) = &mut self.recovery_watcher {
            watcher.stop();
            if let Some(worker) = watcher.worker.take()
                && self.worker.as_ref().map(|worker| worker.thread().id())
                    != Some(std::thread::current().id())
            {
                drop(worker.join());
            }
        }
        drop(self.profile_changes.join());
        drop(self.durable.close());
        self.writer_lanes.close();
        self.read_lane.close();
        for reader in self.readers.drain(..) {
            if reader.thread().id() != std::thread::current().id() {
                drop(reader.join());
            }
        }
        if let Some(worker) = self.worker.take()
            && worker.thread().id() != std::thread::current().id()
        {
            drop(worker.join());
        }
    }
}

impl SqlStore {
    pub fn database_path(&self) -> &Path {
        &self.path
    }

    pub fn settings_migration_report(&self) -> &SettingsMigrationReport {
        &self.settings_migration
    }

    pub fn provider_refresh_lock(&self) -> crate::ProviderRefreshLock {
        crate::ProviderRefreshLock::new(self.path.clone())
    }

    pub fn pull_request_inbox_lock(&self) -> crate::PullRequestInboxLock {
        crate::PullRequestInboxLock::new(self.path.clone())
    }

    pub fn profile_change_feed(self: &Arc<Self>) -> ProfileChangeFeed {
        ProfileChangeFeed::open(Arc::clone(self))
    }

    pub fn profile_changes(&self) -> watch::Receiver<u64> {
        self.profile_changes.changes()
    }

    pub fn follow_profile_changes(self: &Arc<Self>) -> ProfileChanges {
        self.profile_changes.activate();
        ProfileChanges { revisions: self.profile_changes(), store: Arc::clone(self) }
    }

    pub fn profile_change_status(&self) -> watch::Receiver<Result<()>> {
        self.profile_changes.status()
    }

    pub fn observe_companion_rights(
        &self,
        observer: impl Fn() -> Result<()> + Send + Sync + 'static,
    ) -> Result<()> {
        self.companion_rights_observers
            .lock()
            .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?
            .push(Box::new(observer));
        Ok(())
    }

    pub(crate) fn publish_companion_rights(&self) {
        match self.companion_rights_observers.lock() {
            Ok(observers) => {
                for observer in observers.iter() {
                    if let Err(error) = observer() {
                        eprintln!("sql companion rights notification failed after commit: {error}");
                    }
                }
            }
            Err(error) => {
                eprintln!("sql companion rights notification lock failed after commit: {error}");
            }
        }
    }

    pub fn observe_run_states(
        &self,
        observer: impl Fn(AgentRunId, RunState) -> Result<()> + Send + Sync + 'static,
    ) -> Result<()> {
        self.run_state_observers()?.push(Box::new(observer));
        Ok(())
    }

    pub(crate) fn publish_run_state(&self, run_id: AgentRunId, state: RunState) -> Result<()> {
        self.run_state_observers()?.iter().try_for_each(|observer| observer(run_id, state))
    }

    fn run_state_observers(&self) -> Result<MutexGuard<'_, Vec<RunStateObserver>>> {
        self.run_state_observers
            .lock()
            .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })
    }

    pub(crate) fn notify_bus_receipt_changes(&self) -> Result<()> {
        if self.bus_receipt_changes.send_if_modified(|revision| {
            if let Some(next) = revision.checked_add(1) {
                *revision = next;
                true
            } else {
                false
            }
        }) {
            Ok(())
        } else {
            Err(sql_failure(
                DISPATCH_OPERATION,
                STORE_SUBJECT,
                "bus receipt revision exhausted".to_owned(),
            ))
        }
    }

    pub fn bus(self: &Arc<Self>) -> Result<GuiBusStore> {
        if !self.bus_enabled {
            return Err(Error::AgentBus {
                reason: shared_errors::AgentBusRejection::StorageUnavailable,
            });
        }
        Ok(GuiBusStore { store: Arc::clone(self), clock: Arc::new(SystemBusClock) })
    }

    pub(crate) async fn read_snapshot<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Snapshot) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.read(move || work(&durable.snapshot()?)).await
    }

    async fn read_engine<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Engine) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.read(move || durable.with_engine(work)).await
    }

    async fn write_engine<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Engine) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.write(payload, move || durable.with_engine(work)).await
    }

    async fn maintenance_engine<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Engine) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.maintenance(payload, move || durable.with_engine(work)).await
    }

    async fn commit_snapshot<T, F>(&self, payload: PayloadBytes, stage: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnMut(&Snapshot, &mut WriteSet) -> Result<T> + Send + 'static,
    {
        self.write_durable(payload, move |durable| durable.update(stage)).await
    }

    async fn write_durable<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&DurableEngine) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.write(payload, move || work(&durable)).await
    }

    async fn maintenance_durable<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&DurableEngine) -> Result<T> + Send + 'static,
    {
        let durable = self.durable_handle();
        self.maintenance(payload, move || work(&durable)).await
    }

    pub(crate) async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let (responder, response) = oneshot::channel::<Result<T>>();
        self.dispatch_read(Box::new(move |state| {
            let outcome = measure_job(JobKind::Read, std::any::type_name::<F>(), || {
                contain_job_panic(|| {
                    state.ensure_open()?;
                    work()
                })
            });
            drop(responder.send(outcome));
        }))?;
        Self::await_response(response).await
    }

    pub(crate) async fn write<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        self.run_batched_writer(
            WriterLane::Interactive,
            std::any::type_name::<F>(),
            payload.with_environment(&work),
            work,
        )
        .await
    }

    pub(crate) async fn maintenance<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        self.run_batched_writer(
            WriterLane::Maintenance,
            std::any::type_name::<F>(),
            payload.with_environment(&work),
            work,
        )
        .await
    }

    pub(crate) fn read_blocking<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        forbid_worker_reentry()?;
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        self.dispatch_read(Box::new(move |state| {
            let outcome = measure_job(JobKind::Read, std::any::type_name::<F>(), || {
                contain_job_panic(|| {
                    state.ensure_open()?;
                    work()
                })
            });
            drop(responder.send(outcome));
        }))?;
        Self::receive_blocking(&response)
    }

    pub(crate) fn write_blocking<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        self.run_writer_blocking(WriterLane::Interactive, payload.with_environment(&work), work)
    }

    pub(crate) fn exclusive_write_blocking<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        forbid_worker_reentry()?;
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        let lane = WriterLane::Interactive;
        self.dispatch_write(
            lane,
            WriterJob::exclusive(Box::new(move |state| {
                let outcome = measure_job(lane.job_kind(), std::any::type_name::<F>(), || {
                    contain_job_panic(|| {
                        state.ensure_open()?;
                        work()
                    })
                });
                drop(responder.send(outcome));
            })),
        )?;
        Self::receive_blocking(&response)
    }

    pub(crate) fn maintenance_blocking<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        self.run_writer_blocking(WriterLane::Maintenance, payload.with_environment(&work), work)
    }

    fn run_writer_blocking<T, F>(
        &self,
        lane: WriterLane,
        payload_bytes: usize,
        work: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        forbid_worker_reentry()?;
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        self.dispatch_write(
            lane,
            batched_job(
                lane.job_kind(),
                std::any::type_name::<F>(),
                payload_bytes,
                work,
                move |outcome| drop(responder.send(outcome)),
            ),
        )?;
        Self::receive_blocking(&response)
    }

    fn receive_blocking<T>(response: &std::sync::mpsc::Receiver<Result<T>>) -> Result<T> {
        response
            .recv()
            .map_err(|_| sql_failure(DISPATCH_OPERATION, STORE_SUBJECT, RESPONSE_LOST.to_owned()))?
    }

    async fn with_writer_state<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut WorkerState) -> Result<T> + Send + 'static,
    {
        self.run_writer(WriterLane::Interactive, std::any::type_name::<F>(), work).await
    }

    async fn run_batched_writer<T, F>(
        &self,
        lane: WriterLane,
        operation: &'static str,
        payload_bytes: usize,
        work: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let (responder, response) = oneshot::channel::<Result<T>>();
        self.dispatch_write(
            lane,
            batched_job(lane.job_kind(), operation, payload_bytes, work, move |outcome| {
                drop(responder.send(outcome))
            }),
        )?;
        Self::await_response(response).await
    }

    async fn run_writer<T, F>(
        &self,
        lane: WriterLane,
        operation: &'static str,
        work: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut WorkerState) -> Result<T> + Send + 'static,
    {
        let (responder, response) = oneshot::channel::<Result<T>>();
        self.dispatch_write(
            lane,
            WriterJob::exclusive(Box::new(move |state| {
                let outcome =
                    measure_job(lane.job_kind(), operation, || contain_job_panic(|| work(state)));
                drop(responder.send(outcome));
            })),
        )?;
        Self::await_response(response).await
    }

    async fn await_response<T>(response: oneshot::Receiver<Result<T>>) -> Result<T> {
        match response.await {
            Ok(outcome) => outcome,
            Err(_) => {
                Err(sql_failure(DISPATCH_OPERATION, STORE_SUBJECT, RESPONSE_LOST.to_string()))
            }
        }
    }

    fn dispatch_write(&self, lane: WriterLane, job: WriterJob) -> Result<()> {
        self.writer_lanes.push(lane as usize, job).map_err(refused)
    }

    fn dispatch_read(&self, job: ReadJob) -> Result<()> {
        self.read_lane.push(READER_LANE, job).map_err(refused)
    }
}

fn refused(refusal: LaneRefusal) -> Error {
    match refusal {
        LaneRefusal::Saturated { queued, capacity } => {
            Error::SchedulerSaturated { queued, capacity }
        }
        LaneRefusal::Closed => {
            sql_failure(DISPATCH_OPERATION, STORE_SUBJECT, WORKER_STOPPED.to_string())
        }
    }
}

fn forbid_worker_reentry() -> Result<()> {
    if ON_STORE_WORKER.get() {
        return Err(sql_failure(
            DISPATCH_OPERATION,
            STORE_SUBJECT,
            "synchronous SQL worker reentry is forbidden".to_owned(),
        ));
    }
    Ok(())
}
