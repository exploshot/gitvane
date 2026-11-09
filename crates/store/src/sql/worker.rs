use std::any::Any;
use std::cell::Cell;
#[cfg(unix)]
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::Condvar;
#[cfg(feature = "test-support")]
use std::sync::atomic::AtomicU64;
#[cfg(all(unix, feature = "test-support"))]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(feature = "test-support")]
use diesel::connection::InstrumentationEvent;
use diesel::prelude::*;
use shared_errors::{AgentBusRejection, Error, FlowRejection, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ConditionalValidatorRecord, LocalCheckDefinition, LocalCheckRun, LocalCheckVerdict,
    LocalCommitOid, LocalPullRequestId, LocalRepositoryIdentity, PrInboxFilter, PrQuery,
    ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisPage, ReviewAnalysisScope,
    ReviewDensity, SetReviewDensityRequest, SetReviewNodeExpandedRequest,
    SetReviewNodesExpandedRequest, ViewerTeams,
};
use shared_types::{DroppedEntityChange, NewDroppedEntityChange};
use tokio::sync::{oneshot, watch};

use crate::durable_blob;
use crate::durable_engine::DurableEngine;
use crate::engine::{REPOSITORY_CONFIGURATION, RecordKey};
#[cfg(feature = "test-support")]
use crate::engine::{WORKSPACE_SESSION, WriteSet};
use crate::local_pull_request_projection;
use crate::pr_inbox_filters::{
    self, PrInboxLastUsedFilterRecord, SavedPrInboxFilterLoad, SavedPrInboxFilterRecord,
};
use crate::secure_fs::{
    create_private_directory, create_private_staging_file, restrict_existing_sqlite_file,
};
use crate::sql::backup::{RestoreCandidate, backup_to};
use crate::sql::bus::{
    self, BusClock, StoredBusAck, StoredBusClaim, StoredBusConversationRow, StoredBusDelivery,
    StoredBusMailbox, StoredBusMailboxRevision, StoredBusPageRow, StoredBusReceiptState,
    StoredBusRetentionOutcome, StoredBusRunPrincipal, StoredBusSend, StoredBusSendContext,
    StoredBusSendDecision, StoredBusSendOutcome, StoredBusSendRequest, SystemBusClock,
};
use crate::sql::conditional_validators;
use crate::sql::connection::{SQL_READER_POOL_SIZE, checkpoint, establish, establish_reader};
use crate::sql::database_identity::DatabaseWitness;
use crate::sql::error::{bounded_value, sql_err, sql_failure};
use crate::sql::filter::{SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::job_budget::{JobBudgetLog, JobKind};
use crate::sql::lane_queue::{LaneQueue, LaneRefusal};
use crate::sql::local_checks;
use crate::sql::migrate::{apply_migrations, apply_peer_migrations};
use crate::sql::open::{
    GuiOwnerLock, MigrationLockMode, ReviewSubmissionLock, acquire_gui_owner_lock,
    acquire_review_submission_lock, open_migrated_witnessed, restrict_sidecars, sidecar_path,
    sql_database_path, with_migration_lock, with_migration_lock_mode,
};
use crate::sql::presets::PresetSeedOutcome;
use crate::sql::profile_changes::ProfileChangeWatcher;
use crate::sql::provider_account_teams::{self, ProviderAccountTeamRefresh};
use crate::sql::pull_request_cache::{
    self, ProviderAccountRegistration, PullRequestCacheCursor, PullRequestCacheRegistration,
    PullRequestCacheSnapshot, PullRequestCacheTargetCursor, PullRequestCacheTargets,
    RegisteredPullRequestCache,
};
use crate::sql::pull_request_inbox::{
    self, PullRequestInboxListing, PullRequestInboxObservation, PullRequestInboxPageOutcome,
    PullRequestInboxSweep, PullRequestInboxSweepFinish, PullRequestInboxSweepOutcome,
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
use crate::sql::repositories::pr_query::{
    SavedPrViewMatchCount, SavedPrViewMatches, StackBranchIndex,
};
use crate::sql::repositories::pull_request::HeadReconciliation;
use crate::sql::repositories::review_analysis::{
    ReviewComparisonCapture, ReviewPageCache, ReviewPublicationBaseline, ReviewPublicationSelector,
};
use crate::sql::stack_group::StackGroup;
use crate::sql::stack_records::{
    StackEdgeRecord, StackImportApplication, StackImportRecord, StackOperationRecord,
    StackOperationStateRecord, StackOperationStepRecord, StackRecord, StackRestackCompletion,
    StackWithImport,
};
use crate::sql::store;
use crate::sql::tables::SQL_DATABASE_SUBJECT;
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, LocalDirectoryPath, ProviderHost,
    PullRequestInboxBucket, PullRequestState, PullRequestSyncFailure, RecordId, ReviewDraftState,
    StoredProviderKind, StoredStackStepState,
};
use crate::sql::writer_lock::{
    ProfileLock, acquire_verified_writer_lock_until, register_peer_presence, require_no_live_peers,
    writer_lock_deadline,
};
pub(crate) use payload::{PayloadBytes, payload_bytes_of};
use shared_types::repository_configuration::RepositoryConfiguration;
use writer_batch::{WriterJob, WriterQueue, batched_job};

pub const SQL_WORKER_QUEUE_CAPACITY: u32 = 256;
pub const SQL_WRITER_BATCH_JOB_LIMIT: usize = 32;
pub const SQL_WRITER_BATCH_BYTE_LIMIT: usize = 1024 * 1024;
const SQL_READ_QUEUE_CAPACITY: u32 = 256;
const SQL_MAINTENANCE_QUEUE_CAPACITY: u32 = 64;
const SQL_READER_THREAD_NAME: &str = "ngg-sql-reader";
const READ_TRANSACTION_OPERATION: &str = "sql_store_read_transaction";
const WRITER_LANE_COUNT: usize = 2;
const READER_LANE_COUNT: usize = 1;
const READER_LANE: usize = 0;

const SQL_WORKER_THREAD_NAME: &str = "ngg-sql-store";
const DISPATCH_OPERATION: &str = "sql_store_dispatch";
const SPAWN_OPERATION: &str = "sql_store_spawn";
const WORKER_STOPPED: &str = "sql store worker is no longer running";
const RESPONSE_LOST: &str = "sql store worker dropped the response channel";
const CONNECTION_POISONED: &str = "sql store connection was not reopened after a restore";
pub const READER_SLOT_POISONED: &str = "sql store reader slot lock is poisoned";
#[cfg(feature = "test-support")]
const HOLD_LANE_OPERATION: &str = "sql_store_hold_lane";
#[cfg(feature = "test-support")]
const OUTPUT_FRAME_PROBE_OPERATION: &str = "sql_store_output_frame_probe";
#[cfg(feature = "test-support")]
const OUTPUT_FRAME_PROBE_KEY: &str = "output_frame_probe";
pub const CONNECTION_CLOSED: &str = "sql store was closed and serves no further work";
const RESTORE_OPERATION: &str = "sql_store_restore";
const RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION: &str =
    "sql_store_recover_interrupted_review_draft_submissions";
const RECOVERY_WATCHER_THREAD_NAME: &str = "ngg-review-draft-recovery";
const UNREPRESENTABLE_SWEEP_TIMESTAMP: &str =
    "sweep timestamp is unrepresentable as i64 unix seconds";
const JOB_PANICKED: &str = "sql store job panicked and was contained";
const STORE_NEEDS_REOPEN: &str = "sql store connection could not be reopened after a restore";
const PEER_RESTORE_REFUSED: &str = "a peer store cannot restore the shared database";
const UNRENDERABLE_PANIC: &str = "panic payload is not renderable as text";
const PEER_MIGRATION_OPERATION: &str = "sql_peer_initial_migration";
const PEER_MIGRATION_STAGE_SUFFIX: &str = "-peer-migration-";
const PEER_MIGRATION_RANDOM_BYTES: usize = 16;
const REVIEW_ANALYSIS_DECODE_OPERATION: &str = "review_analysis_decode";
const RECOVERY_RETRY_INTERVAL: Duration = Duration::from_millis(25);
const _: () = assert!(SQL_WORKER_QUEUE_CAPACITY > 0);
const _: () = assert!(SQL_WRITER_BATCH_JOB_LIMIT > 2);
const _: () = assert!(SQL_READ_QUEUE_CAPACITY > 0);
const _: () = assert!(SQL_MAINTENANCE_QUEUE_CAPACITY > 0);
const _: () = assert!(SQL_READER_POOL_SIZE > 0);

type Job = Box<dyn FnOnce(&mut WorkerState) + Send>;
type ReadJob = Box<dyn FnOnce(&mut ReaderState) + Send>;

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

mod payload;
mod writer_batch;

type ReaderSlot = Mutex<Option<SqliteConnection>>;

struct PoolLifecycle {
    closed: AtomicBool,
    reader_slots: Vec<Arc<ReaderSlot>>,
    #[cfg(feature = "test-support")]
    query_counter: Mutex<Option<Arc<AtomicU64>>>,
    #[cfg(feature = "test-support")]
    completion_sequence: AtomicU64,
    #[cfg(feature = "test-support")]
    grouped_writer_transactions: AtomicU64,
    #[cfg(feature = "test-support")]
    writer_lock_acquisitions: AtomicU64,
}

impl PoolLifecycle {
    fn new() -> Self {
        Self {
            closed: AtomicBool::new(false),
            reader_slots: (0..SQL_READER_POOL_SIZE).map(|_| Arc::new(Mutex::new(None))).collect(),
            #[cfg(feature = "test-support")]
            query_counter: Mutex::new(None),
            #[cfg(feature = "test-support")]
            completion_sequence: AtomicU64::new(0),
            #[cfg(feature = "test-support")]
            grouped_writer_transactions: AtomicU64::new(0),
            #[cfg(feature = "test-support")]
            writer_lock_acquisitions: AtomicU64::new(0),
        }
    }

    fn record_writer_lock_acquisition(&self) {
        #[cfg(feature = "test-support")]
        self.writer_lock_acquisitions.fetch_add(1, Ordering::SeqCst);
    }

    fn record_grouped_writer_transaction(&self) {
        #[cfg(feature = "test-support")]
        self.grouped_writer_transactions.fetch_add(1, Ordering::SeqCst);
    }

    fn quiesce_readers(&self) -> ReaderQuiescence<'_> {
        let mut guards = Vec::with_capacity(self.reader_slots.len());
        let mut poisoned = None;
        for slot in &self.reader_slots {
            match lock_reader_slot(slot) {
                Ok(mut held) => {
                    *held = None;
                    guards.push(held);
                }
                Err(error) => {
                    poisoned.get_or_insert(error);
                }
            }
        }
        ReaderQuiescence { guards, poisoned }
    }
}

struct ReaderQuiescence<'a> {
    guards: Vec<MutexGuard<'a, Option<SqliteConnection>>>,
    poisoned: Option<Error>,
}

fn lock_reader_slot(slot: &ReaderSlot) -> Result<MutexGuard<'_, Option<SqliteConnection>>> {
    slot.lock().map_err(|_| {
        sql_failure(DISPATCH_OPERATION, SQL_DATABASE_SUBJECT, READER_SLOT_POISONED.to_string())
    })
}

enum ReadTransactionFailure {
    Work(Error),
    Database(diesel::result::Error),
}

impl From<diesel::result::Error> for ReadTransactionFailure {
    fn from(error: diesel::result::Error) -> Self {
        Self::Database(error)
    }
}

struct ReaderState {
    connection: Option<SqliteConnection>,
    path: PathBuf,
    slot_poisoned: bool,
    lifecycle: Arc<PoolLifecycle>,
}

impl ReaderState {
    #[cfg(not(feature = "test-support"))]
    fn open_connection(&self) -> Result<SqliteConnection> {
        establish_reader(&self.path)
    }

    #[cfg(feature = "test-support")]
    fn open_connection(&self) -> Result<SqliteConnection> {
        let mut connection = establish_reader(&self.path)?;
        let lifecycle = Arc::clone(&self.lifecycle);
        connection.set_instrumentation(move |event: InstrumentationEvent<'_>| {
            if matches!(event, InstrumentationEvent::StartQuery { .. })
                && let Ok(slot) = lifecycle.query_counter.lock()
                && let Some(counter) = slot.as_ref()
            {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        });
        Ok(connection)
    }

    fn connection(&mut self) -> Result<&mut SqliteConnection> {
        if self.slot_poisoned {
            return Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                READER_SLOT_POISONED.to_string(),
            ));
        }
        if self.lifecycle.closed.load(Ordering::SeqCst) {
            return Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                CONNECTION_CLOSED.to_string(),
            ));
        }
        if self.connection.is_none() {
            self.connection = Some(self.open_connection()?);
        }
        match self.connection.as_mut() {
            Some(connection) => Ok(connection),
            None => Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                CONNECTION_POISONED.to_string(),
            )),
        }
    }
}

struct WorkerState {
    connection: Option<SqliteConnection>,
    gui_owner_lock: Option<GuiOwnerLock>,
    peer_presence: Option<ProfileLock>,
    path: PathBuf,
    closed: bool,
    lifecycle: Arc<PoolLifecycle>,
    writer_lock_deadline: Instant,
    witness: DatabaseWitness,
}

impl WorkerState {
    fn begin_job(&mut self, dispatched_at: Instant) {
        self.writer_lock_deadline = writer_lock_deadline(dispatched_at);
    }

