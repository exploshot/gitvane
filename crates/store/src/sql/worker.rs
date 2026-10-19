use std::any::Any;
use std::cell::Cell;
#[cfg(unix)]
use std::collections::HashMap;
#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::Weak;
#[cfg(any(unix, feature = "test-support"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(unix)]
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(feature = "test-support")]
use diesel::connection::InstrumentationEvent;
use diesel::prelude::*;
#[cfg(unix)]
use notify::{EventKind, RecursiveMode, Watcher, event::ModifyKind};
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
#[cfg(all(unix, feature = "test-support"))]
use tokio::sync::Notify;
use tokio::sync::{mpsc, oneshot, watch};

use crate::secure_fs::{
    create_private_directory, create_private_staging_file, restrict_existing_sqlite_file,
};
use crate::sql::backup::{RestoreCandidate, backup_to};
use crate::sql::bus::{
    self, BusClock, StoredBusAck, StoredBusClaim, StoredBusConversationRow, StoredBusDelivery,
    StoredBusMailbox, StoredBusMailboxRevision, StoredBusPageRow, StoredBusRetentionOutcome,
    StoredBusRunPrincipal, StoredBusSend, StoredBusSendContext, StoredBusSendDecision,
    StoredBusSendOutcome, StoredBusSendRequest, SystemBusClock,
};
use crate::sql::conditional_validators;
use crate::sql::connection::{checkpoint, establish};
use crate::sql::dropped_entity_change;
use crate::sql::durable_records;
use crate::sql::error::{bounded_value, sql_err, sql_failure};
use crate::sql::filter::{SavedPrViewLoad, SavedPrViewRecord};
use crate::sql::local_checks;
use crate::sql::migrate::{apply_migrations, apply_peer_migrations};
use crate::sql::open::{
    GuiOwnerLock, ReviewSubmissionLock, acquire_gui_owner_lock, acquire_review_submission_lock,
    open_migrated, restrict_sidecars, sidecar_path, sql_database_path, with_migration_lock,
};
use crate::sql::presets::PresetSeedOutcome;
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
use crate::sql::pull_request_inbox_filters::{
    self, PrInboxLastUsedFilterRecord, SavedPrInboxFilterLoad, SavedPrInboxFilterRecord,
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
    ReviewComparisonCapture, ReviewPageCache, ReviewPublicationBaseline, ReviewPublicationSelector,
};
use crate::sql::stack;
use crate::sql::stack::StackImportApplication;
use crate::sql::stack_operation;
use crate::sql::stack_operation::StackRestackCompletion;
use crate::sql::stack_records::{
    StackEdgeRecord, StackImportRecord, StackOperationRecord, StackOperationStateRecord,
    StackOperationStepRecord, StackRecord, StackWithImport,
};
use crate::sql::stack_resolution;
use crate::sql::store;
use crate::sql::tables::{DURABLE_REPOSITORY_CONFIGURATION_TABLE, SQL_DATABASE_SUBJECT};
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, LocalDirectoryPath, ProviderHost,
    PullRequestInboxBucket, PullRequestState, PullRequestSyncFailure, RecordId, ReviewDraftState,
    StoredProviderKind, StoredStackStepState,
};
use shared_types::repository_configuration::{RepositoryConfiguration, SCOPE_KEY_SEPARATOR};

pub const SQL_WORKER_QUEUE_CAPACITY: u32 = 256;

const SQL_WORKER_THREAD_NAME: &str = "ngg-sql-store";
const DISPATCH_OPERATION: &str = "sql_store_dispatch";
const SPAWN_OPERATION: &str = "sql_store_spawn";
const WORKER_STOPPED: &str = "sql store worker is no longer running";
const RESPONSE_LOST: &str = "sql store worker dropped the response channel";
const CONNECTION_POISONED: &str = "sql store connection was not reopened after a restore";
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
const QUEUE_STEP: u32 = 1;
const PEER_MIGRATION_OPERATION: &str = "sql_peer_initial_migration";
const PEER_MIGRATION_STAGE_SUFFIX: &str = "-peer-migration-";
const PEER_MIGRATION_RANDOM_BYTES: usize = 16;
const REVIEW_ANALYSIS_DECODE_OPERATION: &str = "review_analysis_decode";
const RECOVERY_RETRY_INTERVAL: Duration = Duration::from_millis(25);
const _: () = assert!(SQL_WORKER_QUEUE_CAPACITY > 0);

type Job = Box<dyn FnOnce(&mut WorkerState) + Send>;

struct WorkerState {
    connection: Option<SqliteConnection>,
    gui_owner_lock: Option<GuiOwnerLock>,
    path: PathBuf,
    closed: bool,
}

impl WorkerState {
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
        let flushed = match self.connection.as_mut() {
            Some(connection) => checkpoint(connection),
            None => Ok(()),
        };
        self.connection = None;
        self.closed = true;
        self.gui_owner_lock = None;
        flushed
    }

    fn reopen(&mut self) -> Result<()> {
        let mut connection = establish(&self.path)?;
        apply_migrations(&mut connection)?;
        restrict_sidecars(&self.path)?;
        self.connection = Some(connection);
        self.closed = false;
        Ok(())
    }
}

thread_local! {
    static ON_SQL_WORKER: Cell<bool> = const { Cell::new(false) };
}

pub struct SqlStore {
    path: PathBuf,
    sender: Option<mpsc::Sender<Job>>,
    worker: Option<std::thread::JoinHandle<()>>,
    recovery_watcher: Option<RecoveryWatcher>,
    bus_enabled: bool,
    queued: Arc<AtomicU32>,
    review_page_cache: Arc<Mutex<ReviewPageCache>>,
    bus_receipt_changes: watch::Sender<u64>,
    #[cfg(feature = "test-support")]
    dispatched_round_trips: AtomicU64,
    #[cfg(feature = "test-support")]
    review_analysis_loads: AtomicU64,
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
    lock: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    wake: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    notification: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    signal: Arc<FlowExecutionLockSignal>,
    #[cfg(unix)]
    owner: u64,
}

pub struct FlowExecutionDecisionLock {
    #[cfg(unix)]
    lock: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    wake: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    notification: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    signal: Arc<FlowExecutionLockSignal>,
    #[cfg(unix)]
    owner: u64,
}

const FLOW_EXECUTION_DRIVER_LOCK_OPERATION: &str = "sql_flow_execution_driver_lock";
const FLOW_EXECUTION_DECISION_LOCK_OPERATION: &str = "sql_flow_execution_decision_lock";
#[cfg(unix)]
const FLOW_EXECUTION_LOCK_RELEASE_MARKER: u8 = 1;
#[cfg(unix)]
const FLOW_EXECUTION_NO_LOCK_OWNER: u64 = 0;
#[cfg(unix)]
const FLOW_EXECUTION_LOCK_OWNER_STEP: u64 = 1;
#[cfg(unix)]
const FLOW_EXECUTION_LOCK_WAKE_SUFFIX: &str = ".wake";
#[cfg(unix)]
const FLOW_EXECUTION_WAKE_FILE_INVALID: &str = "flow lock wake path is not a private FIFO";
#[cfg(unix)]
const FLOW_EXECUTION_LOCK_MONITOR_THREAD_NAME: &str = "flow-lock-monitor";
#[cfg(unix)]
const FLOW_EXECUTION_LOCK_PROBE_INTERVAL: Duration = Duration::from_millis(25);
#[cfg(unix)]
const FLOW_EXECUTION_WAKE_MODE: libc::mode_t = 0o600;
#[cfg(unix)]
const FLOW_EXECUTION_FILE_MODE_MASK: u32 = 0o777;
#[cfg(unix)]
static FLOW_EXECUTION_LOCK_SIGNALS: OnceLock<
    Mutex<HashMap<PathBuf, Weak<FlowExecutionLockSignal>>>,
> = OnceLock::new();
#[cfg(all(unix, feature = "test-support"))]
static FLOW_EXECUTION_LOCK_EOF_PROBES: OnceLock<Mutex<HashMap<PathBuf, Weak<Notify>>>> =
    OnceLock::new();
#[cfg(unix)]
struct FlowExecutionLockSignal {
    current_owner: AtomicU64,
    next_owner: AtomicU64,
    acquisition: Mutex<()>,
    released: watch::Sender<()>,
    monitor: Mutex<FlowExecutionLockMonitorState>,
    monitor_error: Mutex<Option<String>>,
}
#[cfg(unix)]
struct FlowExecutionLockMonitorState {
    waiters: usize,
    worker: Option<FlowExecutionLockMonitor>,
}
#[cfg(unix)]
struct FlowExecutionLockMonitor {
    cancel: std_mpsc::Sender<()>,
    worker: std::thread::JoinHandle<()>,
}
#[cfg(unix)]
struct FlowExecutionLockWaiter {
    signal: Arc<FlowExecutionLockSignal>,
}

#[cfg(unix)]
impl Drop for FlowExecutionLockWaiter {
    fn drop(&mut self) {
        let mut monitor = match self.signal.monitor.lock() {
            Ok(monitor) => monitor,
            Err(_) => std::process::abort(),
        };
        monitor.waiters = match monitor.waiters.checked_sub(1) {
            Some(waiters) => waiters,
            None => std::process::abort(),
        };
        if monitor.waiters == 0
            && let Some(worker) = monitor.worker.take()
        {
            let _cancelled = worker.cancel.send(());
            if worker.worker.join().is_err() {
                std::process::abort();
            }
        }
    }
}