    fn acquire_writer_lock(&self) -> Result<ProfileLock> {
        let lock = acquire_verified_writer_lock_until(
            &self.path,
            self.writer_lock_deadline,
            &self.witness,
        )?;
        self.lifecycle.record_writer_lock_acquisition();
        Ok(lock)
    }

    fn locked<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let lock = self.acquire_writer_lock()?;
        let outcome = work(self);
        drop(lock);
        outcome
    }

    fn connection(&mut self) -> Result<&mut SqliteConnection> {
        if self.closed {
            return Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                CONNECTION_CLOSED.to_string(),
            ));
        }
        match self.connection.as_mut() {
            Some(connection) => Ok(connection),
            None => Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                CONNECTION_POISONED.to_string(),
            )),
        }
    }

    fn close(&mut self) -> Result<()> {
        let lifecycle = Arc::clone(&self.lifecycle);
        lifecycle.closed.store(true, Ordering::SeqCst);
        let quiescence = lifecycle.quiesce_readers();
        drop(quiescence.guards);
        let flushed = match self.connection.as_mut() {
            // see NGG-2257
            Some(connection) => {
                self.witness.verify(&self.path).and_then(|()| checkpoint(connection))
            }
            None => Ok(()),
        };
        self.connection = None;
        self.closed = true;
        self.gui_owner_lock = None;
        self.peer_presence = None;
        match quiescence.poisoned {
            Some(poisoned) => Err(poisoned),
            None => flushed,
        }
    }

    fn reopen(&mut self) -> Result<()> {
        let witness = DatabaseWitness::open(&self.path)?;
        let mut connection = establish(&self.path)?;
        apply_migrations(&mut connection)?;
        restrict_sidecars(&self.path)?;
        self.witness = witness;
        self.connection = Some(connection);
        self.closed = false;
        self.lifecycle.closed.store(false, Ordering::SeqCst);
        Ok(())
    }
}

thread_local! {
    static ON_SQL_WORKER: Cell<bool> = const { Cell::new(false) };
}

pub struct SqlStore {
    path: PathBuf,
    durable: Arc<DurableEngine>,
    writer_lanes: Arc<WriterQueue>,
    read_lane: Arc<LaneQueue<ReadJob, READER_LANE_COUNT>>,
    worker: Option<std::thread::JoinHandle<()>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    #[cfg(feature = "test-support")]
    lifecycle: Arc<PoolLifecycle>,
    job_budget_log: Arc<JobBudgetLog>,
    recovery_watcher: Option<RecoveryWatcher>,
    bus_enabled: bool,
    review_page_cache: Arc<Mutex<ReviewPageCache>>,
    bus_receipt_changes: watch::Sender<u64>,
    profile_changes: ProfileChangeWatcher,
    #[cfg(feature = "test-support")]
    dispatched_round_trips: AtomicU64,
    #[cfg(feature = "test-support")]
    review_analysis_loads: AtomicU64,
    #[cfg(feature = "test-support")]
    recent_repository_writes_refused: AtomicBool,
}

pub struct ReviewSubmissionGuard {
    _lock: ReviewSubmissionLock,
}

struct RecoveryWatcher {
    stopped: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    status: watch::Receiver<Result<bool>>,
}

impl RecoveryWatcher {
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

pub struct ProviderRepositoryGuard {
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
#[cfg(all(unix, feature = "test-support"))]
static FLOW_EXECUTION_WAIT_THREADS: AtomicUsize = AtomicUsize::new(0);
#[cfg(unix)]
struct FlowExecutionLockCoordinator {
    state: Mutex<FlowExecutionLockCoordinatorState>,
    changed: Condvar,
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

#[cfg(all(unix, feature = "test-support"))]
fn duplicate_flow_execution_file_lock(
    lock: &Option<std::os::fd::OwnedFd>,
    operation: &'static str,
) -> Result<std::os::fd::OwnedFd> {
    let lock = lock.as_ref().ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
    rustix::io::dup(lock).map_err(sql_err(operation, SQL_DATABASE_SUBJECT))
}

#[cfg(all(unix, feature = "test-support"))]
impl FlowExecutionDriverLock {
    pub fn duplicate_descriptor_for_test(&self) -> Result<std::os::fd::OwnedFd> {
        duplicate_flow_execution_file_lock(&self._file.lock, FLOW_EXECUTION_DRIVER_LOCK_OPERATION)
    }
}

#[cfg(all(unix, feature = "test-support"))]
impl FlowExecutionDecisionLock {
    pub fn duplicate_descriptor_for_test(&self) -> Result<std::os::fd::OwnedFd> {
        duplicate_flow_execution_file_lock(&self._file.lock, FLOW_EXECUTION_DECISION_LOCK_OPERATION)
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
        changed: Condvar::new(),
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
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(lock)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error)),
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
const PROVIDER_REPOSITORY_LOCK_SUFFIX: &str = ".lock";
#[cfg(not(unix))]
const PROVIDER_REPOSITORY_LOCK_UNSUPPORTED: &str =
    "cross-process provider repository locking requires unix";

#[cfg(unix)]
fn acquire_provider_repository_guard(
    path: PathBuf,
    provider_repository_id: RecordId,
) -> Result<ProviderRepositoryGuard> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let suffix = format!(
        "{PROVIDER_REPOSITORY_LOCK_PREFIX}{}{PROVIDER_REPOSITORY_LOCK_SUFFIX}",
        provider_repository_id.as_str()
    );
    let lock_path = sidecar_path(&path, &suffix);
    crate::secure_fs::create_private_file(&lock_path)?;
    let lock = open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(PROVIDER_REPOSITORY_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
    flock(&lock, FlockOperation::LockExclusive)
        .map_err(sql_err(PROVIDER_REPOSITORY_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(ProviderRepositoryGuard { _lock: lock })
}

#[cfg(not(unix))]
fn acquire_provider_repository_guard(
    _path: PathBuf,
    _provider_repository_id: RecordId,
) -> Result<ProviderRepositoryGuard> {
    Err(sql_failure(
        PROVIDER_REPOSITORY_LOCK_OPERATION,
        SQL_DATABASE_SUBJECT,
        PROVIDER_REPOSITORY_LOCK_UNSUPPORTED.to_owned(),
    ))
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
                    .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
            flock(&lock, FlockOperation::LockExclusive)
                .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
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
        #[cfg(feature = "test-support")]
        FLOW_EXECUTION_WAIT_THREADS.fetch_sub(1, Ordering::SeqCst);
        state.waits.remove(&lock_path);
        coordinator.changed.notify_all();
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
        let mut state =
            coordinator.state.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
        let wait = state.waits.entry(lock_path.clone()).or_insert_with(|| {
            FlowExecutionLockWaitState { running: false, waiters: VecDeque::new() }
        });
        wait.waiters.retain(|waiter| !waiter.is_closed());
        wait.waiters.push_back(sender);
        if !wait.running {
            #[cfg(feature = "test-support")]
            FLOW_EXECUTION_WAIT_THREADS.fetch_add(1, Ordering::SeqCst);
            let thread_path = lock_path.clone();
            let started = std::thread::Builder::new()
                .name(FLOW_EXECUTION_WAIT_THREAD_NAME.to_owned())
                .spawn(move || run_flow_execution_lock_wait(thread_path, operation, coordinator));
            match started {
                Ok(_worker) => wait.running = true,
                Err(error) => {
                    #[cfg(feature = "test-support")]
                    FLOW_EXECUTION_WAIT_THREADS.fetch_sub(1, Ordering::SeqCst);
                    wait.waiters.pop_back();
                    if wait.waiters.is_empty() {
                        state.waits.remove(&lock_path);
                    }
                    return Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error));
                }
            }
        }
    }
    let lock = receiver
        .await
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?
        .map_err(|message| sql_failure(operation, SQL_DATABASE_SUBJECT, message))?;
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

fn stack_branch_index(durable: &DurableEngine) -> Result<StackBranchIndex> {
    durable.with_engine(|engine| StackGroup::new(engine).branches_by_repository())
}

impl SqlStore {
    pub(crate) fn durable(&self) -> &DurableEngine {
        &self.durable
    }

    pub(crate) fn durable_handle(&self) -> Arc<DurableEngine> {
        Arc::clone(&self.durable)
    }

    #[cfg(all(unix, feature = "test-support"))]
    pub fn active_flow_execution_wait_threads_for_test(&self) -> usize {
        FLOW_EXECUTION_WAIT_THREADS.load(Ordering::SeqCst)
    }

    #[cfg(all(unix, feature = "test-support"))]
    fn decision_wait_paths_for_test(&self, ids: &[String]) -> Result<Vec<PathBuf>> {
        ids.iter()
            .map(|id| {
                let id = AgentRunId::try_from(id.clone())
                    .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
                Ok(flow_execution_lock_path(&self.path, id, FLOW_EXECUTION_DECISION_LOCK_SUFFIX))
            })
            .collect()
    }

    #[cfg(all(unix, feature = "test-support"))]
    pub fn pending_flow_execution_decision_wait_paths_for_test(
        &self,
        ids: &[String],
    ) -> Result<usize> {
        let paths = self.decision_wait_paths_for_test(ids)?;
        let coordinator = flow_execution_lock_coordinator();
        let state = coordinator
            .state
            .lock()
            .map_err(sql_err(FLOW_EXECUTION_DECISION_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
        Ok(paths
            .iter()
            .filter(|path| state.waits.get(*path).is_some_and(|wait| wait.running))
            .count())
    }

    #[cfg(all(unix, feature = "test-support"))]
    pub fn wait_for_flow_execution_decision_wait_paths_idle_for_test(
        &self,
        ids: &[String],
    ) -> Result<()> {
        let paths = self.decision_wait_paths_for_test(ids)?;
        let coordinator = flow_execution_lock_coordinator();
        let mut state = coordinator
            .state
            .lock()
            .map_err(sql_err(FLOW_EXECUTION_DECISION_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
        while paths.iter().any(|path| state.waits.contains_key(path)) {
            state = coordinator
                .changed
                .wait(state)
                .map_err(sql_err(FLOW_EXECUTION_DECISION_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
        }
        Ok(())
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
    ) -> Result<ProviderRepositoryGuard> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            acquire_provider_repository_guard(path, provider_repository_id)
        })
        .await
        .map_err(|error| {
            sql_failure(PROVIDER_REPOSITORY_LOCK_OPERATION, SQL_DATABASE_SUBJECT, error.to_string())
        })?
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
            SQL_DATABASE_SUBJECT,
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

fn restore_database(state: &mut WorkerState, source: &Path) -> Result<()> {
    state.connection()?;
    if state.gui_owner_lock.is_none() {
        return Err(sql_failure(
            RESTORE_OPERATION,
            SQL_DATABASE_SUBJECT,
            PEER_RESTORE_REFUSED.to_string(),
        ));
    }
    let path = state.path.clone();
    with_migration_lock(&path, || {
        let peers = require_no_live_peers(&path).map_err(live_peer_restore_refusal)?;
        let writer = state.acquire_writer_lock()?;
        let restored = restore_database_locked(state, source);
        drop(writer);
        drop(peers);
        restored
    })
}

fn live_peer_restore_refusal(refusal: Error) -> Error {
    match refusal {
        Error::StoreBusy { table, .. } => Error::StoreBusy { operation: RESTORE_OPERATION, table },
        other => other,
    }
}

fn restore_database_locked(state: &mut WorkerState, source: &Path) -> Result<()> {
    let candidate = RestoreCandidate::stage(&state.path, source)?;
    let lifecycle = Arc::clone(&state.lifecycle);
    let ReaderQuiescence { guards, poisoned } = lifecycle.quiesce_readers();
    if let Some(error) = poisoned {
        drop(guards);
        return candidate.discard().and(Err(error));
    }
    state.connection = None;
    let applied = candidate.apply(&state.path);
    let discarded = candidate.discard();
    let reopened = state.reopen();
    drop(guards);
    match reopened {
        Ok(()) => applied.and(discarded),
        Err(error) => Err(sql_failure(
            RESTORE_OPERATION,
            SQL_DATABASE_SUBJECT,
            format!("{STORE_NEEDS_REOPEN}: {error}"),
        )),
    }
}

pub fn open_app_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    let (mut connection, witness, path, gui_owner_lock) = open_app_connection(app_data_dir)?;
    let deferred_recovery = match acquire_review_submission_lock(&path, true) {
        Ok(_submission_lock) => {
            if store::has_interrupted_review_draft_submissions(&mut connection)? {
                let _writer_lock = acquire_verified_writer_lock_until(
                    &path,
                    writer_lock_deadline(Instant::now()),
                    &witness,
                )?;
                if store::has_interrupted_review_draft_submissions(&mut connection)? {
                    store::recover_interrupted_review_draft_submissions(
                        &mut connection,
                        recovery_timestamp()?,
                    )?;
                }
            }
            false
        }
        Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => true,
        Err(error) => return Err(error),
    };
    let mut sql_store = start_store(connection, witness, path, Some(gui_owner_lock), None)?;
    if deferred_recovery {
        sql_store.recovery_watcher = Some(start_recovery_watcher(&sql_store)?);
    }
    Ok(sql_store)
}

fn recovery_timestamp() -> Result<i64> {
    let swept_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(sql_err(RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION, SQL_DATABASE_SUBJECT))?;
    i64::try_from(swept_at.as_secs()).map_err(|_| {
        sql_failure(
            RECOVER_INTERRUPTED_SUBMISSIONS_OPERATION,
            SQL_DATABASE_SUBJECT,
            UNREPRESENTABLE_SWEEP_TIMESTAMP.to_string(),
        )
    })
}

fn start_recovery_watcher(sql_store: &SqlStore) -> Result<RecoveryWatcher> {
    let writer_lanes = Arc::clone(&sql_store.writer_lanes);
    let path = sql_store.path.clone();
    let stopped = Arc::new(AtomicBool::new(false));
    let watcher_stopped = Arc::clone(&stopped);
    let (status_sender, status) = watch::channel(Ok(false));
    let worker = std::thread::Builder::new()
        .name(RECOVERY_WATCHER_THREAD_NAME.to_string())
        .spawn(move || {
            while !watcher_stopped.load(Ordering::SeqCst) {
                match acquire_review_submission_lock(&path, true) {
                    Ok(lock) => {
                        let job_stopped = Arc::clone(&watcher_stopped);
                        let (responder, response) = std::sync::mpsc::sync_channel(1);
                        let job: Job = Box::new(move |state| {
                            let result = if !job_stopped.load(Ordering::SeqCst) && !state.closed {
                                state
                                    .locked(|state| {
                                        recovery_timestamp().and_then(|swept_at| {
                                            store::recover_interrupted_review_draft_submissions(
                                                state.connection()?,
                                                swept_at,
                                            )
                                        })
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
                                    SQL_DATABASE_SUBJECT,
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
                                    SQL_DATABASE_SUBJECT,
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
        .map_err(sql_err(SPAWN_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(RecoveryWatcher { stopped, worker: Some(worker), status })
}

// see NGG-471
pub fn open_peer_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    open_peer_sql_store_with_mode(app_data_dir, MigrationLockMode::Wait)
}

pub fn try_open_peer_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    open_peer_sql_store_with_mode(app_data_dir, MigrationLockMode::Try)
}

fn open_peer_sql_store_with_mode(
    app_data_dir: &Path,
    lock_mode: MigrationLockMode,
) -> Result<SqlStore> {
    create_private_directory(app_data_dir)?;
    crate::sql::network_mount::ensure_local_filesystem(app_data_dir)?;
    let path = sql_database_path(app_data_dir);
    let (connection, witness, peer_presence) = with_migration_lock_mode(&path, lock_mode, || {
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let (connection, witness) = create_peer_database(&path)?;
                return Ok((connection, witness, register_peer_presence(&path)?));
            }
            Err(error) => {
                return Err(sql_err(PEER_MIGRATION_OPERATION, SQL_DATABASE_SUBJECT)(error));
            }
        }
        restrict_existing_sqlite_file(&path)?;
        let witness = DatabaseWitness::open(&path)?;
        let mut connection = establish(&path)?;
        restrict_sidecars(&path)?;
        apply_peer_migrations(&mut connection, &path, &witness)?;
        restrict_sidecars(&path)?;
        Ok((connection, witness, register_peer_presence(&path)?))
    })?;
    start_store(connection, witness, path, None, Some(peer_presence))
}

pub fn open_cli_bus_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    let mut store = open_peer_sql_store(app_data_dir)?;
    store.bus_enabled = true;
    Ok(store)
}

pub fn try_open_cli_bus_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    let mut store = try_open_peer_sql_store(app_data_dir)?;
    store.bus_enabled = true;
    Ok(store)
}

fn create_peer_database(path: &Path) -> Result<(SqliteConnection, DatabaseWitness)> {
    let mut random = [0_u8; PEER_MIGRATION_RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|error| {
        sql_failure(PEER_MIGRATION_OPERATION, SQL_DATABASE_SUBJECT, error.to_string())
    })?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let stage_path = sidecar_path(path, &format!("{PEER_MIGRATION_STAGE_SUFFIX}{suffix}"));
    let stage = create_private_staging_file(&stage_path)?;
    let mut connection = establish(&stage_path)?;
    apply_migrations(&mut connection)?;
    checkpoint(&mut connection)?;
    drop(connection);
    restrict_sidecars(&stage_path)?;
    stage.publish_as(path)?;
    let witness = DatabaseWitness::open(path)?;
    let connection = establish(path)?;
    restrict_sidecars(path)?;
    Ok((connection, witness))
}

fn open_app_connection(
    app_data_dir: &Path,
) -> Result<(SqliteConnection, DatabaseWitness, PathBuf, GuiOwnerLock)> {
    create_private_directory(app_data_dir)?;
    crate::sql::network_mount::ensure_local_filesystem(app_data_dir)?;
    let path = sql_database_path(app_data_dir);
    let gui_owner_lock = acquire_gui_owner_lock(&path)?;
    let (connection, witness) = open_migrated_witnessed(&path)?;
    Ok((connection, witness, path, gui_owner_lock))
}

fn start_store(
    connection: SqliteConnection,
    witness: DatabaseWitness,
    path: PathBuf,
    gui_owner_lock: Option<GuiOwnerLock>,
    peer_presence: Option<ProfileLock>,
) -> Result<SqlStore> {
    let writer_lanes =
        Arc::new(LaneQueue::new([SQL_WORKER_QUEUE_CAPACITY, SQL_MAINTENANCE_QUEUE_CAPACITY]));
    let read_lane = Arc::new(LaneQueue::new([SQL_READ_QUEUE_CAPACITY]));
    let lifecycle = Arc::new(PoolLifecycle::new());
    let (bus_receipt_changes, _) = watch::channel(0);
    let bus_enabled = gui_owner_lock.is_some();
    let worker = spawn_worker(
        Arc::clone(&writer_lanes),
        WorkerState {
            connection: Some(connection),
            gui_owner_lock,
            peer_presence,
            path: path.clone(),
            closed: false,
            lifecycle: Arc::clone(&lifecycle),
            writer_lock_deadline: writer_lock_deadline(Instant::now()),
            witness,
        },
    )?;
    let readers = spawn_readers(&read_lane, &path, &lifecycle)?;
    let profile_changes = ProfileChangeWatcher::new(path.clone());
    let durable = Arc::new(DurableEngine::open(&path)?);
    Ok(SqlStore {
        path,
        durable,
        writer_lanes,
        read_lane,
        worker: Some(worker),
        readers,
        #[cfg(feature = "test-support")]
        lifecycle,
        job_budget_log: Arc::new(JobBudgetLog::default()),
        recovery_watcher: None,
        bus_enabled,
        review_page_cache: Arc::new(Mutex::new(ReviewPageCache::default())),
        bus_receipt_changes,
        profile_changes,
        #[cfg(feature = "test-support")]
        dispatched_round_trips: AtomicU64::new(0),
        #[cfg(feature = "test-support")]
        review_analysis_loads: AtomicU64::new(0),
        #[cfg(feature = "test-support")]
        recent_repository_writes_refused: AtomicBool::new(false),
    })
}

fn spawn_worker(
    writer_lanes: Arc<WriterQueue>,
    mut state: WorkerState,
) -> Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(SQL_WORKER_THREAD_NAME.to_string())
        .spawn(move || {
            ON_SQL_WORKER.set(true);
            writer_batch::run_writer_loop(&writer_lanes, &mut state);
        })
        .map_err(sql_err(SPAWN_OPERATION, SQL_DATABASE_SUBJECT))
}

fn spawn_readers(
    read_lane: &Arc<LaneQueue<ReadJob, READER_LANE_COUNT>>,
    path: &Path,
    lifecycle: &Arc<PoolLifecycle>,
) -> Result<Vec<std::thread::JoinHandle<()>>> {
    lifecycle
        .reader_slots
        .iter()
        .map(|slot| {
            let read_lane = Arc::clone(read_lane);
            let slot = Arc::clone(slot);
            let mut state = ReaderState {
                connection: None,
                path: path.to_path_buf(),
                slot_poisoned: false,
                lifecycle: Arc::clone(lifecycle),
            };
            std::thread::Builder::new()
                .name(SQL_READER_THREAD_NAME.to_string())
                .spawn(move || {
                    ON_SQL_WORKER.set(true);
                    while let Some(job) = read_lane.pop() {
                        match lock_reader_slot(&slot) {
                            Ok(mut held) => {
                                state.connection = held.take();
                                job(&mut state);
                                *held = state.connection.take();
                            }
                            Err(_) => {
                                state.slot_poisoned = true;
                                job(&mut state);
                            }
                        }
                    }
                })
                .map_err(sql_err(SPAWN_OPERATION, SQL_DATABASE_SUBJECT))
        })
        .collect()
}

impl Drop for SqlStore {
    fn drop(&mut self) {
        drop(self.durable.close());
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

impl GuiBusStore {
    pub fn receipt_changes(&self) -> watch::Sender<u64> {
        self.store.bus_receipt_changes.clone()
    }

    pub fn profile_changes(&self) -> watch::Receiver<u64> {
        self.store.profile_changes()
    }

    pub fn profile_change_status(&self) -> watch::Receiver<Result<()>> {
        self.store.profile_changes.status()
    }

    pub fn activate_profile_changes(&self) {
        self.store.profile_changes.activate();
    }

    pub fn deactivate_profile_changes(&self) {
        self.store.profile_changes.deactivate();
    }

    pub fn ensure_profile_changes(&self) {
        self.store.profile_changes.ensure_running();
    }

    pub fn profile_changes_open(&self) -> Result<bool> {
        self.store.profile_changes.is_open()
    }

    pub async fn gui_receipt_states(&self, human_id: String) -> Result<Vec<StoredBusReceiptState>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| bus::gui_receipt_states(&durable, &human_id))
            .await
    }

    pub async fn register_gui_human(&self) -> Result<String> {
        let now_ms = self.clock.now_ms()?;
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::register_gui_human(&durable, now_ms)).await
    }

    pub async fn review_bridge(
        &self,
        human_id: String,
        review_ref: String,
    ) -> Result<(String, String)> {
        let now_ms = self.clock.now_ms()?;
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::review_bridge(&durable, &human_id, &review_ref, now_ms)
            })
            .await
    }

    pub async fn mailbox_mode(&self, human_id: String) -> Result<String> {
        let durable = self.store.durable_handle();
        self.store.with_unlocked_writer_state(move |_| bus::mailbox_mode(&durable, &human_id)).await
    }

    pub async fn run_mailboxes(
        &self,
        human_id: String,
        run_id: String,
    ) -> Result<Vec<StoredBusMailbox>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| bus::run_mailboxes(&durable, &human_id, &run_id))
            .await
    }

    pub async fn run_mailbox_revisions(
        &self,
        run_id: String,
    ) -> Result<Vec<StoredBusMailboxRevision>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| bus::run_mailbox_revisions(&durable, &run_id))
            .await
    }

    pub async fn ack_gui_delivery(
        &self,
        human_id: String,
        delivery_id: String,
        claim_generation: u64,
        now_ms: i64,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::ack_gui_delivery(&durable, &human_id, &delivery_id, claim_generation, now_ms)
            })
            .await
    }

    pub async fn read_bus_delivery(
        &self,
        recipient_id: String,
        delivery_id: String,
    ) -> Result<(StoredBusDelivery, Option<String>)> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::read_bus_delivery(&durable, &recipient_id, &delivery_id)
            })
            .await
    }