#[cfg(unix)]
fn register_flow_execution_lock_waiter(
    signal: &Arc<FlowExecutionLockSignal>,
    operation: &'static str,
) -> Result<FlowExecutionLockWaiter> {
    let mut monitor = signal.monitor.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    monitor.waiters = monitor
        .waiters
        .checked_add(1)
        .ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
    Ok(FlowExecutionLockWaiter { signal: Arc::clone(signal) })
}
#[cfg(unix)]
struct FlowExecutionFileLock {
    lock: std::os::fd::OwnedFd,
    wake: std::os::fd::OwnedFd,
    notification: std::os::fd::OwnedFd,
    signal: Arc<FlowExecutionLockSignal>,
    owner: u64,
}
#[cfg(unix)]
impl Drop for FlowExecutionDriverLock {
    fn drop(&mut self) {
        release_flow_execution_file_lock(&self.lock);
        drop(self.lock.take());
        notify_flow_execution_lock_release(&mut self.notification, &self.signal);
        drop(self.wake.take());
        let _released_owner = self.signal.current_owner.compare_exchange(
            self.owner,
            FLOW_EXECUTION_NO_LOCK_OWNER,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.signal.released.send_replace(());
    }
}

#[cfg(unix)]
impl Drop for FlowExecutionDecisionLock {
    fn drop(&mut self) {
        release_flow_execution_file_lock(&self.lock);
        drop(self.lock.take());
        notify_flow_execution_lock_release(&mut self.notification, &self.signal);
        drop(self.wake.take());
        let _released_owner = self.signal.current_owner.compare_exchange(
            self.owner,
            FLOW_EXECUTION_NO_LOCK_OWNER,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.signal.released.send_replace(());
    }
}

#[cfg(unix)]
fn notify_flow_execution_lock_release(
    notification: &mut Option<std::os::fd::OwnedFd>,
    signal: &FlowExecutionLockSignal,
) {
    if let Some(notification) = notification.take() {
        let notified = rustix::io::write(&notification, &[FLOW_EXECUTION_LOCK_RELEASE_MARKER]);
        if !matches!(notified, Ok(1)) {
            signal.released.send_replace(());
            return;
        }
    }
    signal.released.send_replace(());
}

#[cfg(unix)]
fn ensure_flow_execution_lock_monitor(
    lock_path: &Path,
    signal: &Arc<FlowExecutionLockSignal>,
    operation: &'static str,
) -> Result<()> {
    use rustix::fs::{FlockOperation, Mode, OFlags, open};

    let monitor_error =
        signal.monitor_error.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if let Some(error) = monitor_error.as_ref() {
        return Err(sql_failure(operation, SQL_DATABASE_SUBJECT, error.clone()));
    }
    drop(monitor_error);
    crate::secure_fs::create_private_file(lock_path)?;
    let lock = open(lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    let mut monitor = signal.monitor.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if monitor.worker.is_some() {
        return Ok(());
    }
    let (cancel, cancellation) = std_mpsc::channel();
    let monitor_signal = Arc::clone(signal);
    let worker = std::thread::Builder::new()
        .name(FLOW_EXECUTION_LOCK_MONITOR_THREAD_NAME.to_owned())
        .spawn(move || {
            loop {
                let result = rustix::fs::flock(&lock, FlockOperation::NonBlockingLockExclusive)
                    .and_then(|()| rustix::fs::flock(&lock, FlockOperation::Unlock));
                match result {
                    Ok(()) => {
                        monitor_signal.released.send_replace(());
                    }
                    Err(rustix::io::Errno::WOULDBLOCK) => {}
                    Err(error) => {
                        let mut monitor_error = match monitor_signal.monitor_error.lock() {
                            Ok(monitor_error) => monitor_error,
                            Err(_) => std::process::abort(),
                        };
                        *monitor_error = Some(error.to_string());
                        monitor_signal.released.send_replace(());
                        break;
                    }
                }
                match cancellation.recv_timeout(FLOW_EXECUTION_LOCK_PROBE_INTERVAL) {
                    Ok(()) | Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        })
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    monitor.worker = Some(FlowExecutionLockMonitor { cancel, worker });
    Ok(())
}

#[cfg(all(unix, feature = "test-support"))]
fn flow_execution_lock_eof_probe(path: &Path, operation: &'static str) -> Result<Arc<Notify>> {
    let probes = FLOW_EXECUTION_LOCK_EOF_PROBES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut probes = probes.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    probes.retain(|_, probe| probe.strong_count() > 0);
    let probe = Arc::new(Notify::new());
    probes.insert(path.to_path_buf(), Arc::downgrade(&probe));
    Ok(probe)
}

#[cfg(all(unix, feature = "test-support"))]
fn notify_flow_execution_lock_eof(path: &Path, operation: &'static str) -> Result<()> {
    let probes = FLOW_EXECUTION_LOCK_EOF_PROBES.get_or_init(|| Mutex::new(HashMap::new()));
    let probes = probes.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if let Some(probe) = probes.get(path).and_then(Weak::upgrade) {
        probe.notify_one();
    }
    Ok(())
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
        duplicate_flow_execution_file_lock(&self.lock, FLOW_EXECUTION_DRIVER_LOCK_OPERATION)
    }

    pub fn duplicate_wake_for_test(&self) -> Result<std::os::fd::OwnedFd> {
        duplicate_flow_execution_file_lock(&self.wake, FLOW_EXECUTION_DRIVER_LOCK_OPERATION)
    }

    pub fn suppress_wake_for_test(&mut self) {
        self.wake.take();
        self.notification.take();
    }

    pub fn close_wake_for_test(&mut self) {
        self.wake.take();
    }
}

#[cfg(all(unix, feature = "test-support"))]
impl FlowExecutionDecisionLock {
    pub fn duplicate_descriptor_for_test(&self) -> Result<std::os::fd::OwnedFd> {
        duplicate_flow_execution_file_lock(&self.lock, FLOW_EXECUTION_DECISION_LOCK_OPERATION)
    }

    pub fn duplicate_wake_for_test(&self) -> Result<std::os::fd::OwnedFd> {
        duplicate_flow_execution_file_lock(&self.wake, FLOW_EXECUTION_DECISION_LOCK_OPERATION)
    }

    pub fn suppress_wake_for_test(&mut self) {
        self.wake.take();
        self.notification.take();
    }

    pub fn close_wake_for_test(&mut self) {
        self.wake.take();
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
fn flow_execution_lock_wake_path(lock_path: &Path) -> PathBuf {
    let mut path = lock_path.as_os_str().to_os_string();
    path.push(FLOW_EXECUTION_LOCK_WAKE_SUFFIX);
    PathBuf::from(path)
}

#[cfg(unix)]
fn open_flow_execution_lock_wake(
    lock_path: &Path,
    flags: rustix::fs::OFlags,
    operation: &'static str,
) -> Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open};

    let wake_path = flow_execution_lock_wake_path(lock_path);
    let parent =
        wake_path.parent().ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
    create_private_directory(parent)?;
    let name = CString::new(wake_path.as_os_str().as_bytes())
        .map_err(|error| sql_failure(operation, SQL_DATABASE_SUBJECT, error.to_string()))?;
    let created = unsafe { libc::mkfifo(name.as_ptr(), FLOW_EXECUTION_WAKE_MODE) };
    if created != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error));
        }
    }
    let metadata =
        fs::symlink_metadata(&wake_path).map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if !metadata.file_type().is_fifo()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & FLOW_EXECUTION_FILE_MODE_MASK != crate::secure_fs::PRIVATE_FILE_MODE
    {
        return Err(sql_failure(
            operation,
            SQL_DATABASE_SUBJECT,
            FLOW_EXECUTION_WAKE_FILE_INVALID.to_owned(),
        ));
    }
    let file = fs::File::from(
        open(
            &wake_path,
            flags | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?,
    );
    let opened = file.metadata().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if !opened.file_type().is_fifo()
        || opened.dev() != metadata.dev()
        || opened.ino() != metadata.ino()
    {
        return Err(sql_failure(
            operation,
            SQL_DATABASE_SUBJECT,
            FLOW_EXECUTION_WAKE_FILE_INVALID.to_owned(),
        ));
    }
    Ok(file.into())
}

#[cfg(unix)]
fn flow_execution_lock_signal(
    path: &Path,
    operation: &'static str,
) -> Result<Arc<FlowExecutionLockSignal>> {
    let signals = FLOW_EXECUTION_LOCK_SIGNALS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut signals = signals
        .lock()
        .map_err(|error| sql_failure(operation, SQL_DATABASE_SUBJECT, error.to_string()))?;
    signals.retain(|_, signal| signal.strong_count() > 0);
    if let Some(signal) = signals.get(path).and_then(Weak::upgrade) {
        return Ok(signal);
    }
    let (released, _) = watch::channel(());
    let signal = Arc::new(FlowExecutionLockSignal {
        current_owner: AtomicU64::new(FLOW_EXECUTION_NO_LOCK_OWNER),
        next_owner: AtomicU64::new(FLOW_EXECUTION_NO_LOCK_OWNER),
        acquisition: Mutex::new(()),
        released,
        monitor: Mutex::new(FlowExecutionLockMonitorState { waiters: 0, worker: None }),
        monitor_error: Mutex::new(None),
    });
    signals.insert(path.to_path_buf(), Arc::downgrade(&signal));
    Ok(signal)
}

#[cfg(unix)]
fn acquire_flow_execution_file_lock(
    path: &Path,
    id: AgentRunId,
    suffix: &str,
    operation: &'static str,
) -> Result<Option<FlowExecutionFileLock>> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let lock_path = flow_execution_lock_path(path, id, suffix);
    let signal = flow_execution_lock_signal(&lock_path, operation)?;
    let acquisition =
        signal.acquisition.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    crate::secure_fs::create_private_file(&lock_path)?;
    let wake_reader = open_flow_execution_lock_wake(&lock_path, OFlags::RDONLY, operation)?;
    let wake = open_flow_execution_lock_wake(&lock_path, OFlags::WRONLY, operation)?;
    drop(wake_reader);
    let lock = open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    let acquired = match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            let notification = open(
                &lock_path,
                OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
            let previous = signal
                .next_owner
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |owner| {
                    owner.checked_add(FLOW_EXECUTION_LOCK_OWNER_STEP)
                })
                .map_err(|_| Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
            let owner = previous + FLOW_EXECUTION_LOCK_OWNER_STEP;
            signal.current_owner.store(owner, Ordering::Release);
            Ok(Some(FlowExecutionFileLock {
                lock,
                wake,
                notification,
                signal: Arc::clone(&signal),
                owner,
            }))
        }
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error)),
    };
    drop(acquisition);
    acquired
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
    .map(|lock| {
        lock.map(|file_lock| FlowExecutionDriverLock {
            lock: Some(file_lock.lock),
            wake: Some(file_lock.wake),
            notification: Some(file_lock.notification),
            signal: file_lock.signal,
            owner: file_lock.owner,
        })
    })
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
    .map(|lock| {
        lock.map(|file_lock| FlowExecutionDecisionLock {
            lock: Some(file_lock.lock),
            wake: Some(file_lock.wake),
            notification: Some(file_lock.notification),
            signal: file_lock.signal,
            owner: file_lock.owner,
        })
    })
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
async fn wait_for_flow_execution_lock<T: Send + 'static>(
    path: PathBuf,
    id: AgentRunId,
    suffix: &str,
    operation: &'static str,
    acquire: fn(&Path, AgentRunId) -> Result<Option<T>>,
) -> Result<T> {
    let lock_path = flow_execution_lock_path(&path, id, suffix);
    let signal = flow_execution_lock_signal(&lock_path, operation)?;
    let _waiter = register_flow_execution_lock_waiter(&signal, operation)?;
    let mut released = signal.released.subscribe();
    loop {
        if let Some(lock) = acquire(&path, id)? {
            return Ok(lock);
        }
        let locally_held = {
            let _acquisition =
                signal.acquisition.lock().map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
            signal.current_owner.load(Ordering::Acquire) != FLOW_EXECUTION_NO_LOCK_OWNER
        };
        if !locally_held {
            break;
        }
        released.changed().await.map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    }
    crate::secure_fs::create_private_file(&lock_path)?;
    let (notifications, mut events) = mpsc::unbounded_channel();
    let watched_name = lock_path
        .file_name()
        .ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?
        .to_os_string();
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
            Ok(event) => {
                if event.paths.iter().any(|path| path.file_name() == Some(watched_name.as_os_str()))
                    && matches!(event.kind, EventKind::Modify(ModifyKind::Data(_)))
                {
                    let _sent = notifications.send(Ok(()));
                }
            }
            Err(error) => {
                let _sent = notifications.send(Err(error));
            }
        })
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    let directory =
        lock_path.parent().ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
    watcher
        .watch(directory, RecursiveMode::NonRecursive)
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    let wake = open_flow_execution_lock_wake(&lock_path, rustix::fs::OFlags::RDONLY, operation)?;
    let wake =
        tokio::io::unix::AsyncFd::new(wake).map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    let mut wake_open = true;
    loop {
        if let Some(lock) = acquire(&path, id)? {
            return Ok(lock);
        }
        ensure_flow_execution_lock_monitor(&lock_path, &signal, operation)?;
        tokio::select! {
            biased;
            changed = released.changed() => {
                changed.map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
            }
            event = events.recv() => {
                match event {
                    Some(Ok(())) => (),
                    Some(Err(error)) => return Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error)),
                    None => return Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable }),
                }
            }
            ready = wake.readable(), if wake_open => {
                let mut ready = ready.map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
                let mut byte = [0];
                match rustix::io::read(wake.get_ref(), &mut byte) {
                    Ok(0) => {
                        if let Some(lock) = acquire(&path, id)? {
                            return Ok(lock);
                        }
                        #[cfg(feature = "test-support")]
                        notify_flow_execution_lock_eof(&lock_path, operation)?;
                        wake_open = false;
                        ready.clear_ready();
                    }
                    Ok(_) => {}
                    Err(rustix::io::Errno::AGAIN) => ready.clear_ready(),
                    Err(error) => return Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error)),
                }
            }
        }
    }
}

#[cfg(not(unix))]
async fn wait_for_flow_execution_lock<T: Send + 'static>(
    path: PathBuf,
    id: AgentRunId,
    _suffix: &str,
    _operation: &'static str,
    acquire: fn(&Path, AgentRunId) -> Result<Option<T>>,
) -> Result<T> {
    acquire(&path, id)?.ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
}

impl SqlStore {
    #[cfg(all(unix, feature = "test-support"))]
    pub fn active_flow_execution_lock_monitors_for_test(&self, ids: &[String]) -> Result<usize> {
        let signals = FLOW_EXECUTION_LOCK_SIGNALS.get_or_init(|| Mutex::new(HashMap::new()));
        let signals = signals
            .lock()
            .map_err(sql_err(FLOW_EXECUTION_DRIVER_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
        let mut active = 0;
        for id in ids {
            let id = AgentRunId::try_from(id.clone())
                .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
            for suffix in [FLOW_EXECUTION_DRIVER_LOCK_SUFFIX, FLOW_EXECUTION_DECISION_LOCK_SUFFIX] {
                let path = flow_execution_lock_path(&self.path, id, suffix);
                if let Some(signal) = signals.get(&path).and_then(Weak::upgrade) {
                    let monitor = signal.monitor.lock().map_err(sql_err(
                        FLOW_EXECUTION_DRIVER_LOCK_OPERATION,
                        SQL_DATABASE_SUBJECT,
                    ))?;
                    if monitor.worker.is_some() {
                        active += 1;
                    }
                }
            }
        }
        Ok(active)
    }

    #[cfg(all(unix, feature = "test-support"))]
    pub fn observe_flow_execution_driver_eof_for_test(&self, id: &str) -> Result<Arc<Notify>> {
        let id = AgentRunId::try_from(id.to_owned())
            .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
        let path = flow_execution_lock_path(&self.path, id, FLOW_EXECUTION_DRIVER_LOCK_SUFFIX);
        flow_execution_lock_eof_probe(&path, FLOW_EXECUTION_DRIVER_LOCK_OPERATION)
    }

    #[cfg(all(unix, feature = "test-support"))]
    pub fn observe_flow_execution_decision_eof_for_test(&self, id: &str) -> Result<Arc<Notify>> {
        let id = AgentRunId::try_from(id.to_owned())
            .map_err(|_| Error::Flow { reason: FlowRejection::Identity })?;
        let path = flow_execution_lock_path(&self.path, id, FLOW_EXECUTION_DECISION_LOCK_SUFFIX);
        flow_execution_lock_eof_probe(&path, FLOW_EXECUTION_DECISION_LOCK_OPERATION)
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

struct QueueSlot {
    queued: Arc<AtomicU32>,
}

impl QueueSlot {
    fn acquire(queued: &Arc<AtomicU32>) -> Self {
        let queued = Arc::clone(queued);
        queued.fetch_add(QUEUE_STEP, Ordering::SeqCst);
        Self { queued }
    }
}

impl Drop for QueueSlot {
    fn drop(&mut self) {
        self.queued.fetch_sub(QUEUE_STEP, Ordering::SeqCst);
    }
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
    with_migration_lock(&path, || restore_database_locked(state, source))
}

fn restore_database_locked(state: &mut WorkerState, source: &Path) -> Result<()> {
    let candidate = RestoreCandidate::stage(&state.path, source)?;
    state.connection = None;
    let applied = candidate.apply(&state.path);
    let discarded = candidate.discard();
    match state.reopen() {
        Ok(()) => applied.and(discarded),
        Err(error) => Err(sql_failure(
            RESTORE_OPERATION,
            SQL_DATABASE_SUBJECT,
            format!("{STORE_NEEDS_REOPEN}: {error}"),
        )),
    }
}

pub fn open_app_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    let (mut connection, path, gui_owner_lock) = open_app_connection(app_data_dir)?;
    let deferred_recovery = match acquire_review_submission_lock(&path, true) {
        Ok(_submission_lock) => {
            store::recover_interrupted_review_draft_submissions(
                &mut connection,
                recovery_timestamp()?,
            )?;
            false
        }
        Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => true,
        Err(error) => return Err(error),
    };
    let mut sql_store = start_store(connection, path, Some(gui_owner_lock))?;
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
    let sender = sql_store
        .sender
        .as_ref()
        .ok_or_else(|| {
            sql_failure(DISPATCH_OPERATION, SQL_DATABASE_SUBJECT, WORKER_STOPPED.to_string())
        })?
        .clone();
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
                                recovery_timestamp()
                                    .and_then(|swept_at| {
                                        store::recover_interrupted_review_draft_submissions(
                                            state.connection()?,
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
                        if sender.blocking_send(job).is_err() {
                            drop(status_sender.send_replace(Err(sql_failure(
                                DISPATCH_OPERATION,
                                SQL_DATABASE_SUBJECT,
                                WORKER_STOPPED.to_string(),
                            ))));
                            return;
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

// see NGG-471: peers must not sweep the GUI's in-flight drafts.
pub fn open_peer_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    create_private_directory(app_data_dir)?;
    crate::sql::network_mount::ensure_local_filesystem(app_data_dir)?;
    let path = sql_database_path(app_data_dir);
    let connection = with_migration_lock(&path, || {
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return create_peer_database(&path);
            }
            Err(error) => {
                return Err(sql_err(PEER_MIGRATION_OPERATION, SQL_DATABASE_SUBJECT)(error));
            }
        }
        restrict_existing_sqlite_file(&path)?;
        let mut connection = establish(&path)?;
        restrict_sidecars(&path)?;
        apply_peer_migrations(&mut connection)?;
        restrict_sidecars(&path)?;
        Ok(connection)
    })?;
    start_store(connection, path, None)
}

pub fn open_cli_bus_sql_store(app_data_dir: &Path) -> Result<SqlStore> {
    let mut store = open_peer_sql_store(app_data_dir)?;
    store.bus_enabled = true;
    Ok(store)
}

fn create_peer_database(path: &Path) -> Result<SqliteConnection> {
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
    let connection = establish(path)?;
    restrict_sidecars(path)?;
    Ok(connection)
}

fn open_app_connection(app_data_dir: &Path) -> Result<(SqliteConnection, PathBuf, GuiOwnerLock)> {
    create_private_directory(app_data_dir)?;
    crate::sql::network_mount::ensure_local_filesystem(app_data_dir)?;
    let path = sql_database_path(app_data_dir);
    let gui_owner_lock = acquire_gui_owner_lock(&path)?;
    let connection = open_migrated(&path)?;
    Ok((connection, path, gui_owner_lock))
}

fn start_store(
    connection: SqliteConnection,
    path: PathBuf,
    gui_owner_lock: Option<GuiOwnerLock>,
) -> Result<SqlStore> {
    let (sender, receiver) = mpsc::channel::<Job>(SQL_WORKER_QUEUE_CAPACITY as usize);
    let (bus_receipt_changes, _) = watch::channel(0);
    let bus_enabled = gui_owner_lock.is_some();
    let worker = spawn_worker(
        receiver,
        WorkerState {
            connection: Some(connection),
            gui_owner_lock,
            path: path.clone(),
            closed: false,
        },
    )?;
    Ok(SqlStore {
        path,
        sender: Some(sender),
        worker: Some(worker),
        recovery_watcher: None,
        bus_enabled,
        queued: Arc::new(AtomicU32::new(0)),
        review_page_cache: Arc::new(Mutex::new(ReviewPageCache::default())),
        bus_receipt_changes,
        #[cfg(feature = "test-support")]
        dispatched_round_trips: AtomicU64::new(0),
        #[cfg(feature = "test-support")]
        review_analysis_loads: AtomicU64::new(0),
    })
}

fn spawn_worker(
    mut receiver: mpsc::Receiver<Job>,
    mut state: WorkerState,
) -> Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(SQL_WORKER_THREAD_NAME.to_string())
        .spawn(move || {
            ON_SQL_WORKER.set(true);
            while let Some(job) = receiver.blocking_recv() {
                job(&mut state);
            }
        })
        .map_err(sql_err(SPAWN_OPERATION, SQL_DATABASE_SUBJECT))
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
        self.sender = None;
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

    pub async fn register_gui_human(&self) -> Result<String> {
        let now_ms = self.clock.now_ms()?;
        self.store
            .with_state(move |state| bus::register_gui_human(state.connection()?, now_ms))
            .await
    }

    pub async fn review_bridge(
        &self,
        human_id: String,
        review_ref: String,
    ) -> Result<(String, String)> {
        let now_ms = self.clock.now_ms()?;
        self.store
            .with_state(move |state| {
                bus::review_bridge(state.connection()?, &human_id, &review_ref, now_ms)
            })
            .await
    }

    pub async fn mailbox_mode(&self, human_id: String) -> Result<String> {
        self.store.with_state(move |state| bus::mailbox_mode(state.connection()?, &human_id)).await
    }

    pub async fn run_mailboxes(
        &self,
        human_id: String,
        run_id: String,
    ) -> Result<Vec<StoredBusMailbox>> {
        self.store
            .with_state(move |state| bus::run_mailboxes(state.connection()?, &human_id, &run_id))
            .await
    }

    pub async fn run_mailbox_revisions(
        &self,
        run_id: String,
    ) -> Result<Vec<StoredBusMailboxRevision>> {
        self.store
            .with_state(move |state| bus::run_mailbox_revisions(state.connection()?, &run_id))
            .await
    }

    pub async fn ack_gui_delivery(
        &self,
        human_id: String,
        delivery_id: String,
        claim_generation: u64,
        now_ms: i64,
    ) -> Result<()> {
        self.store
            .with_state(move |state| {
                bus::ack_gui_delivery(
                    state.connection()?,
                    &human_id,
                    &delivery_id,
                    claim_generation,
                    now_ms,
                )
            })
            .await
    }

    pub async fn read_bus_delivery(
        &self,
        recipient_id: String,
        delivery_id: String,
    ) -> Result<(StoredBusDelivery, Option<String>)> {
        self.store
            .with_state(move |state| {
                bus::read_bus_delivery(state.connection()?, &recipient_id, &delivery_id)
            })
            .await
    }

    pub async fn sent_bus_message(
        &self,
        sender_id: String,
        message_id: String,
    ) -> Result<shared_types::agent_bus::BusMessage> {
        self.store
            .with_state(move |state| {
                bus::sent_bus_message(state.connection()?, &sender_id, &message_id)
            })
            .await
    }

    pub async fn bus_delivery_body_bytes(
        &self,
        recipient_id: String,
        delivery_id: String,
    ) -> Result<usize> {
        self.store
            .with_state(move |state| {
                bus::bus_delivery_body_bytes(state.connection()?, &recipient_id, &delivery_id)
            })
            .await
    }

    pub async fn bind_run_principal(
        &self,
        run_id: String,
        fence: u64,
    ) -> Result<StoredBusRunPrincipal> {
        self.store
            .with_state(move |state| bus::bind_run_principal(state.connection()?, &run_id, fence))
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
        self.store
            .with_state(move |state| {
                bus::run_bus_page(
                    state.connection()?,
                    &run_id,
                    &owner_instance,
                    fence,
                    after_seq,
                    limit,
                )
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
        self.store
            .with_state(move |state| {
                bus::run_inbox_delivery_recipient(
                    state.connection()?,
                    &run_id,
                    &owner_instance,
                    fence,
                    &delivery_id,
                )
            })
            .await
    }

    pub async fn current_session_run_id(&self, recipient_id: String) -> Result<Option<String>> {
        self.store
            .with_state(move |state| {
                bus::current_session_run_id(state.connection()?, &recipient_id)
            })
            .await
    }

    pub async fn close(&self) -> Result<()> {
        self.store.close().await
    }

    pub async fn insert_bus_outbox(&self, send: StoredBusSend) -> Result<StoredBusSendOutcome> {
        self.store.with_state(move |state| bus::insert_bus_outbox(state.connection()?, send)).await
    }

    pub async fn claim_bus_delivery(
        &self,
        claim: StoredBusClaim,
    ) -> Result<Option<StoredBusDelivery>> {
        let clock = Arc::clone(&self.clock);
        self.store
            .with_state(move |state| {
                bus::claim_bus_delivery(state.connection()?, claim, clock.as_ref())
            })
            .await
    }

    pub async fn ack_bus_delivery(&self, ack: StoredBusAck) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        self.store
            .with_state(move |state| {
                bus::ack_bus_delivery(state.connection()?, ack, clock.as_ref())
            })
            .await
    }

    pub async fn release_bus_delivery(&self, release: StoredBusAck) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        self.store
            .with_state(move |state| {
                bus::release_bus_delivery(state.connection()?, release, clock.as_ref())
            })
            .await
    }

    pub async fn expire_bus_leases(&self, batch_limit: u32) -> Result<u32> {
        let clock = Arc::clone(&self.clock);
        let batch_limit = batch_limit.min(bus::BUS_CLAIM_EXPIRY_BATCH_SIZE);
        self.store
            .with_state(move |state| {
                bus::expire_bus_leases(state.connection()?, batch_limit, clock.as_ref())
            })
            .await
    }

    pub async fn send_validated<F>(
        &self,
        request: StoredBusSendRequest,
        decide: F,
    ) -> Result<StoredBusSendOutcome>
    where
        F: FnOnce(StoredBusSendContext) -> Result<StoredBusSendDecision> + Send + 'static,
    {
        self.store
            .with_state(move |state| bus::send_validated(state.connection()?, &request, decide))
            .await
    }

    pub async fn bus_page(
        &self,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        self.store
            .with_state(move |state| {
                bus::bus_page(state.connection()?, &recipient_id, after_seq, limit)
            })
            .await
    }

    pub async fn gui_conversation_page(
        &self,
        human_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        self.store
            .with_state(move |state| {
                bus::gui_conversation_page(state.connection()?, &human_id, after_seq, limit)
            })
            .await
    }

    pub async fn gui_recent_conversation_page(
        &self,
        human_id: String,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        self.store
            .with_state(move |state| {
                bus::gui_recent_conversation_page(state.connection()?, &human_id, limit)
            })
            .await
    }

    pub async fn pending_bus_delivery_sequences(&self, recipient_id: String) -> Result<Vec<i64>> {
        self.store
            .with_state(move |state| {
                bus::pending_bus_delivery_sequences(state.connection()?, &recipient_id)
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
        self.store
            .with_state(move |state| {
                bus::held_bus_page(state.connection()?, &human_id, &recipient_id, after_seq, limit)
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
        self.store
            .with_state(move |state| {
                bus::held_run_bus_page(
                    state.connection()?,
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
        self.store
            .with_state(move |state| {
                bus::release_held_bus_delivery(
                    state.connection()?,
                    &human_id,
                    &delivery_id,
                    recipient_id.as_deref(),
                    run_id.as_deref(),
                )
            })
            .await
    }

    pub async fn sweep_bus_retention(&self, cutoff_ms: i64) -> Result<StoredBusRetentionOutcome> {
        self.store
            .with_state(move |state| bus::sweep_bus_retention(state.connection()?, cutoff_ms))
            .await
    }

    pub async fn set_bus_mailbox_mode(
        &self,
        human_id: String,
        principal_id: String,
        mode: String,
        pending_cap: u32,
        changed_at_ms: i64,
    ) -> Result<()> {
        self.store
            .with_state(move |state| {
                bus::set_bus_mailbox_mode(
                    state.connection()?,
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
        self.store
            .with_state(move |state| {
                bus::set_run_mailbox_mode(
                    state.connection()?,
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
        self.store
            .with_state(move |state| {
                bus::grant_bus_thread(
                    state.connection()?,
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
    pub fn provider_refresh_lock(&self) -> crate::ProviderRefreshLock {
        crate::ProviderRefreshLock::new(self.path.clone())
    }

    pub fn pull_request_inbox_lock(&self) -> crate::PullRequestInboxLock {
        crate::PullRequestInboxLock::new(self.path.clone())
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
        self.call(move |connection| dropped_entity_change::insert(connection, &records)).await
    }

    pub async fn commit_dropped_entity_changes_for_operation(
        &self,
        repository_identity: String,
        operation_id: String,
    ) -> Result<()> {
        self.call(move |connection| {
            dropped_entity_change::commit_operation(connection, &repository_identity, &operation_id)
        })
        .await
    }

    pub async fn delete_dropped_entity_changes_for_operation(
        &self,
        repository_identity: String,
        operation_id: String,
    ) -> Result<()> {
        self.call(move |connection| {
            dropped_entity_change::delete_operation(connection, &repository_identity, &operation_id)
        })
        .await
    }

    pub async fn delete_dropped_entity_changes_for_branch(
        &self,
        repository_identity: String,
        operation_id: String,
        branch_name: String,
    ) -> Result<()> {
        self.call(move |connection| {
            dropped_entity_change::delete_branch(
                connection,
                &repository_identity,
                &operation_id,
                &branch_name,
            )
        })
        .await
    }

    pub async fn list_dropped_entity_changes(
        &self,
        repository_identity: String,
        stack_id: String,
    ) -> Result<Vec<DroppedEntityChange>> {
        self.call(move |connection| {
            dropped_entity_change::list(connection, &repository_identity, &stack_id)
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
        self.call(move |connection| {
            dropped_entity_change::mark_reviewed(
                connection,
                &repository_identity,
                &stack_id,
                id,
                reviewed_at_unix_ms,
            )
        })
        .await
    }

    pub async fn load_stack_resolution(
        &self,
        repository_identity: String,
        ancestor_tree_oid: String,
        ours_tree_oid: String,
        theirs_tree_oid: String,
    ) -> Result<Option<String>> {
        self.call(move |connection| {
            stack_resolution::load(
                connection,
                &repository_identity,
                &ancestor_tree_oid,
                &ours_tree_oid,
                &theirs_tree_oid,
            )
        })
        .await
    }

    pub async fn record_stack_resolution(
        &self,
        repository_identity: String,
        ancestor_tree_oid: String,
        ours_tree_oid: String,
        theirs_tree_oid: String,
        resolved_tree_oid: String,
    ) -> Result<()> {
        self.call(move |connection| {
            stack_resolution::record(
                connection,
                &repository_identity,
                &ancestor_tree_oid,
                &ours_tree_oid,
                &theirs_tree_oid,
                &resolved_tree_oid,
            )
        })
        .await
    }

    #[cfg(feature = "test-support")]
    pub fn dispatched_round_trips(&self) -> u64 {
        self.dispatched_round_trips.load(Ordering::SeqCst)
    }

    #[cfg(feature = "test-support")]
    pub async fn install_query_counter(&self, counter: Arc<AtomicU64>) -> Result<()> {
        self.call(move |connection| {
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
        self.call(move |connection| {
            local_checks::list_local_check_definitions(connection, &repository_identity)
        })
        .await
    }

    pub async fn put_local_check_definition(
        &self,
        repository_identity: LocalRepositoryIdentity,
        definition: LocalCheckDefinition,
    ) -> Result<()> {
        self.call(move |connection| {
            local_checks::put_local_check_definition(connection, &repository_identity, &definition)
        })
        .await
    }

    pub async fn remove_local_check_definition(
        &self,
        repository_identity: LocalRepositoryIdentity,
        name: String,
    ) -> Result<bool> {
        self.call(move |connection| {
            local_checks::remove_local_check_definition(connection, &repository_identity, &name)
        })
        .await
    }

    pub async fn record_local_check_run(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        run: LocalCheckRun,
    ) -> Result<()> {
        self.call(move |connection| {
            local_checks::record_local_check_run(
                connection,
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
        self.call(move |connection| {
            local_checks::latest_local_check_run(
                connection,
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
        self.call(move |connection| {
            local_checks::latest_local_check_verdict(
                connection,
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
        self.call(move |connection| {
            store::upsert_local_pull_request_projection(connection, &projection)
        })
        .await
    }

    pub async fn upsert_local_pull_request_projection_if_unchanged(
        &self,
        projection: LocalPullRequestProjectionRecord,
        expected: Option<LocalPullRequestProjectionRecord>,
    ) -> Result<bool> {
        self.call(move |connection| {
            store::upsert_local_pull_request_projection_if_unchanged(
                connection,
                &projection,
                expected.as_ref(),
            )
        })
        .await
    }

    pub async fn get_local_pull_request_projection(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<LocalPullRequestProjectionRecord>> {
        self.call(move |connection| {
            store::get_local_pull_request_projection(connection, &repository_identity, &id)
        })
        .await
    }

    pub async fn list_local_pull_request_projections(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<LocalPullRequestProjectionRecord>> {
        self.call(move |connection| {
            store::list_local_pull_request_projections(connection, &repository_identity)
        })
        .await
    }

    pub async fn delete_local_pull_request_projection(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool> {
        self.call(move |connection| {
            store::delete_local_pull_request_projection(connection, &repository_identity, &id)
        })
        .await
    }

    pub async fn delete_local_pull_request_projection_if_unchanged(
        &self,
        projection: LocalPullRequestProjectionRecord,
    ) -> Result<bool> {
        self.call(move |connection| {
            store::delete_local_pull_request_projection_if_unchanged(connection, &projection)
        })
        .await
    }

    pub async fn snapshot_review_publication(
        &self,
        selector: ReviewPublicationSelector,
    ) -> Result<ReviewPublicationBaseline> {
        self.call(move |connection| store::snapshot_review_publication(connection, &selector)).await
    }

    pub async fn publish_review_analysis(
        &self,
        baseline: ReviewPublicationBaseline,
        analysis: ReviewAnalysis,
        inventory: ReviewAnalysisInventory,
        capture: ReviewComparisonCapture,
        saved_at: i64,
    ) -> Result<()> {
        self.call(move |connection| {
            store::publish_review_analysis(
                connection, &baseline, &analysis, &inventory, &capture, saved_at,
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
        self.call(move |connection| {
            store::begin_review_analysis_publication(
                connection, &baseline, &analysis, &inventory, &capture, saved_at,
            )
        })
        .await
    }

    pub async fn publish_review_analysis_stack(
        &self,
        scope: ReviewAnalysisScope,
        page: ReviewAnalysisPage,
    ) -> Result<shared_types::ReviewAnalysisManifest> {
        self.call(move |connection| store::publish_review_analysis_stack(connection, &scope, &page))
            .await
    }

    pub async fn complete_review_analysis_publication(
        &self,
        scope: ReviewAnalysisScope,
        generation: String,
        capture: crate::sql::repositories::review_analysis::ReviewComparisonCapture,
        expected_link: Option<RepositoryProviderLinkRecord>,
    ) -> Result<()> {
        self.call(move |connection| {
            store::complete_review_analysis_publication(
                connection,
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
        self.call(move |connection| store::get_review_analysis_manifest(connection, &scope)).await
    }

    pub async fn get_review_analysis_order_rule_digest(
        &self,
        scope: ReviewAnalysisScope,
    ) -> Result<Option<String>> {
        self.call(move |connection| {
            store::get_review_analysis_order_rule_digest(connection, &scope)
        })
        .await
    }

    pub async fn get_review_analysis_page(
        &self,
        scope: ReviewAnalysisScope,
        ordinal: u32,
    ) -> Result<Option<shared_types::ReviewAnalysisPage>> {
        self.call(move |connection| store::get_review_analysis_page(connection, &scope, ordinal))
            .await
    }

    pub async fn get_review_analysis_file(
        &self,
        scope: ReviewAnalysisScope,
        file_id: String,
    ) -> Result<Option<shared_types::ReviewFile>> {
        let cache = Arc::clone(&self.review_page_cache);
        self.call(move |connection| {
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
        self.call(move |connection| store::has_review_analysis(connection, &scope)).await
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
        self.call(move |connection| store::current_review_analysis_scope(connection, &selector))
            .await
    }

    pub async fn load_review_node_expansions(
        &self,
        scope: ReviewAnalysisScope,
        ordinal: u32,
    ) -> Result<Option<Vec<shared_types::ReviewNodeId>>> {
        self.call(move |connection| store::load_review_node_expansions(connection, &scope, ordinal))
            .await
    }

    pub async fn set_review_density(&self, request: SetReviewDensityRequest) -> Result<()> {
        self.call(move |connection| store::set_review_density(connection, &request)).await
    }

    pub async fn review_density(
        &self,
        provider_account_id: String,
    ) -> Result<Option<ReviewDensity>> {
        self.call(move |connection| store::review_density(connection, &provider_account_id)).await
    }

    pub async fn replace_configured_review_teammates(
        &self,
        provider_account_id: String,
        logins: Vec<String>,
    ) -> Result<()> {
        self.call(move |connection| {
            store::replace_configured_review_teammates(connection, &provider_account_id, &logins)
        })
        .await
    }

    pub async fn list_configured_review_teammates(
        &self,
        provider_account_id: String,
    ) -> Result<Vec<String>> {
        self.call(move |connection| {
            store::list_configured_review_teammates(connection, &provider_account_id)
        })
        .await
    }

    pub async fn set_review_node_expanded(
        &self,
        request: SetReviewNodeExpandedRequest,
    ) -> Result<()> {
        self.call(move |connection| store::set_review_node_expanded(connection, &request)).await
    }

    pub async fn set_review_nodes_expanded(
        &self,
        request: SetReviewNodesExpandedRequest,
    ) -> Result<()> {
        self.call(move |connection| store::set_review_nodes_expanded(connection, &request)).await
    }

    #[cfg(feature = "test-fixtures")]
    pub async fn upsert_repository(&self, record: RepositoryRecord) -> Result<()> {
        self.call(move |connection| store::upsert_repository(connection, &record)).await
    }

    pub async fn list_repositories(&self) -> Result<Vec<RepositoryRecord>> {
        self.call(store::list_repositories).await
    }

    pub async fn find_repository(&self, id: RecordId) -> Result<Option<RepositoryRecord>> {
        self.call(move |connection| store::find_repository(connection, &id)).await
    }

    pub async fn find_repository_by_canonical_git_dir(
        &self,
        canonical_git_dir: LocalDirectoryPath,
    ) -> Result<Option<RepositoryRecord>> {
        self.call(move |connection| {
            store::find_repository_by_canonical_git_dir(connection, &canonical_git_dir)
        })
        .await
    }

    pub async fn upsert_worktree(&self, record: WorktreeRecord) -> Result<()> {
        self.call(move |connection| store::upsert_worktree(connection, &record)).await
    }

    pub async fn list_worktrees(&self, repository_id: RecordId) -> Result<Vec<WorktreeRecord>> {
        self.call(move |connection| store::list_worktrees(connection, &repository_id)).await
    }

    pub async fn find_worktree(&self, id: RecordId) -> Result<Option<WorktreeRecord>> {
        self.call(move |connection| store::find_worktree(connection, &id)).await
    }

    pub async fn upsert_provider_account(&self, record: ProviderAccountRecord) -> Result<()> {
        self.call(move |connection| store::upsert_provider_account(connection, &record)).await
    }

    pub async fn list_provider_accounts(&self) -> Result<Vec<ProviderAccountRecord>> {
        self.call(store::list_provider_accounts).await
    }

    pub async fn find_provider_account(
        &self,
        id: RecordId,
    ) -> Result<Option<ProviderAccountRecord>> {
        self.call(move |connection| store::find_provider_account(connection, &id)).await
    }

    pub async fn find_provider_account_by_natural_key(
        &self,
        provider_kind: StoredProviderKind,
        host: ProviderHost,
        origin: String,
        remote_account_id: String,
    ) -> Result<Option<ProviderAccountRecord>> {
        self.call(move |connection| {
            store::find_provider_account_by_natural_key(
                connection,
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
        self.call(move |connection| store::upsert_provider_repository(connection, &record)).await
    }

    pub async fn list_provider_repositories(
        &self,
        provider_account_id: RecordId,
    ) -> Result<ProviderRepositoryListing> {
        self.call(move |connection| {
            store::list_provider_repositories(connection, &provider_account_id)
        })
        .await
    }

    pub async fn find_provider_repository_by_full_path(
        &self,
        provider_account_id: RecordId,
        full_path: String,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        self.call(move |connection| {
            store::find_provider_repository_by_full_path(
                connection,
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
        self.call(move |connection| {
            store::find_provider_repositories_by_accounts_and_full_path(
                connection,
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
        self.call(move |connection| {
            store::find_linked_repositories_by_accounts_and_full_path(
                connection,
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
        self.call(move |connection| {
            store::find_provider_repository_by_remote_id(
                connection,
                &provider_account_id,
                &remote_repository_id,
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
        self.call(move |connection| {
            store::rename_provider_repository(
                connection,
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
        self.call(move |connection| {
            store::supersede_provider_repository_path(
                connection,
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
        self.call(move |connection| store::find_provider_repository(connection, &id)).await
    }

    pub async fn find_provider_repository_history(
        &self,
        id: RecordId,
    ) -> Result<Option<crate::sql::records::ProviderRepositoryHistoryRecord>> {
        self.call(move |connection| store::find_provider_repository_history(connection, &id)).await
    }

    pub async fn find_provider_accounts_by_host(
        &self,
        host: ProviderHost,
    ) -> Result<Vec<ProviderAccountRecord>> {
        self.call(move |connection| store::find_provider_accounts_by_host(connection, &host)).await
    }

    pub async fn find_repository_provider_link_by_provider_repository(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        self.call(move |connection| {
            store::find_repository_provider_link_by_provider_repository(
                connection,
                &provider_repository_id,
            )
        })
        .await
    }

    pub async fn find_repository_provider_link_by_local_repository(
        &self,
        local_repository_id: RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        self.call(move |connection| {
            store::find_repository_provider_link_by_local_repository(
                connection,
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
        self.call(move |connection| {
            store::persist_repository_provider_link(
                connection,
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
        self.call(move |connection| {
            store::relink_repository_provider_link(
                connection,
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
        self.call(move |connection| {
            store::relink_repository_provider_link_if_current(
                connection,
                &repository,
                &provider_repository,
                updated_at,
                &expected_link,
            )
        })
        .await
    }

    pub async fn remove_repository_provider_link(
        &self,
        provider_repository_id: RecordId,
        link_id: RecordId,
        local_repository_id: RecordId,
    ) -> Result<usize> {
        self.call(move |connection| {
            store::remove_repository_provider_link(
                connection,
                &provider_repository_id,
                &link_id,
                &local_repository_id,
            )
        })
        .await
    }

    #[cfg(feature = "test-support")]
    pub async fn test_delete_repository_provider_link(
        &self,
        local_repository_id: RecordId,
    ) -> Result<usize> {
        self.call(move |connection| {
            store::test_delete_repository_provider_link(connection, &local_repository_id)
        })
        .await
    }

    pub async fn upsert_pull_request(
        &self,
        record: PullRequestRecord,
    ) -> Result<HeadReconciliation> {
        self.call(move |connection| store::upsert_pull_request(connection, &record)).await
    }

    pub async fn insert_review_pull_request_if_missing(
        &self,
        record: PullRequestRecord,
    ) -> Result<RecordId> {
        self.call(move |connection| {
            store::insert_review_pull_request_if_missing(connection, &record)
        })
        .await
    }

    pub async fn advance_pull_request_head(
        &self,
        pull_request_id: RecordId,
        head_oid: CommitOid,
        observed_at: i64,
    ) -> Result<HeadReconciliation> {
        self.call(move |connection| {
            store::advance_pull_request_head(connection, &pull_request_id, &head_oid, observed_at)
        })
        .await
    }

    pub async fn list_pull_requests(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Vec<PullRequestRecord>> {
        self.call(move |connection| store::list_pull_requests(connection, &provider_repository_id))
            .await
    }

    pub async fn list_pull_requests_matching_filter(
        &self,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatches> {
        self.call(move |connection| store::list_pull_requests_matching_filter(connection, &filter))
            .await
    }

    pub async fn list_pull_requests_matching_filter_for_accounts(
        &self,
        account_ids: Vec<RecordId>,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatches> {
        self.call(move |connection| {
            store::list_pull_requests_matching_filter_for_accounts(
                connection,
                &account_ids,
                &filter,
            )
        })
        .await
    }

    pub async fn find_pull_request(&self, id: RecordId) -> Result<Option<PullRequestRecord>> {
        self.call(move |connection| store::find_pull_request(connection, &id)).await
    }

    pub async fn find_pull_request_by_provider_repository_and_number(
        &self,
        provider_repository_id: RecordId,
        number: i32,
    ) -> Result<Option<PullRequestRecord>> {
        self.call(move |connection| {
            store::find_pull_request_by_provider_repository_and_number(
                connection,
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
        self.call(move |connection| store::save_review_draft(connection, &draft, &comments)).await
    }

    pub async fn find_review_draft(&self, id: RecordId) -> Result<Option<ReviewDraftRecord>> {
        self.call(move |connection| store::find_review_draft(connection, &id)).await
    }

    pub async fn find_review_draft_submission_started_at(
        &self,
        id: RecordId,
    ) -> Result<Option<i64>> {
        self.call(move |connection| store::find_review_draft_submission_started_at(connection, &id))
            .await
    }

    pub async fn list_review_drafts_for_pull_request(
        &self,
        pull_request_id: RecordId,
    ) -> Result<Vec<ReviewDraftRecord>> {
        self.call(move |connection| {
            store::list_review_drafts_for_pull_request(connection, &pull_request_id)
        })
        .await
    }

    pub async fn list_review_drafts_by_state(
        &self,
        state: ReviewDraftState,
    ) -> Result<Vec<ReviewDraftRecord>> {
        self.call(move |connection| store::list_review_drafts_by_state(connection, state)).await
    }

    pub async fn append_draft_comment(&self, comment: DraftCommentRecord) -> Result<AnchorState> {
        self.call(move |connection| store::append_draft_comment(connection, &comment)).await
    }

    pub async fn list_draft_comments(
        &self,
        review_draft_id: RecordId,
    ) -> Result<Vec<StoredDraftComment>> {
        self.call(move |connection| store::list_draft_comments(connection, &review_draft_id)).await
    }

    pub async fn count_draft_comments(&self, review_draft_id: RecordId) -> Result<i64> {
        self.call(move |connection| store::count_draft_comments(connection, &review_draft_id)).await
    }

    pub async fn transition_review_draft_state(
        &self,
        id: RecordId,
        expected: ReviewDraftState,
        next: ReviewDraftState,
        updated_at: i64,
    ) -> Result<()> {
        self.with_state(move |state| {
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
        self.with_state(move |state| {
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
        self.with_state(move |state| {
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
        self.call(move |connection| store::discard_review_draft(connection, &id, discarded_at))
            .await
    }

    pub async fn confirm_review_draft_submission(
        &self,
        id: RecordId,
        confirmed_at: i64,
    ) -> Result<()> {
        self.with_state(move |state| {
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
        self.call(move |connection| {
            store::reopen_unconfirmed_review_draft(connection, &id, reopened_at)
        })
        .await
    }

    pub async fn delete_draft_comment(&self, comment_id: RecordId) -> Result<bool> {
        self.call(move |connection| store::delete_draft_comment(connection, &comment_id)).await
    }

    pub async fn relocate_draft_comment(
        &self,
        comment_id: RecordId,
        line_start: i32,
        line_end: i32,
        anchor_head_oid: CommitOid,
        relocated_at: i64,
    ) -> Result<bool> {
        self.call(move |connection| {
            store::relocate_draft_comment(
                connection,
                &comment_id,
                line_start,
                line_end,
                &anchor_head_oid,
                relocated_at,
            )
        })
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
        self.call(move |connection| {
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
        self.call(move |connection| store::upsert_saved_pr_view(connection, &record)).await
    }

    pub async fn upsert_saved_pr_view_for_account(
        &self,
        account_id: RecordId,
        record: SavedPrViewRecord,
    ) -> Result<()> {
        self.call(move |connection| {
            store::upsert_saved_pr_view_for_account(connection, &account_id, &record)
        })
        .await
    }

    pub async fn delete_saved_pr_view(&self, account_id: RecordId, id: RecordId) -> Result<()> {
        self.call(move |connection| store::delete_saved_pr_view(connection, &account_id, &id)).await
    }

    pub async fn reorder_saved_pr_views(
        &self,
        account_id: RecordId,
        ordered_ids: Vec<RecordId>,
        updated_at: i64,
    ) -> Result<()> {
        self.call(move |connection| {
            store::reorder_saved_pr_views(connection, &account_id, &ordered_ids, updated_at)
        })
        .await
    }

    pub async fn load_saved_pr_views_owned_by_account(
        &self,
        account_id: RecordId,
    ) -> Result<SavedPrViewLoad> {
        self.call(move |connection| {
            store::load_saved_pr_views_owned_by_account(connection, &account_id)
        })
        .await
    }

    pub async fn count_pull_requests_matching_filter_for_accounts(
        &self,
        account_ids: Vec<RecordId>,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatchCount> {
        self.call(move |connection| {
            store::count_pull_requests_matching_filter_for_accounts(
                connection,
                &account_ids,
                &filter,
            )
        })
        .await
    }

    pub async fn load_saved_pr_views(&self) -> Result<SavedPrViewLoad> {
        self.call(store::load_saved_pr_views).await
    }

    pub async fn load_saved_pr_views_for_account(
        &self,
        account_id: RecordId,
    ) -> Result<SavedPrViewLoad> {
        self.call(move |connection| store::load_saved_pr_views_for_account(connection, &account_id))
            .await
    }

    pub async fn find_saved_pr_view(&self, id: RecordId) -> Result<Option<SavedPrViewRecord>> {
        self.call(move |connection| store::find_saved_pr_view(connection, &id)).await
    }

    pub async fn find_saved_pr_view_for_account(
        &self,
        account_id: RecordId,
        id: RecordId,
    ) -> Result<Option<SavedPrViewRecord>> {
        self.call(move |connection| {
            store::find_saved_pr_view_for_account(connection, &account_id, &id)
        })
        .await
    }

    pub async fn list_pull_requests_matching_saved_view(
        &self,
        scope: RecordId,
        saved_view_id: RecordId,
    ) -> Result<SavedPrViewMatches> {
        self.call(move |connection| {
            store::list_pull_requests_matching_saved_view(connection, &scope, &saved_view_id)
        })
        .await
    }

    pub async fn seed_default_presets_once(
        &self,
        account: ProviderAccountRecord,
        seeded_at: i64,
    ) -> Result<PresetSeedOutcome> {
        self.call(move |connection| {
            store::seed_default_presets_once(connection, &account, seeded_at)
        })
        .await
    }

    pub async fn begin_pull_request_refresh(
        &self,
        scope: PullRequestSyncScope,
        started_at: i64,
    ) -> Result<PullRequestSyncState> {
        self.call(move |connection| {
            store::begin_pull_request_refresh(connection, &scope, started_at)
        })
        .await
    }

    pub async fn begin_pull_request_full_refresh(
        &self,
        scope: PullRequestSyncScope,
        started_at: i64,
    ) -> Result<PullRequestSyncState> {
        self.call(move |connection| {
            store::begin_pull_request_full_refresh(connection, &scope, started_at)
        })
        .await
    }

    pub async fn ingest_pull_request_page(
        &self,
        page: PullRequestPage,
    ) -> Result<PullRequestPageOutcome> {
        self.call(move |connection| store::ingest_pull_request_page(connection, &page)).await
    }

    pub async fn fail_pull_request_refresh(
        &self,
        scope: PullRequestSyncScope,
        generation: i64,
        expected_revision: i64,
        failure: PullRequestSyncFailure,
        failed_at: i64,
    ) -> Result<PullRequestSyncState> {
        self.call(move |connection| {
            store::fail_pull_request_refresh(
                connection,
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
        self.call(move |connection| store::find_pull_request_sync_state(connection, &scope)).await
    }

    pub async fn register_provider_account(
        &self,
        registration: ProviderAccountRegistration,
    ) -> Result<ProviderAccountRecord> {
        self.call(move |connection| {
            pull_request_cache::register_provider_account(connection, &registration)
        })
        .await
    }

    pub async fn register_pull_request_cache(
        &self,
        registration: PullRequestCacheRegistration,
    ) -> Result<RegisteredPullRequestCache> {
        self.call(move |connection| {
            pull_request_cache::register_pull_request_cache(connection, &registration)
        })
        .await
    }

    pub async fn rebind_pull_request_cache_account(
        &self,
        expected: ProviderAccountRecord,
        replacement: CredentialReference,
    ) -> Result<ProviderAccountRecord> {
        self.call(move |connection| {
            pull_request_cache::rebind_pull_request_cache_account(
                connection,
                &expected,
                &replacement,
            )
        })
        .await
    }

    pub async fn read_pull_request_cache(
        &self,
        scope: PullRequestSyncScope,
        after: Option<PullRequestCacheCursor>,
    ) -> Result<PullRequestCacheSnapshot> {
        self.call(move |connection| {
            pull_request_cache::read_pull_request_cache(connection, &scope, after.as_ref())
        })
        .await
    }

    pub async fn read_pull_request_cache_filtered(
        &self,
        scope: PullRequestSyncScope,
        state: Option<PullRequestState>,
        after: Option<PullRequestCacheCursor>,
    ) -> Result<PullRequestCacheSnapshot> {
        self.call(move |connection| {
            pull_request_cache::read_pull_request_cache_filtered(
                connection,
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
        self.call(move |connection| {
            pull_request_cache::list_pull_request_cache_targets(connection, after.as_ref())
        })
        .await
    }

    pub async fn next_conflict_retry_after(
        &self,
        provider_account_id: RecordId,
    ) -> Result<Option<i64>> {
        self.call(move |connection| {
            pull_request_cache::next_conflict_retry_after(connection, &provider_account_id)
        })
        .await
    }

    pub async fn backup_to(&self, destination: PathBuf) -> Result<()> {
        self.with_state(move |state| {
            checkpoint(state.connection()?)?;
            backup_to(&state.path, &destination)
        })
        .await
    }

    pub async fn restore_from(&self, source: PathBuf) -> Result<()> {
        let cache = Arc::clone(&self.review_page_cache);
        self.with_state(move |state| {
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
        .await
    }

    pub async fn list_repository_configurations(
        &self,
        repository_identity: &str,
    ) -> Result<Vec<RepositoryConfiguration>> {
        let identity = repository_identity.to_owned();
        self.call(move |connection| {
            let prefix = format!("{identity}{SCOPE_KEY_SEPARATOR}");
            durable_records::list_prefix(
                connection,
                DURABLE_REPOSITORY_CONFIGURATION_TABLE,
                &prefix,
            )?
            .into_iter()
            .map(|row| {
                crate::repository_configuration::decode(&identity, &row.record_key, &row.payload)
            })
            .collect()
        })
        .await
    }

    pub async fn close(&self) -> Result<()> {
        if let Some(watcher) = &self.recovery_watcher {
            watcher.stop();
        }
        self.with_state(WorkerState::close).await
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
        self.call(move |connection| {
            pull_request_inbox_poll::claim_pull_request_inbox_poll(
                connection,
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
        self.call(move |connection| {
            pull_request_inbox_poll::extend_pull_request_inbox_poll(
                connection,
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
        self.call(move |connection| {
            pull_request_inbox::begin_pull_request_inbox_sweep(
                connection,
                &provider_account_id,
                bucket,
                started_at,
            )
        })
        .await
    }

    pub async fn apply_pull_request_inbox_page(
        &self,
        sweep: PullRequestInboxSweep,
        items: Vec<PullRequestInboxObservation>,
        observed_at: i64,
    ) -> Result<PullRequestInboxPageOutcome> {
        self.call(move |connection| {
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
        self.call(move |connection| {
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
        self.call(move |connection| {
            pull_request_inbox::list_pull_request_inbox(
                connection,
                &provider_account_ids,
                bucket,
                &filter,
                limit,
            )
        })
        .await
    }

    pub async fn upsert_saved_pr_inbox_filter(
        &self,
        record: SavedPrInboxFilterRecord,
    ) -> Result<()> {
        self.call(move |connection| {
            pull_request_inbox_filters::upsert_saved_pr_inbox_filter(connection, &record)
        })
        .await
    }

    pub async fn load_saved_pr_inbox_filters(&self) -> Result<SavedPrInboxFilterLoad> {
        self.call(pull_request_inbox_filters::load_saved_pr_inbox_filters).await
    }

    pub async fn delete_saved_pr_inbox_filter(&self, id: RecordId) -> Result<()> {
        self.call(move |connection| {
            pull_request_inbox_filters::delete_saved_pr_inbox_filter(connection, &id)
        })
        .await
    }

    pub async fn get_pr_inbox_last_used_filter(
        &self,
    ) -> Result<Option<PrInboxLastUsedFilterRecord>> {
        self.call(pull_request_inbox_filters::get_pr_inbox_last_used_filter).await
    }

    pub async fn set_pr_inbox_last_used_filter(
        &self,
        record: PrInboxLastUsedFilterRecord,
    ) -> Result<()> {
        self.call(move |connection| {
            pull_request_inbox_filters::set_pr_inbox_last_used_filter(connection, &record)
        })
        .await
    }

    pub async fn replace_provider_account_teams(
        &self,
        provider_account_id: RecordId,
        teams: ViewerTeams,
        refreshed_at: i64,
    ) -> Result<()> {
        self.call(move |connection| {
            provider_account_teams::replace_provider_account_teams(
                connection,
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
        self.call(move |connection| {
            provider_account_teams::replace_provider_account_teams_if_newer(
                connection,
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
        self.call(move |connection| {
            provider_account_teams::clear_provider_account_teams_if_refresh_matches(
                connection,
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
        self.call(move |connection| {
            provider_account_teams::find_provider_account_team_refresh(
                connection,
                &provider_account_id,
            )
        })
        .await
    }

    pub async fn upsert_conditional_validator(
        &self,
        record: ConditionalValidatorRecord,
    ) -> Result<usize> {
        self.call(move |connection| {
            conditional_validators::upsert_conditional_validator(connection, &record)
        })
        .await
    }

    pub async fn load_conditional_validators(
        &self,
        account_scope: String,
    ) -> Result<Vec<ConditionalValidatorRecord>> {
        self.call(move |connection| {
            conditional_validators::load_conditional_validators(connection, &account_scope)
        })
        .await
    }

    pub async fn delete_conditional_validator(
        &self,
        account_scope: String,
        request_key: String,
    ) -> Result<usize> {
        self.call(move |connection| {
            conditional_validators::delete_conditional_validator(
                connection,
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
        self.call(move |connection| {
            conditional_validators::delete_conditional_validators_for_scope(
                connection,
                &account_scope,
            )
        })
        .await
    }

    pub async fn write_stack(&self, record: StackRecord) -> Result<()> {
        self.call(move |connection| stack::write_stack(connection, &record)).await
    }

    pub async fn write_stack_at_revision(
        &self,
        record: StackRecord,
        import: Option<StackImportRecord>,
        expected_revision: i64,
    ) -> Result<()> {
        self.call(move |connection| {
            stack::write_stack_at_revision(connection, &record, import.as_ref(), expected_revision)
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
        self.call(move |connection| {
            stack::record_submission_binding(
                connection,
                &operation_id,
                &repository_identity,
                &branch_name,
                &binding,
                updated_at,
            )
        })
        .await
    }

    pub async fn create_stack(
        &self,
        record: StackRecord,
        import: Option<StackImportRecord>,
    ) -> Result<bool> {
        self.call(move |connection| stack::create_stack(connection, &record, import.as_ref())).await
    }

    pub async fn import_stack(
        &self,
        stack_record: StackRecord,
        import: StackImportRecord,
    ) -> Result<()> {
        self.call(move |connection| stack::import_stack(connection, &stack_record, &import)).await
    }

    pub async fn replace_stack_if_unchanged(
        &self,
        expected: StackWithImport,
        replacement: StackRecord,
    ) -> Result<()> {
        self.call(move |connection| {
            stack::replace_stack_if_unchanged(connection, &expected, &replacement)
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
        self.call(move |connection| {
            stack::rename_stack(
                connection,
                &stack_id,
                &repository_identity,
                expected_display_name.as_deref(),
                &display_name,
                updated_at,
            )
        })
        .await
    }

    pub async fn apply_stack_import(&self, application: StackImportApplication) -> Result<()> {
        self.call(move |connection| stack::apply_stack_import(connection, &application)).await
    }

    pub async fn load_stack(
        &self,
        id: String,
        repository_identity: String,
    ) -> Result<Option<StackRecord>> {
        self.call(move |connection| stack::load_stack(connection, &id, &repository_identity)).await
    }

    pub async fn load_stack_with_import(
        &self,
        id: String,
        repository_identity: String,
    ) -> Result<Option<StackWithImport>> {
        self.call(move |connection| {
            stack::load_stack_with_import(connection, &id, &repository_identity)
        })
        .await
    }

    pub async fn list_stacks_for_repository(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackRecord>> {
        self.call(move |connection| {
            stack::list_stacks_for_repository(connection, &repository_identity)
        })
        .await
    }

    pub async fn stack_revision(&self, repository_identity: String) -> Result<i64> {
        self.call(move |connection| stack::stack_revision(connection, &repository_identity)).await
    }

    pub async fn delete_stack(&self, id: String, repository_identity: String) -> Result<bool> {
        self.call(move |connection| stack::delete_stack(connection, &id, &repository_identity))
            .await
    }

    pub async fn begin_stack_operation(&self, record: StackOperationRecord) -> Result<()> {
        self.call(move |connection| stack_operation::begin_stack_operation(connection, &record))
            .await
    }

    pub async fn complete_stack_restack(
        &self,
        completion: StackRestackCompletion,
    ) -> Result<StackOperationRecord> {
        self.call(move |connection| {
            stack_operation::complete_stack_restack(connection, &completion)
        })
        .await
    }

    pub async fn load_stack_operation_restore_edges(
        &self,
        operation_id: RecordId,
        repository_identity: String,
    ) -> Result<Vec<StackEdgeRecord>> {
        self.call(move |connection| {
            stack_operation::load_stack_operation_restore_edges(
                connection,
                &operation_id,
                &repository_identity,
            )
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
        self.call(move |connection| {
            stack_operation::transition_stack_operation_state(
                connection,
                &id,
                &repository_identity,
                &next_state,
                updated_at_unix_ms,
            )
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
        self.call(move |connection| {
            stack_operation::set_stack_operation_step_state(
                connection,
                &operation_id,
                &repository_identity,
                ordinal,
                state,
                updated_at_unix_ms,
            )
        })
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
        self.call(move |connection| {
            stack_operation::resolve_uncertain_submission_step(
                connection,
                &operation_id,
                &repository_identity,
                ordinal,
                state,
                updated_at_unix_ms,
            )
        })
        .await
    }

    pub async fn append_stack_operation_steps(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        steps: Vec<StackOperationStepRecord>,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        self.call(move |connection| {
            stack_operation::append_stack_operation_steps(
                connection,
                &operation_id,
                &repository_identity,
                &steps,
                updated_at_unix_ms,
            )
        })
        .await
    }

    pub async fn find_stack_operation(
        &self,
        id: RecordId,
        repository_identity: String,
    ) -> Result<Option<StackOperationRecord>> {
        self.call(move |connection| {
            stack_operation::find_stack_operation(connection, &id, &repository_identity)
        })
        .await
    }

    pub async fn list_incomplete_stack_operations(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackOperationRecord>> {
        self.call(move |connection| {
            stack_operation::list_incomplete_stack_operations(connection, &repository_identity)
        })
        .await
    }

    pub async fn stack_operation_in_flight(
        &self,
        repository_identity: String,
        stack_id: String,
    ) -> Result<Option<String>> {
        self.call(move |connection| {
            stack_operation::stack_operation_in_flight(connection, &stack_id, &repository_identity)
        })
        .await
    }

    pub async fn list_recoverable_stack_operations(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackOperationRecord>> {
        self.call(move |connection| {
            stack_operation::list_recoverable_stack_operations(connection, &repository_identity)
        })
        .await
    }

    pub async fn list_stack_operation_ids_for_stack(
        &self,
        stack_id: String,
        repository_identity: String,
    ) -> Result<Vec<RecordId>> {
        self.call(move |connection| {
            stack_operation::list_stack_operation_ids_for_stack(
                connection,
                &stack_id,
                &repository_identity,
            )
        })
        .await
    }

    pub async fn prune_stack_operation_retention(
        &self,
        repository_identity: String,
    ) -> Result<usize> {
        self.call(move |connection| {
            stack_operation::prune_stack_operation_retention(connection, &repository_identity)
        })
        .await
    }

    pub(crate) fn call_blocking<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        if ON_SQL_WORKER.get() {
            return Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                "synchronous SQL worker reentry is forbidden".to_owned(),
            ));
        }
        let (responder, response) = std::sync::mpsc::sync_channel(1);
        let slot = QueueSlot::acquire(&self.queued);
        self.dispatch(Box::new(move |state| {
            let outcome = contain_job_panic(|| work(state.connection()?));
            drop(slot);
            drop(responder.send(outcome));
        }))?;
        response.recv().map_err(|_| {
            sql_failure(DISPATCH_OPERATION, SQL_DATABASE_SUBJECT, RESPONSE_LOST.to_owned())
        })?
    }

    pub(crate) async fn call<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    {
        self.with_state(move |state| {
            let connection = state.connection()?;
            work(connection)
        })
        .await
    }

    async fn with_state<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut WorkerState) -> Result<T> + Send + 'static,
    {
        let (responder, response) = oneshot::channel::<Result<T>>();
        let slot = QueueSlot::acquire(&self.queued);
        let job: Job = Box::new(move |state| {
            let outcome = contain_job_panic(|| work(state));
            drop(slot);
            drop(responder.send(outcome));
        });
        self.dispatch(job)?;
        match response.await {
            Ok(outcome) => outcome,
            Err(_) => Err(sql_failure(
                DISPATCH_OPERATION,
                SQL_DATABASE_SUBJECT,
                RESPONSE_LOST.to_string(),
            )),
        }
    }

    fn dispatch(&self, job: Job) -> Result<()> {
        #[cfg(feature = "test-support")]
        self.dispatched_round_trips.fetch_add(1, Ordering::SeqCst);
        let sender = self.sender.as_ref().ok_or_else(|| {
            sql_failure(DISPATCH_OPERATION, SQL_DATABASE_SUBJECT, WORKER_STOPPED.to_string())
        })?;
        match sender.try_send(job) {
            Ok(()) => Ok(()),
            Err(dispatch_error) => {
                #[cfg(feature = "test-support")]
                self.dispatched_round_trips.fetch_sub(1, Ordering::SeqCst);
                match dispatch_error {
                    mpsc::error::TrySendError::Full(_) => Err(Error::SchedulerSaturated {
                        queued: self.queued.load(Ordering::SeqCst),
                        capacity: SQL_WORKER_QUEUE_CAPACITY,
                    }),
                    mpsc::error::TrySendError::Closed(_) => Err(sql_failure(
                        DISPATCH_OPERATION,
                        SQL_DATABASE_SUBJECT,
                        WORKER_STOPPED.to_string(),
                    )),
                }
            }
        }
    }
}