    pub async fn sent_bus_message(
        &self,
        sender_id: String,
        message_id: String,
    ) -> Result<shared_types::agent_bus::BusMessage> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::sent_bus_message(&durable, &sender_id, &message_id)
            })
            .await
    }

    pub async fn bus_delivery_body_bytes(
        &self,
        recipient_id: String,
        delivery_id: String,
    ) -> Result<usize> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::bus_delivery_body_bytes(&durable, &recipient_id, &delivery_id)
            })
            .await
    }

    pub async fn bind_run_principal(
        &self,
        run_id: String,
        fence: u64,
    ) -> Result<StoredBusRunPrincipal> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::bind_run_principal(&durable, &run_id, fence))
            .await
    }

    pub async fn run_bus_page(
        &self,
        run_id: String,
        owner_instance: String,
        fence: u64,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::run_bus_page(&durable, &run_id, &owner_instance, fence, after_seq, limit)
            })
            .await
    }

    pub async fn run_inbox_delivery_recipient(
        &self,
        run_id: String,
        owner_instance: String,
        fence: u64,
        delivery_id: String,
    ) -> Result<String> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::run_inbox_delivery_recipient(
                    &durable,
                    &run_id,
                    &owner_instance,
                    fence,
                    &delivery_id,
                )
            })
            .await
    }

    pub async fn current_session_run_id(&self, recipient_id: String) -> Result<Option<String>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::current_session_run_id(&durable, &recipient_id)
            })
            .await
    }

    pub async fn close(&self) -> Result<()> {
        self.store.close().await
    }

    pub async fn insert_bus_outbox(&self, send: StoredBusSend) -> Result<StoredBusSendOutcome> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::insert_bus_outbox(&durable, send)).await
    }

    pub async fn claim_bus_delivery(
        &self,
        claim: StoredBusClaim,
    ) -> Result<Option<StoredBusDelivery>> {
        let clock = Arc::clone(&self.clock);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::claim_bus_delivery(&durable, claim, clock.as_ref()))
            .await
    }

    pub async fn ack_bus_delivery(&self, ack: StoredBusAck) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::ack_bus_delivery(&durable, ack, clock.as_ref()))
            .await
    }

    pub async fn release_bus_delivery(&self, release: StoredBusAck) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::release_bus_delivery(&durable, release, clock.as_ref())
            })
            .await
    }

    pub async fn expire_bus_leases(&self, batch_limit: u32) -> Result<u32> {
        let clock = Arc::clone(&self.clock);
        let batch_limit = batch_limit.min(bus::BUS_CLAIM_EXPIRY_BATCH_SIZE);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::expire_bus_leases(&durable, batch_limit, clock.as_ref())
            })
            .await
    }

    pub async fn send_validated<F>(
        &self,
        request: StoredBusSendRequest,
        decide: F,
    ) -> Result<StoredBusSendOutcome>
    where
        F: FnMut(StoredBusSendContext) -> Result<StoredBusSendDecision> + Send + 'static,
    {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::send_validated(&durable, &request, decide)).await
    }

    pub async fn bus_page(
        &self,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::bus_page(&durable, &recipient_id, after_seq, limit)
            })
            .await
    }

    pub async fn gui_conversation_page(
        &self,
        human_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::gui_conversation_page(&durable, &human_id, after_seq, limit)
            })
            .await
    }

    pub async fn gui_recent_conversation_page(
        &self,
        human_id: String,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::gui_recent_conversation_page(&durable, &human_id, limit)
            })
            .await
    }

    pub async fn pending_bus_delivery_sequences(&self, recipient_id: String) -> Result<Vec<i64>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::pending_bus_delivery_sequences(&durable, &recipient_id)
            })
            .await
    }

    pub async fn held_bus_page(
        &self,
        human_id: String,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_unlocked_writer_state(move |_| {
                bus::held_bus_page(&durable, &human_id, &recipient_id, after_seq, limit)
            })
            .await
    }

    pub async fn held_run_bus_page(
        &self,
        human_id: String,
        run_id: String,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::held_run_bus_page(
                    &durable,
                    &human_id,
                    &run_id,
                    &recipient_id,
                    after_seq,
                    limit,
                )
            })
            .await
    }

    pub async fn release_held_bus_delivery(
        &self,
        human_id: String,
        delivery_id: String,
        recipient_id: Option<String>,
        run_id: Option<String>,
    ) -> Result<Option<String>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::release_held_bus_delivery(
                    &durable,
                    &human_id,
                    &delivery_id,
                    recipient_id.as_deref(),
                    run_id.as_deref(),
                )
            })
            .await
    }

    pub async fn sweep_bus_retention(&self, cutoff_ms: i64) -> Result<StoredBusRetentionOutcome> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::sweep_bus_retention(&durable, cutoff_ms)).await
    }

    pub async fn set_bus_mailbox_mode(
        &self,
        human_id: String,
        principal_id: String,
        mode: String,
        pending_cap: u32,
        changed_at_ms: i64,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::set_bus_mailbox_mode(
                    &durable,
                    &human_id,
                    &principal_id,
                    &mode,
                    pending_cap,
                    changed_at_ms,
                )
            })
            .await
    }

    pub async fn set_run_mailbox_mode(
        &self,
        human_id: String,
        run_id: String,
        principal_id: String,
        mode: String,
        changed_at_ms: i64,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::set_run_mailbox_mode(
                    &durable,
                    &human_id,
                    &run_id,
                    &principal_id,
                    &mode,
                    changed_at_ms,
                )
            })
            .await
    }

    pub async fn grant_bus_thread(
        &self,
        human_id: String,
        sender_id: String,
        recipient_id: String,
        thread_id: String,
        expires_at_ms: Option<i64>,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::grant_bus_thread(
                    &durable,
                    &human_id,
                    &sender_id,
                    &recipient_id,
                    &thread_id,
                    expires_at_ms,
                )
            })
            .await
    }
}

impl SqlStore {
    pub fn database_path(&self) -> &Path {
        &self.path
    }

    pub async fn ensure_schema_compatible(&self) -> Result<()> {
        self.write(payload_bytes_of(&())?, crate::sql::migrate::ensure_peer_schema_compatible).await
    }

    pub fn provider_refresh_lock(&self) -> crate::ProviderRefreshLock {
        crate::ProviderRefreshLock::new(self.path.clone())
    }

    pub fn pull_request_inbox_lock(&self) -> crate::PullRequestInboxLock {
        crate::PullRequestInboxLock::new(self.path.clone())
    }

    pub fn profile_changes(&self) -> watch::Receiver<u64> {
        self.profile_changes.changes()
    }

    pub fn profile_change_status(&self) -> watch::Receiver<Result<()>> {
        self.profile_changes.status()
    }

    #[cfg(feature = "test-support")]
    pub fn refuse_recent_repository_writes_for_test(&self, refused: bool) {
        self.recent_repository_writes_refused.store(refused, Ordering::SeqCst);
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn recent_repository_writes_are_refused(&self) -> bool {
        self.recent_repository_writes_refused.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_profile_change_polls_for_test(&self, count: u32) {
        self.profile_changes.fail_next_polls_for_test(count);
    }

    #[cfg(feature = "test-support")]
    pub fn profile_change_polls_for_test(&self) -> watch::Receiver<u64> {
        self.profile_changes.polls_for_test()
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
                SQL_DATABASE_SUBJECT,
                "bus receipt revision exhausted".to_owned(),
            ))
        }
    }

    pub fn bus(self: &Arc<Self>) -> Result<GuiBusStore> {
        self.bus_with_clock(Arc::new(SystemBusClock))
    }

    fn bus_with_clock(self: &Arc<Self>, clock: Arc<dyn BusClock>) -> Result<GuiBusStore> {
        if !self.bus_enabled {
            return Err(Error::AgentBus {
                reason: shared_errors::AgentBusRejection::StorageUnavailable,
            });
        }
        Ok(GuiBusStore { store: Arc::clone(self), clock })
    }

    #[cfg(any(feature = "test-fixtures", feature = "test-support"))]
    pub fn bus_with_test_clock(self: &Arc<Self>, clock: Arc<dyn BusClock>) -> Result<GuiBusStore> {
        self.bus_with_clock(clock)
    }

    pub async fn insert_dropped_entity_changes(
        &self,
        records: Vec<NewDroppedEntityChange>,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&records)?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).insert_dropped_entity_changes(&records)
            })
        })
        .await
    }

    pub async fn commit_dropped_entity_changes_for_operation(
        &self,
        repository_identity: String,
        operation_id: String,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository_identity, &operation_id))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine)
                    .commit_dropped_entity_changes(&repository_identity, &operation_id)
            })
        })
        .await
    }

    pub async fn delete_dropped_entity_changes_for_operation(
        &self,
        repository_identity: String,
        operation_id: String,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository_identity, &operation_id))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).delete_pending_dropped_entity_changes(
                    &repository_identity,
                    &operation_id,
                    None,
                )
            })
        })
        .await
    }

    pub async fn delete_dropped_entity_changes_for_branch(
        &self,
        repository_identity: String,
        operation_id: String,
        branch_name: String,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&repository_identity, &operation_id, &branch_name))?,
            move |_| {
                durable.with_engine(|engine| {
                    StackGroup::new(engine).delete_pending_dropped_entity_changes(
                        &repository_identity,
                        &operation_id,
                        Some(&branch_name),
                    )
                })
            },
        )
        .await
    }

    pub async fn list_dropped_entity_changes(
        &self,
        repository_identity: String,
        stack_id: String,
    ) -> Result<Vec<DroppedEntityChange>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).list_dropped_entity_changes(&repository_identity, &stack_id)
            })
        })
        .await
    }

    pub async fn mark_dropped_entity_change_reviewed(
        &self,
        repository_identity: String,
        stack_id: String,
        id: i64,
        reviewed_at_unix_ms: i64,
    ) -> Result<bool> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository_identity, &stack_id))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).mark_dropped_entity_change_reviewed(
                    &repository_identity,
                    &stack_id,
                    id,
                    reviewed_at_unix_ms,
                )
            })
        })
        .await
    }

    #[cfg(feature = "test-support")]
    pub fn grouped_writer_transactions(&self) -> u64 {
        self.lifecycle.grouped_writer_transactions.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-support")]
    pub fn writer_lock_acquisitions(&self) -> u64 {
        self.lifecycle.writer_lock_acquisitions.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-support")]
    pub async fn write_output_frame_probe(&self, frame: Vec<u8>) -> Result<()> {
        let durable = self.durable_handle();
        self.run_batched_writer(
            WriterLane::Maintenance,
            OUTPUT_FRAME_PROBE_OPERATION,
            frame.len(),
            move |_| {
                let mut writes = WriteSet::new();
                durable_blob::put_plain(
                    &mut writes,
                    &WORKSPACE_SESSION,
                    OUTPUT_FRAME_PROBE_KEY,
                    &frame,
                )?;
                durable.commit(writes)
            },
        )
        .await
    }

    #[cfg(feature = "test-support")]
    pub fn dispatched_round_trips(&self) -> u64 {
        self.dispatched_round_trips.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-support")]
    pub fn over_budget_jobs(&self) -> Vec<crate::sql::job_budget::OverBudgetJob> {
        self.job_budget_log.snapshot()
    }

    #[cfg(feature = "test-support")]
    pub async fn hold_interactive_lane(&self, hold: Duration) -> Result<u64> {
        let lifecycle = Arc::clone(&self.lifecycle);
        self.write(payload_bytes_of(&hold)?, move |connection| {
            crate::sql::error::write_transaction(
                connection,
                HOLD_LANE_OPERATION,
                SQL_DATABASE_SUBJECT,
                |_| {
                    std::thread::sleep(hold);
                    Ok(())
                },
            )?;
            Ok(lifecycle.completion_sequence.fetch_add(1, Ordering::SeqCst))
        })
        .await
    }

    #[cfg(feature = "test-support")]
    pub async fn hold_maintenance_lane(&self, hold: Duration) -> Result<u64> {
        let lifecycle = Arc::clone(&self.lifecycle);
        self.maintenance(payload_bytes_of(&hold)?, move |connection| {
            crate::sql::error::write_transaction(
                connection,
                HOLD_LANE_OPERATION,
                SQL_DATABASE_SUBJECT,
                |_| {
                    std::thread::sleep(hold);
                    Ok(())
                },
            )?;
            Ok(lifecycle.completion_sequence.fetch_add(1, Ordering::SeqCst))
        })
        .await
    }

    #[cfg(feature = "test-support")]
    pub fn poison_reader_slots(&self) -> Result<()> {
        self.lifecycle.reader_slots.iter().try_for_each(|slot| {
            let slot = Arc::clone(slot);
            std::thread::Builder::new()
                .name(SQL_READER_THREAD_NAME.to_string())
                .spawn(move || {
                    let _held = lock_reader_slot(&slot);
                    std::panic::resume_unwind(Box::new(READER_SLOT_POISONED));
                })
                .map_err(sql_err(SPAWN_OPERATION, SQL_DATABASE_SUBJECT))?
                .join()
                .err()
                .map(drop)
                .ok_or_else(|| {
                    sql_failure(
                        DISPATCH_OPERATION,
                        SQL_DATABASE_SUBJECT,
                        READER_SLOT_POISONED.to_string(),
                    )
                })
        })
    }

    #[cfg(feature = "test-support")]
    pub async fn install_query_counter(&self, counter: Arc<AtomicU64>) -> Result<()> {
        if let Ok(mut slot) = self.lifecycle.query_counter.lock() {
            *slot = Some(Arc::clone(&counter));
        }
        self.write(payload_bytes_of(&counter)?, move |connection| {
            connection.set_instrumentation(move |event: InstrumentationEvent<'_>| {
                if matches!(event, InstrumentationEvent::StartQuery { .. }) {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
            });
            Ok(())
        })
        .await
    }

    pub async fn list_local_check_definitions(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<LocalCheckDefinition>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            local_checks::list_local_check_definitions(
                durable.handle()?.as_ref(),
                &repository_identity,
            )
        })
        .await
    }

    pub async fn put_local_check_definition(
        &self,
        repository_identity: LocalRepositoryIdentity,
        definition: LocalCheckDefinition,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&definition)?, move |_| {
            local_checks::put_local_check_definition(
                durable.handle()?.as_ref(),
                &repository_identity,
                &definition,
            )
        })
        .await
    }

    pub async fn remove_local_check_definition(
        &self,
        repository_identity: LocalRepositoryIdentity,
        name: String,
    ) -> Result<bool> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&name)?, move |_| {
            local_checks::remove_local_check_definition(
                durable.handle()?.as_ref(),
                &repository_identity,
                &name,
            )
        })
        .await
    }

    pub async fn record_local_check_run(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        run: LocalCheckRun,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&run)?, move |_| {
            local_checks::record_local_check_run(
                durable.handle()?.as_ref(),
                &repository_identity,
                &pull_request_id,
                &run,
            )
        })
        .await
    }

    pub async fn latest_local_check_run(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        head_oid: LocalCommitOid,
    ) -> Result<Option<LocalCheckRun>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            local_checks::latest_local_check_run(
                durable.handle()?.as_ref(),
                &repository_identity,
                &pull_request_id,
                &head_oid,
            )
        })
        .await
    }

    pub async fn latest_local_check_verdict(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        head_oid: LocalCommitOid,
    ) -> Result<LocalCheckVerdict> {
        let durable = self.durable_handle();
        self.read(move |_| {
            local_checks::latest_local_check_verdict(
                durable.handle()?.as_ref(),
                &repository_identity,
                &pull_request_id,
                &head_oid,
            )
        })
        .await
    }

    pub async fn upsert_local_pull_request_projection(
        &self,
        projection: LocalPullRequestProjectionRecord,
    ) -> Result<()> {
        local_pull_request_projection::upsert_local_pull_request_projection(self, &projection)
    }

    pub async fn upsert_local_pull_request_projection_if_unchanged(
        &self,
        projection: LocalPullRequestProjectionRecord,
        expected: Option<LocalPullRequestProjectionRecord>,
    ) -> Result<bool> {
        local_pull_request_projection::upsert_local_pull_request_projection_if_unchanged(
            self,
            &projection,
            expected.as_ref(),
        )
    }

    pub async fn get_local_pull_request_projection(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<LocalPullRequestProjectionRecord>> {
        local_pull_request_projection::get_local_pull_request_projection(
            self,
            &repository_identity,
            &id,
        )
    }

    pub async fn list_local_pull_request_projections(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<LocalPullRequestProjectionRecord>> {
        local_pull_request_projection::list_local_pull_request_projections(
            self,
            &repository_identity,
        )
    }

    pub async fn delete_local_pull_request_projection(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool> {
        local_pull_request_projection::delete_local_pull_request_projection(
            self,
            &repository_identity,
            &id,
        )
    }

    pub async fn delete_local_pull_request_projection_if_unchanged(
        &self,
        projection: LocalPullRequestProjectionRecord,
    ) -> Result<bool> {
        local_pull_request_projection::delete_local_pull_request_projection_if_unchanged(
            self,
            &projection,
        )
    }

    pub async fn snapshot_review_publication(
        &self,
        selector: ReviewPublicationSelector,
    ) -> Result<ReviewPublicationBaseline> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&selector)?, move |connection| {
            store::snapshot_review_publication(connection, &durable.snapshot()?, &selector)
        })
        .await
    }

    pub async fn publish_review_analysis(
        &self,
        baseline: ReviewPublicationBaseline,
        analysis: ReviewAnalysis,
        inventory: ReviewAnalysisInventory,
        capture: ReviewComparisonCapture,
        saved_at: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&analysis, &inventory, &capture))?, move |connection| {
            store::publish_review_analysis(
                connection,
                &durable.snapshot()?,
                &baseline,
                &analysis,
                &inventory,
                &capture,
                saved_at,
            )
        })
        .await
    }

    pub async fn begin_review_analysis_publication(
        &self,
        baseline: ReviewPublicationBaseline,
        analysis: ReviewAnalysis,
        inventory: ReviewAnalysisInventory,
        capture: ReviewComparisonCapture,
        saved_at: i64,
    ) -> Result<shared_types::ReviewAnalysisManifest> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&analysis, &inventory, &capture))?, move |connection| {
            store::begin_review_analysis_publication(
                connection,
                &durable.snapshot()?,
                &baseline,
                &analysis,
                &inventory,
                &capture,
                saved_at,
            )
        })
        .await
    }

    pub async fn publish_review_analysis_stack(
        &self,
        scope: ReviewAnalysisScope,
        page: ReviewAnalysisPage,
    ) -> Result<shared_types::ReviewAnalysisManifest> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&page)?, move |connection| {
            store::publish_review_analysis_stack(connection, &durable.snapshot()?, &scope, &page)
        })
        .await
    }

    pub async fn complete_review_analysis_publication(
        &self,
        scope: ReviewAnalysisScope,
        generation: String,
        capture: crate::sql::repositories::review_analysis::ReviewComparisonCapture,
        expected_link: Option<RepositoryProviderLinkRecord>,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&capture, &expected_link))?, move |connection| {
            store::complete_review_analysis_publication(
                connection,
                &durable.snapshot()?,
                &scope,
                &generation,
                &capture,
                expected_link.as_ref(),
            )
        })
        .await
    }

    #[cfg(feature = "test-support")]
    pub fn review_analysis_load_count(&self) -> u64 {
        self.review_analysis_loads.load(Ordering::SeqCst)
    }

    pub async fn get_review_analysis_manifest(
        &self,
        scope: ReviewAnalysisScope,
    ) -> Result<Option<shared_types::ReviewAnalysisManifest>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::get_review_analysis_manifest(connection, &durable.snapshot()?, &scope)
        })
        .await
    }

    pub async fn get_review_analysis_order_rule_digest(
        &self,
        scope: ReviewAnalysisScope,
    ) -> Result<Option<String>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::get_review_analysis_order_rule_digest(connection, &durable.snapshot()?, &scope)
        })
        .await
    }

    pub async fn get_review_analysis_page(
        &self,
        scope: ReviewAnalysisScope,
        ordinal: u32,
    ) -> Result<Option<shared_types::ReviewAnalysisPage>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::get_review_analysis_page(connection, &durable.snapshot()?, &scope, ordinal)
        })
        .await
    }

    pub async fn get_review_analysis_file(
        &self,
        scope: ReviewAnalysisScope,
        file_id: String,
    ) -> Result<Option<shared_types::ReviewFile>> {
        let cache = Arc::clone(&self.review_page_cache);
        self.read(move |connection| {
            let mut cache = cache.lock().map_err(|_| {
                sql_failure(
                    REVIEW_ANALYSIS_DECODE_OPERATION,
                    SQL_DATABASE_SUBJECT,
                    "review analysis page cache lock is poisoned".to_owned(),
                )
            })?;
            crate::sql::repositories::review_analysis::get_review_analysis_file_cached(
                connection, &scope, &file_id, &mut cache,
            )
        })
        .await
    }

    pub async fn has_review_analysis(&self, scope: ReviewAnalysisScope) -> Result<bool> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::has_review_analysis(connection, &durable.snapshot()?, &scope)
        })
        .await
    }

    #[cfg(feature = "test-fixtures")]
    pub fn review_analysis_page_decode_count(&self) -> Result<usize> {
        self.review_page_cache.lock().map(|cache| cache.decode_count()).map_err(|_| {
            sql_failure(
                REVIEW_ANALYSIS_DECODE_OPERATION,
                SQL_DATABASE_SUBJECT,
                "review analysis page cache lock is poisoned".to_owned(),
            )
        })
    }

    #[cfg(feature = "test-fixtures")]
    pub fn review_analysis_page_cache_bytes(&self) -> Result<usize> {
        self.review_page_cache.lock().map(|cache| cache.resident_bytes()).map_err(|_| {
            sql_failure(
                REVIEW_ANALYSIS_DECODE_OPERATION,
                SQL_DATABASE_SUBJECT,
                "review analysis page cache lock is poisoned".to_owned(),
            )
        })
    }

    #[cfg(feature = "test-fixtures")]
    pub fn review_analysis_page_cache_budget_bytes(&self) -> usize {
        crate::sql::repositories::review_analysis::REVIEW_DECODED_PAGE_CACHE_BUDGET_BYTES
    }

    pub async fn current_review_analysis_scope(
        &self,
        selector: ReviewPublicationSelector,
    ) -> Result<Option<ReviewAnalysisScope>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::current_review_analysis_scope(connection, &durable.snapshot()?, &selector)
        })
        .await
    }

    pub async fn load_review_node_expansions(
        &self,
        scope: ReviewAnalysisScope,
        ordinal: u32,
    ) -> Result<Option<Vec<shared_types::ReviewNodeId>>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::load_review_node_expansions(connection, &durable.snapshot()?, &scope, ordinal)
        })
        .await
    }

    pub async fn set_review_density(&self, request: SetReviewDensityRequest) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&request)?, move |connection| {
            store::set_review_density(connection, &durable.snapshot()?, &request)
        })
        .await
    }

    pub async fn review_density(
        &self,
        provider_account_id: String,
    ) -> Result<Option<ReviewDensity>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::review_density(connection, &durable.snapshot()?, &provider_account_id)
        })
        .await
    }

    pub async fn replace_configured_review_teammates(
        &self,
        provider_account_id: String,
        logins: Vec<String>,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&logins)?, move |connection| {
            store::replace_configured_review_teammates(
                connection,
                &durable.snapshot()?,
                &provider_account_id,
                &logins,
            )
        })
        .await
    }

    pub async fn list_configured_review_teammates(
        &self,
        provider_account_id: String,
    ) -> Result<Vec<String>> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            store::list_configured_review_teammates(
                connection,
                &durable.snapshot()?,
                &provider_account_id,
            )
        })
        .await
    }

    pub async fn set_review_node_expanded(
        &self,
        request: SetReviewNodeExpandedRequest,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&request)?, move |connection| {
            store::set_review_node_expanded(connection, &durable.snapshot()?, &request)
        })
        .await
    }

    pub async fn set_review_nodes_expanded(
        &self,
        request: SetReviewNodesExpandedRequest,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&request)?, move |connection| {
            store::set_review_nodes_expanded(connection, &durable.snapshot()?, &request)
        })
        .await
    }

    #[cfg(feature = "test-fixtures")]
    pub async fn upsert_repository(&self, record: RepositoryRecord) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| store::upsert_repository(&durable, &record))
            .await
    }

    pub async fn list_repositories(&self) -> Result<Vec<RepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::list_repositories(&durable.snapshot()?)).await
    }

    pub async fn find_repository(&self, id: RecordId) -> Result<Option<RepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_repository(&durable.snapshot()?, &id)).await
    }

    pub async fn find_repository_by_canonical_git_dir(
        &self,
        canonical_git_dir: LocalDirectoryPath,
    ) -> Result<Option<RepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_repository_by_canonical_git_dir(&durable.snapshot()?, &canonical_git_dir)
        })
        .await
    }

    pub async fn upsert_worktree(&self, record: WorktreeRecord) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| store::upsert_worktree(&durable, &record))
            .await
    }

    pub async fn list_worktrees(&self, repository_id: RecordId) -> Result<Vec<WorktreeRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::list_worktrees(&durable.snapshot()?, &repository_id)).await
    }

    pub async fn find_worktree(&self, id: RecordId) -> Result<Option<WorktreeRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_worktree(&durable.snapshot()?, &id)).await
    }

    pub async fn upsert_provider_account(&self, record: ProviderAccountRecord) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| {
            store::upsert_provider_account(&durable, &record)
        })
        .await
    }

    pub async fn list_provider_accounts(&self) -> Result<Vec<ProviderAccountRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::list_provider_accounts(&durable.snapshot()?)).await
    }

    pub async fn find_provider_account(
        &self,
        id: RecordId,
    ) -> Result<Option<ProviderAccountRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_provider_account(&durable.snapshot()?, &id)).await
    }

    pub async fn find_provider_account_by_natural_key(
        &self,
        provider_kind: StoredProviderKind,
        host: ProviderHost,
        origin: String,
        remote_account_id: String,
    ) -> Result<Option<ProviderAccountRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_provider_account_by_natural_key(
                &durable.snapshot()?,
                provider_kind,
                &host,
                &origin,
                &remote_account_id,
            )
        })
        .await
    }

    #[cfg(feature = "test-fixtures")]
    pub async fn upsert_provider_repository(&self, record: ProviderRepositoryRecord) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| {
            store::upsert_provider_repository(&durable, &record)
        })
        .await
    }

    pub async fn list_provider_repositories(
        &self,
        provider_account_id: RecordId,
    ) -> Result<ProviderRepositoryListing> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::list_provider_repositories(&durable.snapshot()?, &provider_account_id)
        })
        .await
    }

    pub async fn find_provider_repository_by_full_path(
        &self,
        provider_account_id: RecordId,
        full_path: String,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_provider_repository_by_full_path(
                &durable.snapshot()?,
                &provider_account_id,
                &full_path,
            )
        })
        .await
    }

    pub async fn find_provider_repositories_by_accounts_and_full_path(
        &self,
        provider_account_ids: Vec<RecordId>,
        full_path: String,
    ) -> Result<Vec<ProviderRepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_provider_repositories_by_accounts_and_full_path(
                &durable.snapshot()?,
                &provider_account_ids,
                &full_path,
            )
        })
        .await
    }

    pub async fn find_linked_repositories_by_accounts_and_full_path(
        &self,
        provider_account_ids: Vec<RecordId>,
        full_path: String,
    ) -> Result<
        Vec<(ProviderRepositoryRecord, RepositoryProviderLinkRecord, Option<RepositoryRecord>)>,
    > {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_linked_repositories_by_accounts_and_full_path(
                &durable.snapshot()?,
                &provider_account_ids,
                &full_path,
            )
        })
        .await
    }

    pub async fn find_provider_repository_by_remote_id(
        &self,
        provider_account_id: RecordId,
        remote_repository_id: String,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_provider_repository_by_remote_id(
                &durable.snapshot()?,
                &provider_account_id,
                &remote_repository_id,
            )
        })
        .await
    }

    pub async fn cache_provider_repository(
        &self,
        provider_account_id: RecordId,
        remote_repository_id: String,
        full_path: String,
    ) -> Result<ProviderRepositoryRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&remote_repository_id, &full_path))?, move |_| {
            store::cache_provider_repository(
                &durable,
                &provider_account_id,
                &remote_repository_id,
                &full_path,
            )
        })
        .await
    }

    pub async fn rename_provider_repository(
        &self,
        provider_account_id: RecordId,
        remote_repository_id: String,
        full_path: String,
    ) -> Result<ProviderRepositoryRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&remote_repository_id, &full_path))?, move |_| {
            store::rename_provider_repository(
                &durable,
                &provider_account_id,
                &remote_repository_id,
                &full_path,
            )
        })
        .await
    }

    pub async fn supersede_provider_repository_path(
        &self,
        cached: ProviderRepositoryRecord,
        remote_repository_id: String,
        full_path: String,
    ) -> Result<ProviderRepositoryRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&cached, &remote_repository_id, &full_path))?, move |_| {
            store::supersede_provider_repository_path(
                &durable,
                &cached,
                &remote_repository_id,
                &full_path,
            )
        })
        .await
    }

    pub async fn find_provider_repository(
        &self,
        id: RecordId,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_provider_repository(&durable.snapshot()?, &id)).await
    }

    pub async fn find_provider_repository_history(
        &self,
        id: RecordId,
    ) -> Result<Option<crate::sql::records::ProviderRepositoryHistoryRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_provider_repository_history(&durable.snapshot()?, &id)).await
    }

    pub async fn find_provider_accounts_by_host(
        &self,
        host: ProviderHost,
    ) -> Result<Vec<ProviderAccountRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_provider_accounts_by_host(&durable.snapshot()?, &host)).await
    }

    pub async fn find_repository_provider_link_by_provider_repository(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_repository_provider_link_by_provider_repository(
                &durable.snapshot()?,
                &provider_repository_id,
            )
        })
        .await
    }

    pub async fn find_repository_provider_link_by_local_repository(
        &self,
        local_repository_id: RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_repository_provider_link_by_local_repository(
                &durable.snapshot()?,
                &local_repository_id,
            )
        })
        .await
    }

    pub async fn persist_repository_provider_link(
        &self,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        updated_at: i64,
    ) -> Result<RepositoryProviderLinkOutcome> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository, &provider_repository))?, move |_| {
            store::persist_repository_provider_link(
                &durable,
                &repository,
                &provider_repository,
                updated_at,
            )
        })
        .await
    }

    pub async fn relink_repository_provider_link(
        &self,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        updated_at: i64,
    ) -> Result<RepositoryProviderLinkOutcome> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository, &provider_repository))?, move |_| {
            store::relink_repository_provider_link(
                &durable,
                &repository,
                &provider_repository,
                updated_at,
            )
        })
        .await
    }

    pub async fn relink_repository_provider_link_if_current(
        &self,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        updated_at: i64,
        expected_link: RepositoryProviderLinkRecord,
    ) -> Result<RepositoryProviderLinkOutcome> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&repository, &provider_repository, &expected_link))?,
            move |_| {
                store::relink_repository_provider_link_if_current(
                    &durable,
                    &repository,
                    &provider_repository,
                    updated_at,
                    &expected_link,
                )
            },
        )
        .await
    }

    pub async fn remove_repository_provider_link(
        &self,
        provider_repository_id: RecordId,
        link_id: RecordId,
        local_repository_id: RecordId,
    ) -> Result<usize> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&link_id, &local_repository_id, &provider_repository_id))?,
            move |_| {
                store::remove_repository_provider_link(
                    &durable,
                    &provider_repository_id,
                    &link_id,
                    &local_repository_id,
                )
            },
        )
        .await
    }

    #[cfg(feature = "test-support")]
    pub async fn test_delete_repository_provider_link(
        &self,
        local_repository_id: RecordId,
    ) -> Result<usize> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&local_repository_id)?, move |_| {
            store::test_delete_repository_provider_link(&durable, &local_repository_id)
        })
        .await
    }

    pub async fn upsert_pull_request(
        &self,
        record: PullRequestRecord,
    ) -> Result<HeadReconciliation> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |connection| {
            store::upsert_pull_request(&durable, connection, &record)
        })
        .await
    }

    pub async fn insert_review_pull_request_if_missing(
        &self,
        record: PullRequestRecord,
    ) -> Result<RecordId> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |connection| {
            store::insert_review_pull_request_if_missing(&durable, connection, &record)
        })
        .await
    }

    pub async fn advance_pull_request_head(
        &self,
        pull_request_id: RecordId,
        head_oid: CommitOid,
        observed_at: i64,
    ) -> Result<HeadReconciliation> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(&head_oid, &observed_at, &pull_request_id))?,
            move |connection| {
                store::advance_pull_request_head(
                    &durable,
                    connection,
                    &pull_request_id,
                    &head_oid,
                    observed_at,
                )
            },
        )
        .await
    }

    pub async fn list_pull_requests(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Vec<PullRequestRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::list_pull_requests(&durable.snapshot()?, &provider_repository_id))
            .await
    }

    pub async fn list_pull_requests_matching_filter(
        &self,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatches> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            let stacks = stack_branch_index(&durable)?;
            store::list_pull_requests_matching_filter(connection, &filter, &stacks)
        })
        .await
    }

    pub async fn list_pull_requests_matching_filter_for_accounts(
        &self,
        account_ids: Vec<RecordId>,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatches> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            let stacks = stack_branch_index(&durable)?;
            store::list_pull_requests_matching_filter_for_accounts(
                connection,
                &account_ids,
                &filter,
                &stacks,
            )
        })
        .await
    }

    pub async fn find_pull_request(&self, id: RecordId) -> Result<Option<PullRequestRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_pull_request(&durable.snapshot()?, &id)).await
    }

    pub async fn find_pull_request_by_provider_repository_and_remote_id(
        &self,
        provider_repository_id: RecordId,
        remote_pull_request_id: String,
    ) -> Result<Option<PullRequestRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_pull_request_by_provider_repository_and_remote_id(
                &durable.snapshot()?,
                &provider_repository_id,
                &remote_pull_request_id,
            )
        })
        .await
    }

    pub async fn find_pull_request_by_provider_repository_and_number(
        &self,
        provider_repository_id: RecordId,
        number: i32,
    ) -> Result<Option<PullRequestRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            store::find_pull_request_by_provider_repository_and_number(
                &durable.snapshot()?,
                &provider_repository_id,
                number,
            )
        })
        .await
    }

    pub async fn save_review_draft(
        &self,
        draft: ReviewDraftRecord,
        comments: Vec<DraftCommentRecord>,
    ) -> Result<usize> {
        self.write(payload_bytes_of(&(&draft, &comments))?, move |connection| {
            store::save_review_draft(connection, &draft, &comments)
        })
        .await
    }

    pub async fn find_review_draft(&self, id: RecordId) -> Result<Option<ReviewDraftRecord>> {
        self.read(move |connection| store::find_review_draft(connection, &id)).await
    }

    pub async fn find_review_draft_submission_started_at(
        &self,
        id: RecordId,
    ) -> Result<Option<i64>> {
        self.read(move |connection| store::find_review_draft_submission_started_at(connection, &id))
            .await
    }

    pub async fn list_review_drafts_for_pull_request(
        &self,
        pull_request_id: RecordId,
    ) -> Result<Vec<ReviewDraftRecord>> {
        self.read(move |connection| {
            store::list_review_drafts_for_pull_request(connection, &pull_request_id)
        })
        .await
    }

    pub async fn list_review_drafts_by_state(
        &self,
        state: ReviewDraftState,
    ) -> Result<Vec<ReviewDraftRecord>> {
        self.read(move |connection| store::list_review_drafts_by_state(connection, state)).await
    }

    pub async fn append_draft_comment(&self, comment: DraftCommentRecord) -> Result<AnchorState> {
        self.write(payload_bytes_of(&comment)?, move |connection| {
            store::append_draft_comment(connection, &comment)
        })
        .await
    }

    pub async fn list_draft_comments(
        &self,
        review_draft_id: RecordId,
    ) -> Result<Vec<StoredDraftComment>> {
        self.read(move |connection| store::list_draft_comments(connection, &review_draft_id)).await
    }

    pub async fn count_draft_comments(&self, review_draft_id: RecordId) -> Result<i64> {
        self.read(move |connection| store::count_draft_comments(connection, &review_draft_id)).await
    }

    pub async fn transition_review_draft_state(
        &self,
        id: RecordId,
        expected: ReviewDraftState,
        next: ReviewDraftState,
        updated_at: i64,
    ) -> Result<()> {
        self.with_writer_state(move |state| {
            store::transition_review_draft_state(
                state.connection()?,
                &id,
                expected,
                next,
                updated_at,
            )?;
            Ok(())
        })
        .await
    }

    pub async fn recover_interrupted_review_draft_submission(
        &self,
        id: RecordId,
        recovered_at: i64,
    ) -> Result<()> {
        self.with_writer_state(move |state| {
            let _owner = if state.gui_owner_lock.is_some() {
                None
            } else {
                Some(acquire_gui_owner_lock(&state.path)?)
            };
            let _submission = acquire_review_submission_lock(&state.path, true)?;
            store::transition_review_draft_state(
                state.connection()?,
                &id,
                ReviewDraftState::Submitting,
                ReviewDraftState::Unconfirmed,
                recovered_at,
            )
        })
        .await
    }

    pub async fn begin_review_draft_submission(
        &self,
        id: RecordId,
        expected_pull_request_id: RecordId,
        updated_at: i64,
        server_started_at: Option<i64>,
    ) -> Result<(ReviewDraftRecord, Vec<StoredDraftComment>, ReviewSubmissionGuard)> {
        self.with_writer_state(move |state| {
            let lock = acquire_review_submission_lock(&state.path, false)?;
            let result = store::begin_review_draft_submission(
                state.connection()?,
                &id,
                &expected_pull_request_id,
                updated_at,
                server_started_at,
            )?;
            Ok((result.0, result.1, ReviewSubmissionGuard { _lock: lock }))
        })
        .await
    }

    pub async fn discard_review_draft(&self, id: RecordId, discarded_at: i64) -> Result<()> {
        self.write(payload_bytes_of(&(&discarded_at, &id))?, move |connection| {
            store::discard_review_draft(connection, &id, discarded_at)
        })
        .await
    }

    pub async fn confirm_review_draft_submission(
        &self,
        id: RecordId,
        confirmed_at: i64,
    ) -> Result<()> {
        self.with_writer_state(move |state| {
            store::confirm_review_draft_submission(state.connection()?, &id, confirmed_at)?;
            Ok(())
        })
        .await
    }

    pub async fn reopen_unconfirmed_review_draft(
        &self,
        id: RecordId,
        reopened_at: i64,
    ) -> Result<()> {
        self.write(payload_bytes_of(&(&id, &reopened_at))?, move |connection| {
            store::reopen_unconfirmed_review_draft(connection, &id, reopened_at)
        })
        .await
    }

    pub async fn delete_draft_comment(&self, comment_id: RecordId) -> Result<bool> {
        self.write(payload_bytes_of(&comment_id)?, move |connection| {
            store::delete_draft_comment(connection, &comment_id)
        })
        .await
    }

    pub async fn relocate_draft_comment(
        &self,
        comment_id: RecordId,
        line_start: i32,
        line_end: i32,
        anchor_head_oid: CommitOid,
        relocated_at: i64,
    ) -> Result<bool> {
        self.write(
            payload_bytes_of(&(
                &anchor_head_oid,
                &comment_id,
                &line_end,
                &line_start,
                &relocated_at,
            ))?,
            move |connection| {
                store::relocate_draft_comment(
                    connection,
                    &comment_id,
                    line_start,
                    line_end,
                    &anchor_head_oid,
                    relocated_at,
                )
            },
        )
        .await
    }

    pub async fn relocate_draft_comment_if_current(
        &self,
        expected_draft: ReviewDraftRecord,
        expected_comment: StoredDraftComment,
        line_start: i32,
        line_end: i32,
        anchor_head_oid: CommitOid,
        relocated_at: i64,
    ) -> Result<bool> {
        self.write(payload_bytes_of(&(&expected_draft, &expected_comment))?, move |connection| {
            store::relocate_draft_comment_if_current(
                connection,
                &expected_draft,
                &expected_comment,
                line_start,
                line_end,
                &anchor_head_oid,
                relocated_at,
            )
        })
        .await
    }

    pub async fn upsert_saved_pr_view(&self, record: SavedPrViewRecord) -> Result<()> {
        self.write(payload_bytes_of(&record)?, move |connection| {
            store::upsert_saved_pr_view(connection, &record)
        })
        .await
    }

    pub async fn upsert_saved_pr_view_for_account(
        &self,
        account_id: RecordId,
        record: SavedPrViewRecord,
    ) -> Result<()> {
        self.write(payload_bytes_of(&record)?, move |connection| {
            store::upsert_saved_pr_view_for_account(connection, &account_id, &record)
        })
        .await
    }

    pub async fn delete_saved_pr_view(&self, account_id: RecordId, id: RecordId) -> Result<()> {
        self.write(payload_bytes_of(&(&account_id, &id))?, move |connection| {
            store::delete_saved_pr_view(connection, &account_id, &id)
        })
        .await
    }

    pub async fn reorder_saved_pr_views(
        &self,
        account_id: RecordId,
        ordered_ids: Vec<RecordId>,
        updated_at: i64,
    ) -> Result<()> {
        self.write(payload_bytes_of(&ordered_ids)?, move |connection| {
            store::reorder_saved_pr_views(connection, &account_id, &ordered_ids, updated_at)
        })
        .await
    }

    pub async fn load_saved_pr_views_owned_by_account(
        &self,
        account_id: RecordId,
    ) -> Result<SavedPrViewLoad> {
        self.read(move |connection| {
            store::load_saved_pr_views_owned_by_account(connection, &account_id)
        })
        .await
    }

    pub async fn count_pull_requests_matching_filter_for_accounts(
        &self,
        account_ids: Vec<RecordId>,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatchCount> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            let stacks = stack_branch_index(&durable)?;
            store::count_pull_requests_matching_filter_for_accounts(
                connection,
                &account_ids,
                &filter,
                &stacks,
            )
        })
        .await
    }

    pub async fn load_saved_pr_views(&self) -> Result<SavedPrViewLoad> {
        self.read(store::load_saved_pr_views).await
    }

    pub async fn load_saved_pr_views_for_account(
        &self,
        account_id: RecordId,
    ) -> Result<SavedPrViewLoad> {
        self.read(move |connection| store::load_saved_pr_views_for_account(connection, &account_id))
            .await
    }

    pub async fn find_saved_pr_view(&self, id: RecordId) -> Result<Option<SavedPrViewRecord>> {
        self.read(move |connection| store::find_saved_pr_view(connection, &id)).await
    }

    pub async fn find_saved_pr_view_for_account(
        &self,
        account_id: RecordId,
        id: RecordId,
    ) -> Result<Option<SavedPrViewRecord>> {
        self.read(move |connection| {
            store::find_saved_pr_view_for_account(connection, &account_id, &id)
        })
        .await
    }

    pub async fn list_pull_requests_matching_saved_view(
        &self,
        scope: RecordId,
        saved_view_id: RecordId,
    ) -> Result<SavedPrViewMatches> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            let stacks = stack_branch_index(&durable)?;
            store::list_pull_requests_matching_saved_view(
                connection,
                &scope,
                &saved_view_id,
                &stacks,
            )
        })
        .await
    }

    pub async fn seed_default_presets_once(
        &self,
        account: ProviderAccountRecord,
        seeded_at: i64,
    ) -> Result<PresetSeedOutcome> {
        self.write(payload_bytes_of(&account)?, move |connection| {
            store::seed_default_presets_once(connection, &account, seeded_at)
        })
        .await
    }

    pub async fn begin_pull_request_refresh(
        &self,
        scope: PullRequestSyncScope,
        started_at: i64,
    ) -> Result<PullRequestSyncState> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&scope, &started_at))?, move |_| {
            store::begin_pull_request_refresh(&durable, &scope, started_at)
        })
        .await
    }

    pub async fn begin_pull_request_full_refresh(
        &self,
        scope: PullRequestSyncScope,
        started_at: i64,
    ) -> Result<PullRequestSyncState> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&scope, &started_at))?, move |_| {
            store::begin_pull_request_full_refresh(&durable, &scope, started_at)
        })
        .await
    }

    pub async fn ingest_pull_request_page(
        &self,
        page: PullRequestPage,
    ) -> Result<PullRequestPageOutcome> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&page)?, move |connection| {
            store::ingest_pull_request_page(&durable, connection, &page)
        })
        .await
    }

    pub async fn fail_pull_request_refresh(
        &self,
        scope: PullRequestSyncScope,
        generation: i64,
        expected_revision: i64,
        failure: PullRequestSyncFailure,
        failed_at: i64,
    ) -> Result<PullRequestSyncState> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&failure)?, move |_| {
            store::fail_pull_request_refresh(
                &durable,
                &scope,
                generation,
                expected_revision,
                failure,
                failed_at,
            )
        })
        .await
    }

    pub async fn find_pull_request_sync_state(
        &self,
        scope: PullRequestSyncScope,
    ) -> Result<Option<PullRequestSyncState>> {
        let durable = self.durable_handle();
        self.read(move |_| store::find_pull_request_sync_state(&durable.snapshot()?, &scope)).await
    }

    pub async fn register_provider_account(
        &self,
        registration: ProviderAccountRegistration,
    ) -> Result<ProviderAccountRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&registration)?, move |_| {
            pull_request_cache::register_provider_account(&durable, &registration)
        })
        .await
    }

    pub async fn register_pull_request_cache(
        &self,
        registration: PullRequestCacheRegistration,
    ) -> Result<RegisteredPullRequestCache> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&registration)?, move |_| {
            pull_request_cache::register_pull_request_cache(&durable, &registration)
        })
        .await
    }

    pub async fn rebind_pull_request_cache_account(
        &self,
        expected: ProviderAccountRecord,
        replacement: CredentialReference,
    ) -> Result<ProviderAccountRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&expected, &replacement))?, move |_| {
            pull_request_cache::rebind_pull_request_cache_account(&durable, &expected, &replacement)
        })
        .await
    }

    pub async fn read_pull_request_cache(
        &self,
        scope: PullRequestSyncScope,
        after: Option<PullRequestCacheCursor>,
    ) -> Result<PullRequestCacheSnapshot> {
        let durable = self.durable_handle();
        self.read(move |_| {
            pull_request_cache::read_pull_request_cache(
                &durable.snapshot()?,
                &scope,
                after.as_ref(),
            )
        })
        .await
    }

    pub async fn read_pull_request_cache_filtered(
        &self,
        scope: PullRequestSyncScope,
        state: Option<PullRequestState>,
        after: Option<PullRequestCacheCursor>,
    ) -> Result<PullRequestCacheSnapshot> {
        let durable = self.durable_handle();
        self.read(move |_| {
            pull_request_cache::read_pull_request_cache_filtered(
                &durable.snapshot()?,
                &scope,
                state,
                after.as_ref(),
            )
        })
        .await
    }

    pub async fn list_pull_request_cache_targets(
        &self,
        after: Option<PullRequestCacheTargetCursor>,
    ) -> Result<PullRequestCacheTargets> {
        let durable = self.durable_handle();
        self.read(move |_| {
            pull_request_cache::list_pull_request_cache_targets(
                &durable.snapshot()?,
                after.as_ref(),
            )
        })
        .await
    }

    pub async fn next_conflict_retry_after(
        &self,
        provider_account_id: RecordId,
    ) -> Result<Option<i64>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            pull_request_cache::next_conflict_retry_after(
                &durable.snapshot()?,
                &provider_account_id,
            )
        })
        .await
    }

    pub async fn backup_to(&self, destination: PathBuf) -> Result<()> {
        self.with_unlocked_writer_state(move |state| {
            // see NGG-2262
            state.witness.verify(&state.path)?;
            checkpoint(state.connection()?)?;
            backup_to(&state.path, &destination)
        })
        .await
    }

    pub async fn restore_from(&self, source: PathBuf) -> Result<()> {
        let cache = Arc::clone(&self.review_page_cache);
        let restored = self
            .with_unlocked_writer_state(move |state| {
                restore_database(state, &source)?;
                cache
                    .lock()
                    .map_err(|_| {
                        sql_failure(
                            REVIEW_ANALYSIS_DECODE_OPERATION,
                            SQL_DATABASE_SUBJECT,
                            "review analysis page cache lock is poisoned".to_owned(),
                        )
                    })?
                    .clear();
                Ok(())
            })
            .await;
        let reopened = self.profile_changes.reopen();
        restored.and(reopened)
    }

    pub async fn list_repository_configurations(
        &self,
        repository_identity: &str,
    ) -> Result<Vec<RepositoryConfiguration>> {
        let identity = repository_identity.to_owned();
        let durable = self.durable_handle();
        self.read(move |_| {
            durable_blob::list_plain(
                &durable.snapshot()?,
                &REPOSITORY_CONFIGURATION,
                &RecordKey::new().text(&identity),
            )?
            .into_iter()
            .map(|row| crate::repository_configuration::decode(&identity, &row.key, &row.payload))
            .collect()
        })
        .await
    }

    pub async fn close(&self) -> Result<()> {
        if let Some(watcher) = &self.recovery_watcher {
            watcher.stop();
        }
        let stopped = self.profile_changes.stop();
        let engine_closed = self.durable.close();
        self.with_unlocked_writer_state(WorkerState::close).await.and(stopped).and(engine_closed)
    }

    pub fn review_draft_recovery_status(&self) -> Result<bool> {
        match &self.recovery_watcher {
            Some(watcher) => watcher.status.borrow().clone(),
            None => Ok(true),
        }
    }

    pub async fn claim_pull_request_inbox_poll(
        &self,
        account: RecordId,
        now: i64,
        minimum_delay_seconds: u32,
    ) -> Result<PullRequestInboxPollClaim> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&account, &minimum_delay_seconds, &now))?, move |_| {
            pull_request_inbox_poll::claim_pull_request_inbox_poll(
                &durable,
                &account,
                now,
                minimum_delay_seconds,
            )
        })
        .await
    }

    pub async fn extend_pull_request_inbox_poll(
        &self,
        account: RecordId,
        next_poll_at: i64,
    ) -> Result<i64> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&account, &next_poll_at))?, move |_| {
            pull_request_inbox_poll::extend_pull_request_inbox_poll(
                &durable,
                &account,
                next_poll_at,
            )
        })
        .await
    }

    pub async fn begin_pull_request_inbox_sweep(
        &self,
        provider_account_id: RecordId,
        bucket: PullRequestInboxBucket,
        started_at: i64,
    ) -> Result<PullRequestInboxSweep> {
        self.maintenance(
            payload_bytes_of(&(&bucket, &provider_account_id, &started_at))?,
            move |connection| {
                pull_request_inbox::begin_pull_request_inbox_sweep(
                    connection,
                    &provider_account_id,
                    bucket,
                    started_at,
                )
            },
        )
        .await
    }

    pub async fn apply_pull_request_inbox_page(
        &self,
        sweep: PullRequestInboxSweep,
        items: Vec<PullRequestInboxObservation>,
        observed_at: i64,
    ) -> Result<PullRequestInboxPageOutcome> {
        self.write(payload_bytes_of(&(&sweep, &items))?, move |connection| {
            pull_request_inbox::apply_pull_request_inbox_page(
                connection,
                &sweep,
                &items,
                observed_at,
            )
        })
        .await
    }

    pub async fn finish_pull_request_inbox_sweep(
        &self,
        sweep: PullRequestInboxSweep,
        outcome: PullRequestInboxSweepOutcome,
        finished_at: i64,
    ) -> Result<PullRequestInboxSweepFinish> {
        self.maintenance(payload_bytes_of(&(&sweep, &outcome))?, move |connection| {
            pull_request_inbox::finish_pull_request_inbox_sweep(
                connection,
                &sweep,
                outcome,
                finished_at,
            )
        })
        .await
    }

    pub async fn list_pull_request_inbox(
        &self,
        provider_account_ids: Vec<RecordId>,
        bucket: PullRequestInboxBucket,
        filter: PrInboxFilter,
        limit: u32,
    ) -> Result<PullRequestInboxListing> {
        let durable = self.durable_handle();
        self.read(move |connection| {
            let stacks = stack_branch_index(&durable)?;
            pull_request_inbox::list_pull_request_inbox(
                connection,
                &provider_account_ids,
                bucket,
                &filter,
                limit,
                &stacks,
            )
        })
        .await
    }

    pub async fn upsert_saved_pr_inbox_filter(
        &self,
        record: SavedPrInboxFilterRecord,
    ) -> Result<()> {
        pr_inbox_filters::upsert_saved_pr_inbox_filter(self, &record)
    }

    pub async fn load_saved_pr_inbox_filters(&self) -> Result<SavedPrInboxFilterLoad> {
        pr_inbox_filters::load_saved_pr_inbox_filters(self)
    }

    pub async fn delete_saved_pr_inbox_filter(&self, id: RecordId) -> Result<()> {
        pr_inbox_filters::delete_saved_pr_inbox_filter(self, &id)
    }

    pub async fn get_pr_inbox_last_used_filter(
        &self,
    ) -> Result<Option<PrInboxLastUsedFilterRecord>> {
        pr_inbox_filters::get_pr_inbox_last_used_filter(self)
    }

    pub async fn set_pr_inbox_last_used_filter(
        &self,
        record: PrInboxLastUsedFilterRecord,
    ) -> Result<()> {
        pr_inbox_filters::set_pr_inbox_last_used_filter(self, &record)
    }

    pub async fn replace_provider_account_teams(
        &self,
        provider_account_id: RecordId,
        teams: ViewerTeams,
        refreshed_at: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&teams)?, move |_| {
            provider_account_teams::replace_provider_account_teams(
                &durable,
                &provider_account_id,
                &teams,
                refreshed_at,
            )
        })
        .await
    }

    pub async fn replace_provider_account_teams_if_newer(
        &self,
        provider_account_id: RecordId,
        teams: ViewerTeams,
        refreshed_at: i64,
    ) -> Result<bool> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&teams)?, move |_| {
            provider_account_teams::replace_provider_account_teams_if_newer(
                &durable,
                &provider_account_id,
                &teams,
                refreshed_at,
            )
        })
        .await
    }

    pub async fn clear_provider_account_teams_if_refresh_matches(
        &self,
        provider_account_id: RecordId,
        refreshed_at: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&provider_account_id, &refreshed_at))?, move |_| {
            provider_account_teams::clear_provider_account_teams_if_refresh_matches(
                &durable,
                &provider_account_id,
                refreshed_at,
            )
        })
        .await
    }

    pub async fn find_provider_account_team_refresh(
        &self,
        provider_account_id: RecordId,
    ) -> Result<Option<ProviderAccountTeamRefresh>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            provider_account_teams::find_provider_account_team_refresh(
                &durable.snapshot()?,
                &provider_account_id,
            )
        })
        .await
    }

    pub async fn upsert_conditional_validator(
        &self,
        record: ConditionalValidatorRecord,
    ) -> Result<usize> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| {
            conditional_validators::upsert_conditional_validator(
                durable.handle()?.as_ref(),
                &record,
            )
        })
        .await
    }

    pub async fn load_conditional_validators(
        &self,
        account_scope: String,
    ) -> Result<Vec<ConditionalValidatorRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            conditional_validators::load_conditional_validators(
                durable.handle()?.as_ref(),
                &account_scope,
            )
        })
        .await
    }

    pub async fn delete_conditional_validator(
        &self,
        account_scope: String,
        request_key: String,
    ) -> Result<usize> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&account_scope, &request_key))?, move |_| {
            conditional_validators::delete_conditional_validator(
                durable.handle()?.as_ref(),
                &account_scope,
                &request_key,
            )
        })
        .await
    }

    pub async fn delete_conditional_validators_for_scope(
        &self,
        account_scope: String,
    ) -> Result<usize> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&account_scope)?, move |_| {
            conditional_validators::delete_conditional_validators_for_scope(
                durable.handle()?.as_ref(),
                &account_scope,
            )
        })
        .await
    }

    pub async fn write_stack(&self, record: StackRecord) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| {
            durable.with_engine(|engine| StackGroup::new(engine).write_stack(&record))
        })
        .await
    }

    pub async fn write_stack_at_revision(
        &self,
        record: StackRecord,
        import: Option<StackImportRecord>,
        expected_revision: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&record, &import))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).write_stack_at_revision(
                    &record,
                    import.as_ref(),
                    expected_revision,
                )
            })
        })
        .await
    }

    pub async fn record_submission_binding(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        branch_name: String,
        binding: crate::sql::stack_records::StackProviderBindingDetails,
        updated_at: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&branch_name, &binding))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).record_submission_binding(
                    &operation_id,
                    &repository_identity,
                    &branch_name,
                    &binding,
                    updated_at,
                )
            })
        })
        .await
    }

    pub async fn create_stack(
        &self,
        record: StackRecord,
        import: Option<StackImportRecord>,
    ) -> Result<bool> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&record, &import))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).create_stack(&record, import.as_ref())
            })
        })
        .await
    }

    pub async fn import_stack(
        &self,
        stack_record: StackRecord,
        import: StackImportRecord,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&stack_record, &import))?, move |_| {
            durable
                .with_engine(|engine| StackGroup::new(engine).import_stack(&stack_record, &import))
        })
        .await
    }

    pub async fn replace_stack_if_unchanged(
        &self,
        expected: StackWithImport,
        replacement: StackRecord,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&expected, &replacement))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).replace_stack_if_unchanged(&expected, &replacement)
            })
        })
        .await
    }

    pub async fn rename_stack(
        &self,
        stack_id: String,
        repository_identity: String,
        expected_display_name: Option<String>,
        display_name: String,
        updated_at: i64,
    ) -> Result<StackWithImport> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&expected_display_name, &display_name))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).rename_stack(
                    &stack_id,
                    &repository_identity,
                    expected_display_name.as_deref(),
                    &display_name,
                    updated_at,
                )
            })
        })
        .await
    }

    pub async fn apply_stack_import(&self, application: StackImportApplication) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&application)?, move |_| {
            durable.with_engine(|engine| StackGroup::new(engine).apply_stack_import(&application))
        })
        .await
    }

    pub async fn load_stack(
        &self,
        id: String,
        repository_identity: String,
    ) -> Result<Option<StackRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable
                .with_engine(|engine| StackGroup::new(engine).load_stack(&id, &repository_identity))
        })
        .await
    }

    pub async fn load_stack_with_import(
        &self,
        id: String,
        repository_identity: String,
    ) -> Result<Option<StackWithImport>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).load_stack_with_import(&id, &repository_identity)
            })
        })
        .await
    }

    pub async fn list_stacks_for_repository(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).list_stacks_for_repository(&repository_identity)
            })
        })
        .await
    }

    pub async fn stack_revision(&self, repository_identity: String) -> Result<i64> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable
                .with_engine(|engine| StackGroup::new(engine).stack_revision(&repository_identity))
        })
        .await
    }

    pub async fn delete_stack(&self, id: String, repository_identity: String) -> Result<bool> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&id, &repository_identity))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).delete_stack(&id, &repository_identity)
            })
        })
        .await
    }

    pub async fn begin_stack_operation(&self, record: StackOperationRecord) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&record)?, move |_| {
            durable.with_engine(|engine| StackGroup::new(engine).begin_stack_operation(&record))
        })
        .await
    }

    pub async fn complete_stack_restack(
        &self,
        completion: StackRestackCompletion,
    ) -> Result<StackOperationRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&completion)?, move |_| {
            durable
                .with_engine(|engine| StackGroup::new(engine).complete_stack_restack(&completion))
        })
        .await
    }

    pub async fn load_stack_operation_restore_edges(
        &self,
        operation_id: RecordId,
        repository_identity: String,
    ) -> Result<Vec<StackEdgeRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine)
                    .stack_operation_restore_edges(&operation_id, &repository_identity)
            })
        })
        .await
    }

    pub async fn transition_stack_operation_state(
        &self,
        id: RecordId,
        repository_identity: String,
        next_state: StackOperationStateRecord,
        updated_at_unix_ms: i64,
    ) -> Result<StackOperationRecord> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&repository_identity, &next_state))?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).transition_stack_operation_state(
                    &id,
                    &repository_identity,
                    &next_state,
                    updated_at_unix_ms,
                )
            })
        })
        .await
    }

    pub async fn set_stack_operation_step_state(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        ordinal: i32,
        state: StoredStackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(
                &operation_id,
                &ordinal,
                &repository_identity,
                &state,
                &updated_at_unix_ms,
            ))?,
            move |_| {
                durable.with_engine(|engine| {
                    StackGroup::new(engine).set_stack_operation_step_state(
                        &operation_id,
                        &repository_identity,
                        ordinal,
                        state,
                        updated_at_unix_ms,
                    )
                })
            },
        )
        .await
    }

    pub async fn resolve_uncertain_submission_step(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        ordinal: i32,
        state: StoredStackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<StackOperationRecord> {
        let durable = self.durable_handle();
        self.write(
            payload_bytes_of(&(
                &operation_id,
                &ordinal,
                &repository_identity,
                &state,
                &updated_at_unix_ms,
            ))?,
            move |_| {
                durable.with_engine(|engine| {
                    StackGroup::new(engine).resolve_uncertain_submission_step(
                        &operation_id,
                        &repository_identity,
                        ordinal,
                        state,
                        updated_at_unix_ms,
                    )
                })
            },
        )
        .await
    }

    pub async fn append_stack_operation_steps(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        steps: Vec<StackOperationStepRecord>,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&steps)?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).append_stack_operation_steps(
                    &operation_id,
                    &repository_identity,
                    &steps,
                    updated_at_unix_ms,
                )
            })
        })
        .await
    }

    pub async fn find_stack_operation(
        &self,
        id: RecordId,
        repository_identity: String,
    ) -> Result<Option<StackOperationRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).find_stack_operation(&id, &repository_identity)
            })
        })
        .await
    }

    pub async fn list_incomplete_stack_operations(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackOperationRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).list_incomplete_stack_operations(&repository_identity)
            })
        })
        .await
    }

    pub async fn stack_operation_in_flight(
        &self,
        repository_identity: String,
        stack_id: String,
    ) -> Result<Option<String>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).stack_operation_in_flight(&stack_id, &repository_identity)
            })
        })
        .await
    }

    pub async fn list_recoverable_stack_operations(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackOperationRecord>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).list_recoverable_stack_operations(&repository_identity)
            })
        })
        .await
    }

    pub async fn list_stack_operation_ids_for_stack(
        &self,
        stack_id: String,
        repository_identity: String,
    ) -> Result<Vec<RecordId>> {
        let durable = self.durable_handle();
        self.read(move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine)
                    .list_stack_operation_ids_for_stack(&stack_id, &repository_identity)
            })
        })
        .await
    }

    pub async fn prune_stack_operation_retention(
        &self,
        repository_identity: String,
    ) -> Result<usize> {
        let durable = self.durable_handle();
        self.maintenance(payload_bytes_of(&repository_identity)?, move |_| {
            durable.with_engine(|engine| {
                StackGroup::new(engine).prune_stack_operation_retention(&repository_identity)
            })
        })
        .await
    }

    pub(crate) async fn read<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        let (responder, response) = oneshot::channel::<Result<T>>();
        let budget_log = Arc::clone(&self.job_budget_log);
        self.dispatch_read(Box::new(move |state| {
            let outcome = budget_log.measure(JobKind::Read, std::any::type_name::<F>(), || {
                contain_job_panic(|| run_read_transaction(state.connection()?, work))
            });
            drop(responder.send(outcome));
        }))?;
        Self::await_response(response).await
    }

    pub(crate) async fn write<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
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
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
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
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        forbid_worker_reentry()?;
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        let budget_log = Arc::clone(&self.job_budget_log);
        self.dispatch_read(Box::new(move |state| {
            let outcome = budget_log.measure(JobKind::Read, std::any::type_name::<F>(), || {
                contain_job_panic(|| run_read_transaction(state.connection()?, work))
            });
            drop(responder.send(outcome));
        }))?;
        Self::receive_blocking(&response)
    }

    pub(crate) fn write_blocking<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        self.run_writer_blocking(WriterLane::Interactive, payload.with_environment(&work), work)
    }

    pub(crate) fn exclusive_write_blocking<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        forbid_worker_reentry()?;
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        let budget_log = Arc::clone(&self.job_budget_log);
        let lane = WriterLane::Interactive;
        self.dispatch_write(
            lane,
            WriterJob::exclusive(Box::new(move |state| {
                let outcome =
                    budget_log.measure(lane.job_kind(), std::any::type_name::<F>(), || {
                        contain_job_panic(|| state.locked(|state| work(state.connection()?)))
                    });
                drop(responder.send(outcome));
            })),
        )?;
        Self::receive_blocking(&response)
    }

    pub(crate) fn maintenance_blocking<T, F>(&self, payload: PayloadBytes, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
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
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        forbid_worker_reentry()?;
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        self.dispatch_write(
            lane,
            batched_job(
                lane.job_kind(),
                std::any::type_name::<F>(),
                payload_bytes,
                Arc::clone(&self.job_budget_log),
                work,
                move |outcome| drop(responder.send(outcome)),
            ),
        )?;
        Self::receive_blocking(&response)
    }

    fn receive_blocking<T>(response: &std::sync::mpsc::Receiver<Result<T>>) -> Result<T> {
        response.recv().map_err(|_| {
            sql_failure(DISPATCH_OPERATION, SQL_DATABASE_SUBJECT, RESPONSE_LOST.to_owned())
        })?
    }

    async fn with_writer_state<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut WorkerState) -> Result<T> + Send + 'static,
    {
        self.run_writer(WriterLane::Interactive, std::any::type_name::<F>(), move |state| {
            state.locked(work)
        })
        .await
    }

    async fn with_unlocked_writer_state<T, F>(&self, work: F) -> Result<T>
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
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        let (responder, response) = oneshot::channel::<Result<T>>();
        self.dispatch_write(
            lane,
            batched_job(
                lane.job_kind(),
                operation,
                payload_bytes,
                Arc::clone(&self.job_budget_log),
                work,
                move |outcome| drop(responder.send(outcome)),
            ),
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
        let budget_log = Arc::clone(&self.job_budget_log);
        self.dispatch_write(
            lane,
            WriterJob::exclusive(Box::new(move |state| {
                let outcome = budget_log
                    .measure(lane.job_kind(), operation, || contain_job_panic(|| work(state)));
                drop(responder.send(outcome));
            })),
        )?;
        Self::await_response(response).await
    }

    async fn await_response<T>(response: oneshot::Receiver<Result<T>>) -> Result<T> {
        match response.await {
            Ok(outcome) => outcome,
            Err(_) => Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                RESPONSE_LOST.to_string(),
            )),
        }
    }

    fn dispatch_write(&self, lane: WriterLane, job: WriterJob) -> Result<()> {
        self.count_round_trip();
        self.writer_lanes.push(lane as usize, job).map_err(|refusal| self.refused(refusal))
    }

    fn dispatch_read(&self, job: ReadJob) -> Result<()> {
        self.count_round_trip();
        self.read_lane.push(READER_LANE, job).map_err(|refusal| self.refused(refusal))
    }

    fn count_round_trip(&self) {
        #[cfg(feature = "test-support")]
        self.dispatched_round_trips.fetch_add(1, Ordering::SeqCst);
    }

    fn refused(&self, refusal: LaneRefusal) -> Error {
        #[cfg(feature = "test-support")]
        self.dispatched_round_trips.fetch_sub(1, Ordering::SeqCst);
        match refusal {
            LaneRefusal::Saturated { queued, capacity } => {
                Error::SchedulerSaturated { queued, capacity }
            }
            LaneRefusal::Closed => {
                sql_failure(DISPATCH_OPERATION, SQL_DATABASE_SUBJECT, WORKER_STOPPED.to_string())
            }
        }
    }
}

fn forbid_worker_reentry() -> Result<()> {
    if ON_SQL_WORKER.get() {
        return Err(sql_failure(
            DISPATCH_OPERATION,
            SQL_DATABASE_SUBJECT,
            "synchronous SQL worker reentry is forbidden".to_owned(),
        ));
    }
    Ok(())
}

fn run_read_transaction<T, F>(connection: &mut SqliteConnection, work: F) -> Result<T>
where
    F: FnOnce(&mut SqliteConnection) -> Result<T>,
{
    connection
        .transaction::<T, ReadTransactionFailure, _>(|connection| {
            work(connection).map_err(ReadTransactionFailure::Work)
        })
        .map_err(|failure| match failure {
            ReadTransactionFailure::Work(error) => error,
            ReadTransactionFailure::Database(error) => {
                sql_failure(READ_TRANSACTION_OPERATION, SQL_DATABASE_SUBJECT, error.to_string())
            }
        })
}
