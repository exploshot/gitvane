use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::{Future, poll_fn};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase, JobProgress,
};
use store::JobSequenceLedger;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

const SUPERSEDED_JOB_CODE: &str = "job_superseded";

pub fn is_superseded(error: &Error) -> bool {
    is_live_duplicate(error)
        || matches!(error, Error::HistorySnapshotExpired | Error::HistoryIndexCancelled)
}

pub fn is_live_duplicate(error: &Error) -> bool {
    error.code() == SUPERSEDED_JOB_CODE
        || matches!(
            error,
            Error::JobCancelled {
                cause: shared_errors::JobCancellationCause::SchedulerShutdown,
                ..
            }
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitOperationKind {
    Read,
    ExclusiveRead,
    IndexedRead,
    Refresh,
    HeavyRead,
    InitialGraph,
    BackgroundRead,
    IndexBuild,
    DiffFiles,
    Mutation,
    TransportMutation,
    BackgroundTransportMutation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobLane {
    Interactive,
    Background,
}

impl GitOperationKind {
    pub fn lane(self) -> JobLane {
        match self {
            Self::BackgroundRead | Self::IndexBuild | Self::BackgroundTransportMutation => {
                JobLane::Background
            }
            _ => JobLane::Interactive,
        }
    }

    fn is_mutation(self) -> bool {
        matches!(self, Self::Mutation | Self::TransportMutation | Self::BackgroundTransportMutation)
    }

    fn excludes_refresh(self) -> bool {
        matches!(self, Self::Mutation | Self::TransportMutation)
    }

    fn takes_repository_slot(self) -> bool {
        self.excludes_refresh() || matches!(self, Self::Refresh | Self::ExclusiveRead)
    }

    fn is_transport(self) -> bool {
        matches!(self, Self::TransportMutation | Self::BackgroundTransportMutation)
    }
}

pub type ReadStarted = Arc<dyn Fn() + Send + Sync>;

tokio::task_local! {
    static READ_STARTED: ReadStarted;
}

pub async fn announcing_start<F: Future>(started: ReadStarted, task: F) -> F::Output {
    READ_STARTED.scope(started, task).await
}

const INTERACTIVE_SLOT_FLOOR: usize = 4;
const INTERACTIVE_SLOT_CAP: usize = 32;
const BACKGROUND_SLOT_FLOOR: usize = 2;
const BACKGROUND_SLOT_CAP: usize = 8;
const BACKGROUND_SLOT_DIVISOR: usize = 4;
const DIFF_FILES_SLOT_CAPACITY: usize = 1;
const INDEXED_READ_SLOT_CAPACITY: usize = 2;
const INDEX_BUILD_SLOT_CAPACITY: usize = 1;
const HEAVY_SLOT_CAPACITY: usize = 2;
const INITIAL_GRAPH_SLOT_CAPACITY: usize = 2;
const REFRESH_SLOT_CAPACITY: usize = 2;
pub const REPOSITORY_READ_CAPACITY: usize = 4;
const REPOSITORY_SERIAL_READ_CAPACITY: usize = 1;
pub const INTERACTIVE_READ_BUDGET: std::time::Duration = std::time::Duration::from_millis(100);
pub const INTERACTIVE_ADMISSION_RESERVE: usize = 1;
fn background_admission_capacity(admitted: usize) -> usize {
    admitted.saturating_sub(INTERACTIVE_ADMISSION_RESERVE).max(1)
}
pub const MUTATION_CAPACITY: usize = 4;
const MUTATION_REPOSITORY_CAPACITY: usize = 1;
const ADMISSION_CAPACITY: usize = 128;
const JOB_CAPACITY: usize = 512;
const INTERACTIVE_RECORD_RESERVE: usize = 1;
const CANCELLATION_TOMBSTONE_CAPACITY: usize = 512;
const CANCELLATION_TOMBSTONE_EXPIRY: Duration = Duration::from_secs(60);
const OWNED_CANCEL_POLL: Duration = Duration::from_millis(25);
pub const READ_QUEUE_DEADLINE: Duration = Duration::from_secs(90);
pub const ASYNC_READ_RUN_DEADLINE: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadRunPolicy {
    Bounded,
    Unbounded,
}

impl ReadRunPolicy {
    fn deadline(self) -> Option<Duration> {
        match self {
            Self::Bounded => Some(ASYNC_READ_RUN_DEADLINE),
            Self::Unbounded => None,
        }
    }
}
pub const BACKGROUND_STARVATION_LIMIT: usize = 4;
const RESULT_BYTES: usize = 32 * 1024 * 1024;
const QUERY_KEY_BYTES: usize = 256;
const ERROR_BYTES: usize = 1024;
const ANONYMOUS_QUERY: &str = "gitvane:anonymous";
const GLOBAL_SEQUENCE_SCOPE: &str = "global";
const REPOSITORY_SEQUENCE_SCOPE: &str = "repository";
pub const RUNNING_MUTATION_NOT_INTERRUPTIBLE: &str =
    "a running Git mutation cannot be cancelled; wait for completion";
const CLOSED: &str = "Git command dispatcher is closed";
const FAILED_WORKER: &str = "Git command worker did not complete";
const RUNTIME_UNAVAILABLE: &str = "Git command requires an active Tokio runtime";
const JOB_SEQUENCE_EXHAUSTED: &str = "job sequence is exhausted";
const STALE_MUTATION_SEQUENCE: &str = "Git mutation sequence is stale";
static JOB_SEQUENCE: AtomicU32 = AtomicU32::new(0);
static JOB_SEQUENCE_LEDGER: OnceLock<Mutex<Option<Arc<Mutex<JobSequenceLedger>>>>> =
    OnceLock::new();

pub fn issue_job_sequence() -> Result<u32, Error> {
    let ledger = lock(JOB_SEQUENCE_LEDGER.get_or_init(|| Mutex::new(None)))?;
    if let Some(ledger) = ledger.as_ref() {
        let issued = lock(ledger)?.reserve_next(JOB_SEQUENCE.load(Ordering::SeqCst))?;
        JOB_SEQUENCE.store(issued, Ordering::SeqCst);
        return Ok(issued);
    }
    JOB_SEQUENCE
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |sequence| sequence.checked_add(1))
        .map(|sequence| sequence + 1)
        .map_err(|_| Error::Validation { reason: JOB_SEQUENCE_EXHAUSTED.to_owned() })
}

#[derive(Debug, Clone)]
pub struct SchedulerLimits {
    pub admitted: usize,
    pub records: usize,
    pub result_bytes: usize,
}

impl Default for SchedulerLimits {
    fn default() -> Self {
        Self { admitted: ADMISSION_CAPACITY, records: JOB_CAPACITY, result_bytes: RESULT_BYTES }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ReadClass {
    General,
    Heavy,
    Refresh,
    InitialGraph,
}

struct State {
    closed: bool,
    consecutive_interactive_admissions: usize,
    sequence_ledger: Option<Arc<Mutex<JobSequenceLedger>>>,
    records: HashMap<JobId, Arc<Record>>,
    cancellation_tombstones: VecDeque<CancellationTombstone>,
    order: VecDeque<JobId>,
    interactive_waiters: VecDeque<Arc<Record>>,
    background_waiters: VecDeque<Arc<Record>>,
    diff_files_waiters: VecDeque<Arc<Record>>,
    indexed_read_waiters: VecDeque<Arc<Record>>,
    repository_slots: HashMap<PathBuf, Weak<Semaphore>>,
    mutation_slots: HashMap<PathBuf, Weak<Semaphore>>,
    background_repository_slots: HashMap<PathBuf, Weak<Semaphore>>,
    read_slots: HashMap<(PathBuf, ReadClass), Weak<Semaphore>>,
}

struct CancellationTombstone {
    job: JobId,
    repository: Option<PathBuf>,
    created_at: Instant,
}

struct Inner {
    state: Mutex<State>,
    active_mutations: AtomicUsize,
    submitted_jobs: AtomicUsize,
    read_epoch: AtomicUsize,
    mutations_drained: Notify,
    admission: Arc<Semaphore>,
    background_admission: Arc<Semaphore>,
    diff_files_admission: Arc<Semaphore>,
    indexed_read_admission: Arc<Semaphore>,
    admission_changed: Arc<Notify>,
    reads: Arc<Semaphore>,
    interactive_capacity: usize,
    background_capacity: usize,
    refresh: Arc<Semaphore>,
    indexed: Arc<Semaphore>,
    heavy: Arc<Semaphore>,
    initial_graph: Arc<Semaphore>,
    background: Arc<Semaphore>,
    index_build: Arc<Semaphore>,
    diff_files: Arc<Semaphore>,
    mutations: Arc<Semaphore>,
    background_transport: Arc<Semaphore>,
    legacy_mutation: Arc<Semaphore>,
    limits: SchedulerLimits,
}

#[derive(Clone)]
pub struct GitScheduler {
    inner: Arc<Inner>,
}

type SlotAcquisition =
    Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, tokio::sync::AcquireError>> + Send>>;

struct RecordState {
    slot_acquisition: Option<SlotAcquisition>,
    acquired_slots: Vec<OwnedSemaphorePermit>,
    admission_queued: bool,
    admission: Option<AdmissionLease>,
    progress: JobProgress,
    cancellation: Option<JobCancellationReason>,
    publication_started: bool,
    finished: bool,
    result: Option<Box<dyn Any + Send>>,
    joiners: usize,
    subscribers: HashSet<JobId>,
    detached: HashSet<JobId>,
}
struct Record {
    state: Mutex<RecordState>,
    repository: Option<PathBuf>,
    kind: GitOperationKind,
    result_type: TypeId,
    lane: JobLane,
    interruption: MutationInterruption,
    notify: Notify,
    result_notify: Notify,
    submitted_at: Instant,
    epoch: usize,
    result_bound: AtomicUsize,
    started: Option<ReadStarted>,
}

impl Record {
    fn announce_start(&self) {
        if let Some(started) = &self.started {
            started();
        }
    }
}

struct AdmissionLease {
    shared: Option<OwnedSemaphorePermit>,
    dedicated: Option<OwnedSemaphorePermit>,
    changed: Arc<Notify>,
}

impl Drop for AdmissionLease {
    fn drop(&mut self) {
        drop(self.shared.take());
        drop(self.dedicated.take());
        self.changed.notify_waiters();
    }
}

#[derive(Clone)]
struct JobSubmission {
    kind: GitOperationKind,
    lane: JobLane,
    interruption: MutationInterruption,
    repository: Option<PathBuf>,
    job: Option<JobId>,
    submitted_at: Instant,
}

struct RegisteredJob {
    record: Arc<Record>,
    joined: bool,
    mutation_slot: Option<Arc<Semaphore>>,
    repository_slot: Option<Arc<Semaphore>>,
    read_slot: Option<Arc<Semaphore>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationCancellation {
    RequestedBeforeExecution,
    AlreadyRunningOrFinished,
}

// see NGG-374: a mutation that stops between whole units of work, leaving a
// resumable journal, may be flagged for cancellation while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationInterruption {
    Unsupported,
    ResumableAtSafePoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunningMutationPolicy {
    Interrupt,
    Leave,
}

#[derive(Clone)]
pub struct JobContext {
    record: Arc<Record>,
}

impl JobContext {
    pub fn declare_result_bound(&self, bound: usize) {
        self.record.result_bound.store(bound, Ordering::Release);
    }

    pub fn checkpoint(&self) -> Result<(), Error> {
        let mut state = lock(&self.record.state)?;
        if !self.record.kind.is_mutation()
            && let Some(reason) = state.cancellation
        {
            state.progress.phase =
                JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint };
            return Err(cancelled_error(&state.progress.job, reason));
        }
        Ok(())
    }

    pub fn cancellation_requested(&self) -> Result<bool, Error> {
        Ok(lock(&self.record.state)?.cancellation.is_some())
    }

    pub fn complete_transport_cancellation(&self) -> Result<(), Error> {
        if !self.record.kind.is_transport() {
            return Err(invalid("only transport mutations have cooperative cancellation"));
        }
        let mut state = lock(&self.record.state)?;
        let reason = state
            .cancellation
            .ok_or_else(|| invalid("transport cancellation was not requested"))?;
        state.progress.phase =
            JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint };
        Ok(())
    }

    pub fn complete_safe_point_cancellation(&self) -> Result<(), Error> {
        if self.record.kind != GitOperationKind::Mutation
            || self.record.interruption != MutationInterruption::ResumableAtSafePoint
        {
            return Err(invalid("only resumable mutations stop at a safe point"));
        }
        let mut state = lock(&self.record.state)?;
        let reason = state
            .cancellation
            .ok_or_else(|| invalid("safe-point cancellation was not requested"))?;
        state.progress.phase =
            JobPhase::Cancelled { reason, point: JobCancellationPoint::SafePoint };
        Ok(())
    }

    pub fn checkpoint_mutation_safe_point(&self) -> Result<(), Error> {
        if self.record.kind != GitOperationKind::Mutation
            || self.record.interruption != MutationInterruption::ResumableAtSafePoint
        {
            return Err(invalid("only safe-point mutations have a cancellation checkpoint"));
        }
        let mut state = lock(&self.record.state)?;
        if let Some(reason) = state.cancellation {
            state.progress.phase =
                JobPhase::Cancelled { reason, point: JobCancellationPoint::SafePoint };
            return Err(cancelled_error(&state.progress.job, reason));
        }
        Ok(())
    }

    pub fn begin_mutation_publication(&self) -> Result<(), Error> {
        if self.record.kind != GitOperationKind::Mutation
            || self.record.interruption != MutationInterruption::ResumableAtSafePoint
        {
            return Err(invalid("only safe-point mutations have a publication barrier"));
        }
        let mut state = lock(&self.record.state)?;
        if let Some(reason) = state.cancellation {
            state.progress.phase =
                JobPhase::Cancelled { reason, point: JobCancellationPoint::SafePoint };
            return Err(cancelled_error(&state.progress.job, reason));
        }
        if state.publication_started {
            return Err(invalid("mutation publication has already begun"));
        }
        state.publication_started = true;
        Ok(())
    }

    pub fn report(&self, completed_units: u32, total_units: Option<u32>) -> Result<(), Error> {
        self.checkpoint()?;
        let mut state = lock(&self.record.state)?;
        if !matches!(state.progress.phase, JobPhase::Running) {
            return Err(invalid("job is not running"));
        }
        if completed_units < state.progress.completed_units
            || total_units.is_some_and(|total| completed_units > total)
        {
            return Err(invalid("job progress must be monotonic and within its total"));
        }
        state.progress.completed_units = completed_units;
        state.progress.total_units = total_units;
        Ok(())
    }
}

impl GitScheduler {
    pub fn new(limits: SchedulerLimits) -> Result<Self, Error> {
        if limits.admitted == 0
            || limits.admitted > ADMISSION_CAPACITY
            || limits.records < limits.admitted
            || limits.records > JOB_CAPACITY
            || limits.result_bytes == 0
            || limits.result_bytes > RESULT_BYTES
        {
            return Err(invalid("invalid job scheduler limits"));
        }
        Self::with_limits(limits)
    }

    pub fn new_persistent(limits: SchedulerLimits, app_data_dir: &Path) -> Result<Self, Error> {
        let scheduler = Self::new(limits)?;
        let ledger = JobSequenceLedger::open(app_data_dir)?;
        let mut issuer = lock(JOB_SEQUENCE_LEDGER.get_or_init(|| Mutex::new(None)))?;
        JOB_SEQUENCE.fetch_max(ledger.max_sequence()?, Ordering::SeqCst);
        let ledger = Arc::new(Mutex::new(ledger));
        lock(&scheduler.inner.state)?.sequence_ledger = Some(Arc::clone(&ledger));
        *issuer = Some(ledger);
        Ok(scheduler)
    }

    fn with_limits(limits: SchedulerLimits) -> Result<Self, Error> {
        let parallelism = std::thread::available_parallelism()
            .map_err(|error| Error::SchedulerParallelismUnavailable { detail: error.to_string() })?
            .get();
        let interactive = parallelism.clamp(INTERACTIVE_SLOT_FLOOR, INTERACTIVE_SLOT_CAP);
        let background = (parallelism / BACKGROUND_SLOT_DIVISOR)
            .clamp(BACKGROUND_SLOT_FLOOR, BACKGROUND_SLOT_CAP);
        Ok(Self {
            inner: Arc::new(Inner {
                active_mutations: AtomicUsize::new(0),
                submitted_jobs: AtomicUsize::new(0),
                read_epoch: AtomicUsize::new(0),
                mutations_drained: Notify::new(),
                admission: Arc::new(Semaphore::new(limits.admitted)),
                background_admission: Arc::new(Semaphore::new(background_admission_capacity(
                    limits.admitted,
                ))),
                diff_files_admission: Arc::new(Semaphore::new(DIFF_FILES_SLOT_CAPACITY)),
                indexed_read_admission: Arc::new(Semaphore::new(INDEXED_READ_SLOT_CAPACITY)),
                admission_changed: Arc::new(Notify::new()),
                reads: Arc::new(Semaphore::new(interactive)),
                interactive_capacity: interactive,
                background_capacity: background,
                refresh: Arc::new(Semaphore::new(REFRESH_SLOT_CAPACITY)),
                indexed: Arc::new(Semaphore::new(INDEXED_READ_SLOT_CAPACITY)),
                heavy: Arc::new(Semaphore::new(HEAVY_SLOT_CAPACITY)),
                initial_graph: Arc::new(Semaphore::new(INITIAL_GRAPH_SLOT_CAPACITY)),
                background: Arc::new(Semaphore::new(background)),
                index_build: Arc::new(Semaphore::new(INDEX_BUILD_SLOT_CAPACITY)),
                diff_files: Arc::new(Semaphore::new(DIFF_FILES_SLOT_CAPACITY)),
                mutations: Arc::new(Semaphore::new(MUTATION_CAPACITY)),
                background_transport: Arc::new(Semaphore::new(MUTATION_CAPACITY)),
                legacy_mutation: Arc::new(Semaphore::new(MUTATION_REPOSITORY_CAPACITY)),
                state: Mutex::new(State {
                    closed: false,
                    consecutive_interactive_admissions: 0,
                    sequence_ledger: None,
                    records: HashMap::new(),
                    cancellation_tombstones: VecDeque::new(),
                    order: VecDeque::new(),
                    interactive_waiters: VecDeque::new(),
                    background_waiters: VecDeque::new(),
                    diff_files_waiters: VecDeque::new(),
                    indexed_read_waiters: VecDeque::new(),
                    repository_slots: HashMap::new(),
                    mutation_slots: HashMap::new(),
                    background_repository_slots: HashMap::new(),
                    read_slots: HashMap::new(),
                }),
                limits,
            }),
        })
    }

    pub fn poll(&self, job: &JobId) -> Result<JobProgress, Error> {
        let record = self.record(job)?;
        let state = lock(&record.state)?;
        let mut progress = if state.detached.contains(job) && !record.kind.is_mutation() {
            cancelled_progress(job, JobCancellationReason::RequestedByUser)
        } else {
            state.progress.clone()
        };
        progress.job = job.clone();
        Ok(progress)
    }

    pub fn poll_for_repository(
        &self,
        job: &JobId,
        repository: &Path,
    ) -> Result<JobProgress, Error> {
        let record = self.record_for_repository(job, repository)?;
        let state = lock(&record.state)?;
        let mut progress = if state.detached.contains(job) && !record.kind.is_mutation() {
            cancelled_progress(job, JobCancellationReason::RequestedByUser)
        } else {
            state.progress.clone()
        };
        progress.job = job.clone();
        Ok(progress)
    }

    pub fn invalidate_reads(&self) {
        self.inner.read_epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub fn submitted_job_count(&self) -> usize {
        self.inner.submitted_jobs.load(Ordering::Acquire)
    }

    pub fn interactive_read_capacity(&self) -> usize {
        self.inner.interactive_capacity
    }

    pub fn background_read_capacity(&self) -> usize {
        self.inner.background_capacity
    }

    pub fn indexed_read_capacity(&self) -> usize {
        INDEXED_READ_SLOT_CAPACITY
    }

    pub fn admitted_count(&self) -> usize {
        self.inner.limits.admitted - self.inner.admission.available_permits()
            + background_admission_capacity(self.inner.limits.admitted)
            - self.inner.background_admission.available_permits()
            + DIFF_FILES_SLOT_CAPACITY
            - self.inner.diff_files_admission.available_permits()
            + INDEXED_READ_SLOT_CAPACITY
            - self.inner.indexed_read_admission.available_permits()
    }

    #[cfg(feature = "test-support")]
    pub fn waiting_for_admission(&self, job: &JobId) -> Result<bool, Error> {
        let record = self.record(job)?;
        Ok(lock(&record.state)?.admission_queued)
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_admission_write(&self) -> Result<(), Error> {
        let state = lock(&self.inner.state)?;
        let ledger = state
            .sequence_ledger
            .as_ref()
            .ok_or_else(|| invalid("job sequence ledger is missing"))?;
        lock(ledger)?.fail_next_accept_write();
        Ok(())
    }

    fn record(&self, job: &JobId) -> Result<Arc<Record>, Error> {
        validate_job(job)?;
        let state = lock(&self.inner.state)?;
        state.records.get(job).cloned().ok_or_else(|| Error::JobNotFound {
            query_key: job.query_key.clone(),
            sequence: job.sequence,
        })
    }

    fn record_for_repository(&self, job: &JobId, repository: &Path) -> Result<Arc<Record>, Error> {
        let record = self.record(job)?;
        if record.repository.as_deref() != Some(repository) {
            return Err(Error::JobNotFound {
                query_key: job.query_key.clone(),
                sequence: job.sequence,
            });
        }
        Ok(record)
    }

    pub fn cancel(&self, request: &JobCancelRequest) -> Result<JobProgress, Error> {
        if request.reason != JobCancellationReason::RequestedByUser {
            return Err(invalid("only user-requested cancellation may be submitted"));
        }
        self.cancel_with_repository(request, None)
    }

    pub(crate) fn reject_if_cancelled_early(&self, job: &JobId) -> Result<(), Error> {
        let mut registry = lock(&self.inner.state)?;
        prune_cancellation_tombstones(&mut registry.cancellation_tombstones);
        let Some(index) = registry
            .cancellation_tombstones
            .iter()
            .position(|entry| entry.job == *job && entry.repository.is_none())
        else {
            return Ok(());
        };
        registry.cancellation_tombstones.remove(index);
        Err(cancelled_error(job, JobCancellationReason::RequestedByUser))
    }

    pub fn cancel_for_repository(
        &self,
        request: &JobCancelRequest,
        repository: &Path,
    ) -> Result<JobProgress, Error> {
        if request.reason != JobCancellationReason::RequestedByUser {
            return Err(invalid("only user-requested cancellation may be submitted"));
        }
        self.cancel_with_repository(request, Some(repository))
    }

    fn cancel_with_repository(
        &self,
        request: &JobCancelRequest,
        repository: Option<&Path>,
    ) -> Result<JobProgress, Error> {
        validate_job(&request.job)?;
        let mut registry = lock(&self.inner.state)?;
        let record = registry.records.get(&request.job).cloned().filter(|record| {
            repository.is_none_or(|repository| record.repository.as_deref() == Some(repository))
        });
        let Some(record) = record else {
            prune_cancellation_tombstones(&mut registry.cancellation_tombstones);
            if let Some(index) = registry.cancellation_tombstones.iter().position(|entry| {
                entry.job == request.job && entry.repository.as_deref() == repository
            }) {
                registry.cancellation_tombstones.remove(index);
            } else if registry.cancellation_tombstones.len() == CANCELLATION_TOMBSTONE_CAPACITY {
                registry.cancellation_tombstones.pop_front();
            }
            registry.cancellation_tombstones.push_back(CancellationTombstone {
                job: request.job.clone(),
                repository: repository.map(Path::to_path_buf),
                created_at: Instant::now(),
            });
            return Ok(cancelled_progress(&request.job, request.reason));
        };
        let mut state = lock(&record.state)?;
        if state.detached.contains(&request.job) {
            return Ok(cancelled_progress(&request.job, request.reason));
        }
        if terminal(&state.progress.phase) {
            let mut progress = state.progress.clone();
            progress.job = request.job.clone();
            return Ok(progress);
        }
        if !record.kind.is_mutation() && state.subscribers.len() > 1 {
            if !state.subscribers.remove(&request.job) {
                return Err(invalid("job submitter is missing"));
            }
            state.detached.insert(request.job.clone());
            record.result_notify.notify_waiters();
            return Ok(cancelled_progress(&request.job, request.reason));
        }
        drop(state);
        drop(registry);
        request_cancellation(&record, request.reason, RunningMutationPolicy::Interrupt)?;
        self.inner.admission_changed.notify_waiters();
        let mut progress = lock(&record.state)?.progress.clone();
        progress.job = request.job.clone();
        prune_terminal_waiters(&self.inner, &record)?;
        Ok(progress)
    }

    pub fn cancel_queued_mutation(&self, job: &JobId) -> Result<MutationCancellation, Error> {
        let record = self.record(job)?;
        if record.kind != GitOperationKind::Mutation {
            return Err(invalid("mutation cancellation requires a mutation job"));
        }
        let mut state = lock(&record.state)?;
        if terminal(&state.progress.phase) || state.progress.phase == JobPhase::Running {
            return Ok(MutationCancellation::AlreadyRunningOrFinished);
        }
        if state.cancellation.is_none() {
            state.cancellation = Some(JobCancellationReason::RequestedByUser);
        }
        record.notify.notify_one();
        self.inner.admission_changed.notify_waiters();
        Ok(MutationCancellation::RequestedBeforeExecution)
    }

    pub fn shutdown(&self) -> Result<(), Error> {
        let mut state = lock(&self.inner.state)?;
        state.closed = true;
        self.inner.admission.close();
        self.inner.background_admission.close();
        self.inner.diff_files_admission.close();
        self.inner.indexed_read_admission.close();
        for record in state.records.values() {
            request_cancellation(
                record,
                JobCancellationReason::SchedulerShutdown,
                RunningMutationPolicy::Leave,
            )?;
        }
        self.inner.admission_changed.notify_waiters();
        Ok(())
    }

    pub async fn shutdown_and_drain(&self) -> Result<(), Error> {
        self.shutdown()?;
        loop {
            let notified = self.inner.mutations_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.inner.active_mutations.load(Ordering::Acquire) == 0 {
                return Ok(());
            }
            notified.await;
        }
    }

    pub async fn run<T, F>(
        &self,
        kind: GitOperationKind,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        let kind = if crate::review_precompute::background_lane_active()
            && !kind.is_mutation()
            && !matches!(kind, GitOperationKind::DiffFiles | GitOperationKind::IndexedRead)
        {
            GitOperationKind::BackgroundRead
        } else {
            kind
        };
        self.submit(
            JobSubmission {
                kind,
                lane: kind.lane(),
                interruption: MutationInterruption::Unsupported,
                repository,
                job,
                submitted_at: Instant::now(),
            },
            operation,
        )
        .await
    }

    pub async fn run_owned_cancellable<T, F>(
        &self,
        kind: GitOperationKind,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        cancel: &AtomicBool,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        let submitted_job = job.ok_or_else(|| invalid("job identity is required"))?;
        let submission = JobSubmission {
            kind,
            lane: kind.lane(),
            interruption: MutationInterruption::Unsupported,
            repository: repository.clone(),
            job: Some(submitted_job.clone()),
            submitted_at: Instant::now(),
        };
        let RegisteredJob { record, joined, mutation_slot, repository_slot, read_slot } = self
            .register_waiting_with_cancel(submission, TypeId::of::<T>(), Some(cancel), false)
            .await?;
        if !joined {
            lock(&record.state)?.joiners += 1;
        }
        let _joiner = JoinGuard {
            record: Arc::clone(&record),
            job: submitted_job.clone(),
            inner: Arc::clone(&self.inner),
        };
        if joined {
            return Err(invalid("owned job joined an existing execution"));
        }
        let execution = self.execute_registered(
            Arc::clone(&record),
            RegisteredExecution {
                kind,
                lane: kind.lane(),
                submitted_job: submitted_job.clone(),
                slots: ExecutionSlots {
                    mutation: mutation_slot,
                    repository: repository_slot,
                    read: read_slot,
                },
            },
            operation,
        );
        tokio::pin!(execution);
        let cancelled = async {
            while !cancel.load(Ordering::Acquire) {
                tokio::time::sleep(OWNED_CANCEL_POLL).await;
            }
        };
        let result = tokio::select! {
            biased;
            _ = cancelled => {
                let request = JobCancelRequest {
                    job: submitted_job,
                    reason: JobCancellationReason::RequestedByUser,
                };
                let cancel_error = match repository.as_deref() {
                    Some(repository) => self.cancel_for_repository(&request, repository).err(),
                    None => self.cancel(&request).err(),
                };
                let result = execution.await;
                match cancel_error {
                    Some(error) => Err(error),
                    None => result,
                }
            }
            result = &mut execution => result,
        };
        finish_if_pending(&self.inner, &record, &result);
        result
    }

    pub async fn run_read_in_lane<T, F>(
        &self,
        kind: GitOperationKind,
        lane: JobLane,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.run_read_in_lane_started(kind, lane, repository, job, Instant::now(), operation).await
    }

    pub(crate) async fn run_read_in_lane_started<T, F>(
        &self,
        kind: GitOperationKind,
        lane: JobLane,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        submitted_at: Instant,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        if kind.is_mutation() {
            return Err(invalid("read submission cannot run a mutation"));
        }
        let lane = if matches!(kind, GitOperationKind::DiffFiles | GitOperationKind::IndexedRead) {
            JobLane::Interactive
        } else if crate::review_precompute::background_lane_active() {
            JobLane::Background
        } else {
            lane
        };
        self.submit(
            JobSubmission {
                kind,
                lane,
                interruption: MutationInterruption::Unsupported,
                repository,
                job,
                submitted_at,
            },
            operation,
        )
        .await
    }

    pub async fn run_read_async<T, F, Fut>(&self, job: JobId, operation: F) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        let kind = if crate::review_precompute::background_lane_active() {
            GitOperationKind::BackgroundRead
        } else {
            GitOperationKind::Read
        };
        self.run_read_async_kind(job, kind, None, ReadRunPolicy::Bounded, operation).await
    }

    pub async fn run_read_async_scoped<T, F, Fut>(
        &self,
        job: JobId,
        repository: PathBuf,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.run_read_async_kind(
            job,
            GitOperationKind::BackgroundRead,
            Some(repository),
            ReadRunPolicy::Unbounded,
            operation,
        )
        .await
    }

    pub async fn run_background_async<T, F, Fut>(
        &self,
        job: JobId,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.run_read_async_kind(
            job,
            GitOperationKind::BackgroundRead,
            None,
            ReadRunPolicy::Unbounded,
            operation,
        )
        .await
    }

    async fn run_read_async_kind<T, F, Fut>(
        &self,
        job: JobId,
        kind: GitOperationKind,
        repository: Option<PathBuf>,
        policy: ReadRunPolicy,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        let submitted_job = job.clone();
        let RegisteredJob { record, joined, .. } = self
            .register_waiting(
                JobSubmission {
                    kind,
                    lane: kind.lane(),
                    interruption: MutationInterruption::Unsupported,
                    repository,
                    job: Some(job),
                    submitted_at: Instant::now(),
                },
                TypeId::of::<T>(),
            )
            .await?;
        if joined {
            return join_result(&record, &submitted_job, &self.inner).await;
        }
        lock(&record.state)?.joiners += 1;
        let scheduler = (*self).clone();
        let worker_record = Arc::clone(&record);
        let waiter_job = submitted_job.clone();
        tokio::spawn(async move {
            let result = scheduler
                .execute_async_read(
                    Arc::clone(&worker_record),
                    kind,
                    policy,
                    submitted_job,
                    operation,
                )
                .await;
            finish_if_pending(&scheduler.inner, &worker_record, &result);
        });
        join_result(&record, &waiter_job, &self.inner).await
    }

    async fn execute_async_read<T, F, Fut>(
        &self,
        record: Arc<Record>,
        kind: GitOperationKind,
        policy: ReadRunPolicy,
        submitted_job: JobId,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        let _guard = AsyncReadGuard(Arc::clone(&record), Arc::clone(&self.inner));
        let slot = if kind.lane() == JobLane::Background {
            &self.inner.background
        } else {
            &self.inner.reads
        };
        bounded_queue(&record, async {
            acquire(Arc::clone(slot), &record).await?;
            acquire_admission(&self.inner, &record).await
        })
        .await?;
        let context = JobContext { record: Arc::clone(&record) };
        let permits = {
            let mut state = lock(&record.state)?;
            if let Some(reason) = state.cancellation {
                return Err(cancelled_error(&state.progress.job, reason));
            }
            state.progress.phase = JobPhase::Running;
            record.announce_start();
            (
                state.admission.take().ok_or_else(|| invalid("read admission is missing"))?,
                std::mem::take(&mut state.acquired_slots),
            )
        };
        let result = tokio::select! {
            biased;
            _ = record.notify.notified() => {
                context.checkpoint()?;
                Err(invalid("read notification without cancellation"))
            }
            result = bounded_run(&record, policy, operation(context.clone())) => result.and_then(|value| {
                context.checkpoint()?;
                check_job_result(&record, &value, self.inner.limits.result_bytes)?;
                Ok(value)
            }),
        };
        drop(permits);
        finish(&self.inner, &record, &result)?;
        if lock(&record.state)?.detached.contains(&submitted_job) {
            return Err(cancelled_error(&submitted_job, JobCancellationReason::RequestedByUser));
        }
        result
    }

    pub async fn run_mutation<T, F>(
        &self,
        interruption: MutationInterruption,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.submit(
            JobSubmission {
                kind: GitOperationKind::Mutation,
                lane: JobLane::Interactive,
                interruption,
                repository,
                job,
                submitted_at: Instant::now(),
            },
            operation,
        )
        .await
    }

    async fn submit<T, F>(&self, submission: JobSubmission, operation: F) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| ipc(RUNTIME_UNAVAILABLE))?;
        let (kind, lane) = (submission.kind, submission.lane);
        let submitted_job =
            submission.job.clone().ok_or_else(|| invalid("job identity is required"))?;
        let RegisteredJob { record, joined, mutation_slot, repository_slot, read_slot } =
            self.register_waiting(submission, TypeId::of::<T>()).await?;
        if joined {
            return join_result(&record, &submitted_job, &self.inner).await;
        }
        lock(&record.state)?.joiners += 1;
        let scheduler = (*self).clone();
        let worker_record = Arc::clone(&record);
        let waiter_job = submitted_job.clone();
        runtime.spawn(async move {
            let result = scheduler
                .execute_registered(
                    Arc::clone(&worker_record),
                    RegisteredExecution {
                        kind,
                        lane,
                        submitted_job,
                        slots: ExecutionSlots {
                            mutation: mutation_slot,
                            repository: repository_slot,
                            read: read_slot,
                        },
                    },
                    operation,
                )
                .await;
            finish_if_pending(&scheduler.inner, &worker_record, &result);
        });
        join_result(&record, &waiter_job, &self.inner).await
    }

    async fn execute_registered<T, F>(
        &self,
        record: Arc<Record>,
        execution: RegisteredExecution,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        let RegisteredExecution { kind, lane, submitted_job, slots } = execution;
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| ipc(RUNTIME_UNAVAILABLE))?;
        let mut guard = QueuedGuard {
            record: Arc::clone(&record),
            inner: Arc::clone(&self.inner),
            started: false,
        };
        let class_slots = match (lane, kind) {
            (_, GitOperationKind::BackgroundTransportMutation) => &self.inner.background_transport,
            (_, GitOperationKind::Mutation | GitOperationKind::TransportMutation) => {
                &self.inner.mutations
            }
            (_, GitOperationKind::DiffFiles) => &self.inner.diff_files,
            (_, GitOperationKind::IndexBuild) => &self.inner.index_build,
            (JobLane::Background, _) => &self.inner.background,
            (_, GitOperationKind::Read | GitOperationKind::ExclusiveRead) => &self.inner.reads,
            (_, GitOperationKind::Refresh) => &self.inner.refresh,
            (_, GitOperationKind::IndexedRead) => &self.inner.indexed,
            (_, GitOperationKind::HeavyRead) => &self.inner.heavy,
            (_, GitOperationKind::InitialGraph) => &self.inner.initial_graph,
            (_, GitOperationKind::BackgroundRead) => &self.inner.background,
        };
        let class_slots = Arc::clone(class_slots);
        let inner = Arc::clone(&self.inner);
        let queued = {
            let record = Arc::clone(&record);
            async move {
                if let Some(slot) = slots.mutation {
                    acquire(slot, &record).await?;
                }
                if let Some(slot) = slots.repository {
                    acquire(slot, &record).await?;
                }
                if let Some(slot) = slots.read {
                    acquire(slot, &record).await?;
                }
                acquire(class_slots, &record).await?;
                acquire_admission(&inner, &record).await
            }
        };
        if kind.is_mutation() {
            queued.await?;
        } else {
            bounded_queue(&record, queued).await?;
        }
        let permits = {
            let mut state = lock(&record.state)?;
            if let Some(reason) = state.cancellation {
                state.progress.phase =
                    JobPhase::Cancelled { reason, point: JobCancellationPoint::BeforeExecution };
                return Err(cancelled_error(&state.progress.job, reason));
            }
            let admission =
                state.admission.take().ok_or_else(|| invalid("queued admission is missing"))?;
            (admission, std::mem::take(&mut state.acquired_slots))
        };
        guard.started = true;
        let _running = RunningGuard(Arc::clone(&record), Arc::clone(&self.inner));
        let result_bytes = self.inner.limits.result_bytes;
        let inner = Arc::clone(&self.inner);
        runtime
            .spawn_blocking(move || {
                {
                    let mut state = lock(&record.state)?;
                    if let Some(reason) = state.cancellation {
                        state.progress.phase = JobPhase::Cancelled {
                            reason,
                            point: JobCancellationPoint::BeforeExecution,
                        };
                        return Err(cancelled_error(&state.progress.job, reason));
                    }
                    state.progress.phase = JobPhase::Running;
                }
                record.announce_start();
                let queued = record.submitted_at.elapsed();
                if kind.is_mutation() {
                    inner.active_mutations.fetch_add(1, Ordering::AcqRel);
                }
                let _mutation =
                    MutationCompletion { inner: Arc::clone(&inner), active: kind.is_mutation() };
                let context = JobContext { record: Arc::clone(&record) };
                git_engine::take_read_open_time();
                let compute_started = Instant::now();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let result = operation(context.clone());
                    let open = git_engine::take_read_open_time();
                    let compute = compute_started.elapsed().saturating_sub(open);
                    let serialize_started = Instant::now();
                    let result = result.and_then(|value| {
                        context.checkpoint()?;
                        check_job_result(&record, &value, result_bytes)?;
                        Ok(value)
                    });
                    (result, open, compute, serialize_started.elapsed())
                }));
                let (result, open, compute, serialize) = match result {
                    Ok(timed) => timed,
                    Err(_) => (
                        Err(ipc(FAILED_WORKER)),
                        git_engine::take_read_open_time(),
                        compute_started.elapsed(),
                        Duration::ZERO,
                    ),
                };
                report_slow_job(&record, queued, open, compute, serialize);
                drop(permits);
                if kind.is_mutation() {
                    inner.read_epoch.fetch_add(1, Ordering::AcqRel);
                }
                finish(&inner, &record, &result)?;
                if lock(&record.state)?.detached.contains(&submitted_job) {
                    return Err(cancelled_error(
                        &submitted_job,
                        JobCancellationReason::RequestedByUser,
                    ));
                }
                result
            })
            .await
            .map_err(|_| ipc(FAILED_WORKER))?
    }

    async fn register_waiting(
        &self,
        submission: JobSubmission,
        result_type: TypeId,
    ) -> Result<RegisteredJob, Error> {
        self.register_waiting_with_cancel(submission, result_type, None, true).await
    }

    async fn register_waiting_with_cancel(
        &self,
        submission: JobSubmission,
        result_type: TypeId,
        cancel: Option<&AtomicBool>,
        allow_join: bool,
    ) -> Result<RegisteredJob, Error> {
        let waiting_since = Instant::now();
        loop {
            if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
                let job =
                    submission.job.as_ref().ok_or_else(|| invalid("job identity is required"))?;
                return Err(cancelled_error(job, JobCancellationReason::RequestedByUser));
            }
            let notified = self.inner.admission_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.register(submission.clone(), result_type, allow_join) {
                Err(Error::SchedulerSaturated { .. }) if submission.lane == JobLane::Background => {
                    if submission.kind.is_mutation() {
                        if cancel.is_some() {
                            tokio::select! {
                                _ = notified => {},
                                _ = tokio::time::sleep(OWNED_CANCEL_POLL) => {},
                            }
                        } else {
                            notified.await;
                        }
                        continue;
                    }
                    let remaining = READ_QUEUE_DEADLINE.saturating_sub(waiting_since.elapsed());
                    if remaining.is_zero() {
                        let job = submission
                            .job
                            .as_ref()
                            .ok_or_else(|| invalid("job identity is required"))?;
                        return Err(queue_deadline_exceeded(&job.query_key));
                    }
                    let poll = if cancel.is_some() { OWNED_CANCEL_POLL } else { remaining };
                    tokio::select! {
                        _ = notified => {},
                        _ = tokio::time::sleep(poll.min(remaining)) => {},
                    }
                }
                result => return result,
            }
        }
    }

    fn register(
        &self,
        submission: JobSubmission,
        result_type: TypeId,
        allow_join: bool,
    ) -> Result<RegisteredJob, Error> {
        let JobSubmission { kind, lane, interruption, repository, job, submitted_at } = submission;
        let mut state = lock(&self.inner.state)?;
        let epoch = self.inner.read_epoch.load(Ordering::Acquire);
        if state.closed {
            return Err(ipc(CLOSED));
        }
        let job = job.ok_or_else(|| invalid("job identity is required"))?;
        validate_job(&job)?;
        if state.records.contains_key(&job) {
            return Err(invalid("job identity has already been submitted"));
        }
        if state.sequence_ledger.is_none() {
            state.sequence_ledger = Some(Arc::new(Mutex::new(JobSequenceLedger::new()?)));
        }
        let key = sequence_key(repository.as_deref(), &job.query_key);
        let ledger = state
            .sequence_ledger
            .as_ref()
            .ok_or_else(|| invalid("job sequence ledger is missing"))?;
        lock(ledger)?.validate_issued(job.sequence)?;
        if lock(ledger)?.last_sequence(&key)?.is_some_and(|sequence| sequence >= job.sequence) {
            return Err(stale_submission(kind, &job));
        }
        prune_cancellation_tombstones(&mut state.cancellation_tombstones);
        let tombstoned = state.cancellation_tombstones.iter().position(|entry| {
            entry.job == job
                && entry
                    .repository
                    .as_deref()
                    .is_none_or(|scope| Some(scope) == repository.as_deref())
        });
        let matching_read = if !allow_join || kind.is_mutation() || tombstoned.is_some() {
            None
        } else {
            state
                .records
                .iter()
                .find_map(|(id, existing)| {
                    (id.query_key == job.query_key
                        && existing.repository == repository
                        && existing.kind == kind
                        && existing.result_type == result_type
                        && existing.lane == lane
                        && existing.epoch == epoch)
                        .then_some(existing)
                        .and_then(|existing| match lock(&existing.state) {
                            Ok(mut guard)
                                if matches!(
                                    guard.progress.phase,
                                    JobPhase::Queued | JobPhase::Running
                                ) =>
                            {
                                guard.joiners += 1;
                                guard.subscribers.insert(job.clone());
                                Some(Ok(Arc::clone(existing)))
                            }
                            Ok(_) => None,
                            Err(error) => Some(Err(error)),
                        })
                })
                .transpose()?
        };
        if let Some(existing) = matching_read {
            let accepted = state
                .sequence_ledger
                .as_ref()
                .ok_or_else(|| invalid("job sequence ledger is missing"))
                .and_then(|ledger| lock(ledger)?.accept(&key, job.sequence))
                .and_then(
                    |accepted| {
                        if accepted { Ok(()) } else { Err(stale_submission(kind, &job)) }
                    },
                );
            if let Err(error) = accepted {
                let mut guard = lock(&existing.state)?;
                guard.joiners -= 1;
                guard.subscribers.remove(&job);
                return Err(error);
            }
            state.records.insert(job, Arc::clone(&existing));
            self.inner.submitted_jobs.fetch_add(1, Ordering::AcqRel);
            return Ok(RegisteredJob {
                record: existing,
                joined: true,
                mutation_slot: None,
                repository_slot: None,
                read_slot: None,
            });
        }
        let queued = state.order.iter().try_fold(0usize, |count, id| {
            let record =
                state.records.get(id).ok_or_else(|| invalid("job registry is inconsistent"))?;
            Ok::<_, Error>(
                count
                    + usize::from(
                        record.lane == lane
                            && matches!(lock(&record.state)?.progress.phase, JobPhase::Queued),
                    ),
            )
        })?;
        let queue_limit = if lane == JobLane::Background {
            self.inner.limits.records.saturating_sub(INTERACTIVE_RECORD_RESERVE).max(1)
        } else {
            self.inner.limits.records
        };
        let superseded = state.order.iter().try_fold(0usize, |count, id| {
            let record =
                state.records.get(id).ok_or_else(|| invalid("job registry is inconsistent"))?;
            Ok::<_, Error>(
                count
                    + usize::from(
                        id.query_key == job.query_key
                            && record.repository == repository
                            && record.lane == lane
                            && !record.kind.is_mutation()
                            && (kind.is_mutation()
                                || (record.kind == kind
                                    && record.lane == lane
                                    && record.result_type == result_type))
                            && matches!(lock(&record.state)?.progress.phase, JobPhase::Queued),
                    ),
            )
        })?;
        if tombstoned.is_none() && queued.saturating_sub(superseded) >= queue_limit {
            return Err(Error::SchedulerSaturated {
                queued: queued as u32,
                capacity: queue_limit as u32,
            });
        }
        let lane_records = state
            .order
            .iter()
            .filter(|id| state.records.get(*id).is_some_and(|record| record.lane == lane))
            .count();
        let mut removable = Vec::new();
        if lane_records >= self.inner.limits.records {
            for id in &state.order {
                if lane_records - removable.len() < self.inner.limits.records {
                    break;
                }
                let old =
                    state.records.get(id).ok_or_else(|| invalid("job registry is inconsistent"))?;
                if old.lane != lane {
                    continue;
                }
                let old_state = lock(&old.state)?;
                if old_state.finished
                    || (id.query_key == job.query_key
                        && old.repository == repository
                        && !old.kind.is_mutation()
                        && (kind.is_mutation()
                            || (old.kind == kind
                                && old.lane == lane
                                && old.result_type == result_type))
                        && matches!(old_state.progress.phase, JobPhase::Queued))
                {
                    removable.push(id.clone());
                }
            }
        }
        if lane_records - removable.len() >= self.inner.limits.records {
            return Err(Error::SchedulerSaturated {
                queued: lane_records as u32,
                capacity: self.inner.limits.records as u32,
            });
        }
        let ledger = state
            .sequence_ledger
            .as_ref()
            .ok_or_else(|| invalid("job sequence ledger is missing"))?;
        if !lock(ledger)?.accept(&key, job.sequence)? {
            return Err(stale_submission(kind, &job));
        }
        for existing_id in &state.order {
            let existing = state
                .records
                .get(existing_id)
                .ok_or_else(|| invalid("job registry is inconsistent"))?;
            if existing_id.query_key != job.query_key
                || existing.repository != repository
                || existing.kind.is_mutation()
                || !(kind.is_mutation()
                    || (existing.kind == kind
                        && existing.lane == lane
                        && existing.result_type == result_type))
            {
                continue;
            }
            let superseded = matches!(lock(&existing.state)?.progress.phase, JobPhase::Queued);
            if superseded {
                request_cancellation(
                    existing,
                    JobCancellationReason::SupersededByNewerRequest,
                    RunningMutationPolicy::Leave,
                )?;
            }
        }
        for id in removable {
            state.order.retain(|ordered| ordered != &id);
            let removed =
                state.records.remove(&id).ok_or_else(|| invalid("job registry is inconsistent"))?;
            state.records.retain(|_, record| !Arc::ptr_eq(record, &removed));
        }
        let record = Arc::new(Record {
            repository: repository.clone(),
            kind,
            result_type,
            lane,
            interruption,
            notify: Notify::new(),
            result_notify: Notify::new(),
            submitted_at,
            epoch,
            result_bound: AtomicUsize::new(0),
            started: READ_STARTED.try_with(Arc::clone).ok(),
            state: Mutex::new(RecordState {
                admission: None,
                admission_queued: false,
                slot_acquisition: None,
                acquired_slots: Vec::new(),
                progress: if tombstoned.is_some() {
                    cancelled_progress(&job, JobCancellationReason::RequestedByUser)
                } else {
                    JobProgress {
                        job: job.clone(),
                        phase: JobPhase::Queued,
                        completed_units: 0,
                        total_units: None,
                    }
                },
                cancellation: tombstoned.map(|_| JobCancellationReason::RequestedByUser),
                publication_started: false,
                finished: tombstoned.is_some(),
                result: None,
                joiners: 0,
                subscribers: HashSet::from([job.clone()]),
                detached: HashSet::new(),
            }),
        });
        if let Some(index) = tombstoned {
            state.cancellation_tombstones.remove(index);
        }
        state.order.push_back(job.clone());
        state.records.insert(job, Arc::clone(&record));
        self.inner.submitted_jobs.fetch_add(1, Ordering::AcqRel);
        state.read_slots.retain(|_, slot| slot.strong_count() > 0);
        let read_class = match (lane, kind) {
            (JobLane::Interactive, GitOperationKind::Read | GitOperationKind::ExclusiveRead) => {
                Some(ReadClass::General)
            }
            (JobLane::Interactive, GitOperationKind::HeavyRead) => Some(ReadClass::Heavy),
            (JobLane::Interactive, GitOperationKind::Refresh) => Some(ReadClass::Refresh),
            (JobLane::Interactive, GitOperationKind::InitialGraph) => Some(ReadClass::InitialGraph),
            _ => None,
        };
        let read_slot = match (repository.as_ref(), read_class) {
            (Some(path), Some(class)) => {
                let key = (path.clone(), class);
                let slot = match state.read_slots.get(&key).and_then(Weak::upgrade) {
                    Some(slot) => slot,
                    None => {
                        let capacity = match class {
                            ReadClass::General => REPOSITORY_READ_CAPACITY,
                            ReadClass::Heavy | ReadClass::Refresh | ReadClass::InitialGraph => {
                                REPOSITORY_SERIAL_READ_CAPACITY
                            }
                        };
                        let slot = Arc::new(Semaphore::new(capacity));
                        state.read_slots.insert(key, Arc::downgrade(&slot));
                        slot
                    }
                };
                Some(slot)
            }
            _ => None,
        };
        let mutation_slot = if kind.is_mutation() {
            match repository.as_ref() {
                None => Some(Arc::clone(&self.inner.legacy_mutation)),
                Some(path) => {
                    state.mutation_slots.retain(|_, slot| slot.strong_count() > 0);
                    let slot = match state.mutation_slots.get(path).and_then(Weak::upgrade) {
                        Some(slot) => slot,
                        None => {
                            let slot = Arc::new(Semaphore::new(MUTATION_REPOSITORY_CAPACITY));
                            state.mutation_slots.insert(path.clone(), Arc::downgrade(&slot));
                            slot
                        }
                    };
                    Some(slot)
                }
            }
        } else {
            None
        };
        let repository_slot = if kind.takes_repository_slot() {
            match repository {
                None => None,
                Some(path) => {
                    state.repository_slots.retain(|_, slot| slot.strong_count() > 0);
                    let slot = match state.repository_slots.get(&path).and_then(Weak::upgrade) {
                        Some(slot) => slot,
                        None => {
                            let slot = Arc::new(Semaphore::new(MUTATION_REPOSITORY_CAPACITY));
                            state.repository_slots.insert(path, Arc::downgrade(&slot));
                            slot
                        }
                    };
                    Some(slot)
                }
            }
        } else if lane == JobLane::Background && kind != GitOperationKind::DiffFiles {
            match repository {
                None => None,
                Some(path) => {
                    state.background_repository_slots.retain(|_, slot| slot.strong_count() > 0);
                    let slot = match state
                        .background_repository_slots
                        .get(&path)
                        .and_then(Weak::upgrade)
                    {
                        Some(slot) => slot,
                        None => {
                            let slot = Arc::new(Semaphore::new(self.inner.background_capacity));
                            state.background_repository_slots.insert(path, Arc::downgrade(&slot));
                            slot
                        }
                    };
                    Some(slot)
                }
            }
        } else {
            None
        };
        Ok(RegisteredJob { record, joined: false, mutation_slot, repository_slot, read_slot })
    }
}

fn sequence_key(repository: Option<&Path>, query_key: &str) -> String {
    match repository {
        Some(path) => format!(
            "{REPOSITORY_SEQUENCE_SCOPE}:{:x}:{query_key}",
            Sha256::digest(path.as_os_str().as_encoded_bytes())
        ),
        None => format!("{GLOBAL_SEQUENCE_SCOPE}:{query_key}"),
    }
}

fn stale_submission(kind: GitOperationKind, job: &JobId) -> Error {
    if kind.is_mutation() {
        invalid(STALE_MUTATION_SEQUENCE)
    } else {
        cancelled_error(job, JobCancellationReason::SupersededByNewerRequest)
    }
}

fn prune_waiters(waiters: &mut VecDeque<Arc<Record>>) -> Result<(), Error> {
    let mut retained = VecDeque::new();
    while let Some(record) = waiters.pop_front() {
        if matches!(lock(&record.state)?.progress.phase, JobPhase::Queued) {
            retained.push_back(record);
        }
    }
    *waiters = retained;
    Ok(())
}

struct MutationCompletion {
    inner: Arc<Inner>,
    active: bool,
}
impl Drop for MutationCompletion {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        match self.inner.active_mutations.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |count| count.checked_sub(1),
        ) {
            Ok(1) => self.inner.mutations_drained.notify_waiters(),
            Ok(_) => {}
            Err(_) => eprintln!("Git mutation completion count is inconsistent"),
        }
    }
}

struct AsyncReadGuard(Arc<Record>, Arc<Inner>);

impl Drop for AsyncReadGuard {
    fn drop(&mut self) {
        if let Err(error) = request_cancellation(
            &self.0,
            JobCancellationReason::RequestedByUser,
            RunningMutationPolicy::Leave,
        ) {
            eprintln!("{error}");
            return;
        }
        self.1.admission_changed.notify_waiters();
        let context = JobContext { record: Arc::clone(&self.0) };
        if let Err(error) = context.checkpoint()
            && !matches!(error, Error::JobCancelled { .. })
        {
            eprintln!("{error}");
        }
        match self.0.state.lock() {
            Ok(mut state) => {
                state.finished = true;
                self.0.result_notify.notify_waiters();
            }
            Err(error) => eprintln!("{error}"),
        }
        if let Err(error) = prune_terminal_waiters(&self.1, &self.0) {
            eprintln!("{error}");
        }
    }
}

struct QueuedGuard {
    record: Arc<Record>,
    inner: Arc<Inner>,
    started: bool,
}

struct RunningGuard(Arc<Record>, Arc<Inner>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if let Err(error) = request_cancellation(
            &self.0,
            JobCancellationReason::RequestedByUser,
            RunningMutationPolicy::Leave,
        ) {
            eprintln!("{error}");
        }
        self.1.admission_changed.notify_waiters();
    }
}

impl Drop for QueuedGuard {
    fn drop(&mut self) {
        if self.started {
            return;
        }
        match self.record.state.lock() {
            Ok(mut state) => {
                release_queue_resources(&mut state);
                if matches!(state.progress.phase, JobPhase::Queued) {
                    let reason = match state.cancellation {
                        Some(reason) => reason,
                        None => JobCancellationReason::RequestedByUser,
                    };
                    state.cancellation = Some(reason);
                    state.progress.phase = JobPhase::Cancelled {
                        reason,
                        point: JobCancellationPoint::BeforeExecution,
                    };
                }
                state.finished = true;
            }
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                state.slot_acquisition.take();
                state.acquired_slots.clear();
                state.admission.take();
                state.progress.phase =
                    JobPhase::Failed { detail: "job state lock poisoned".to_string(), code: None };
                state.finished = true;
            }
        }
        self.record.result_notify.notify_waiters();
        self.inner.admission_changed.notify_waiters();
        if let Err(error) = prune_terminal_waiters(&self.inner, &self.record) {
            eprintln!("{error}");
        }
    }
}

async fn acquire_admission(inner: &Inner, record: &Arc<Record>) -> Result<(), Error> {
    loop {
        let notified = inner.admission_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if try_admit(inner, record)? {
            return Ok(());
        }
        notified.await;
    }
}

fn try_admit(inner: &Inner, record: &Arc<Record>) -> Result<bool, Error> {
    let mut registry = lock(&inner.state)?;
    prune_waiters(&mut registry.interactive_waiters)?;
    prune_waiters(&mut registry.background_waiters)?;
    prune_waiters(&mut registry.diff_files_waiters)?;
    prune_waiters(&mut registry.indexed_read_waiters)?;
    if registry.background_waiters.is_empty() {
        registry.consecutive_interactive_admissions = 0;
    }
    let mut state = lock(&record.state)?;
    if let Some(reason) = state.cancellation {
        return Err(cancelled_error(&state.progress.job, reason));
    }
    if registry.closed {
        return Err(ipc(CLOSED));
    }
    if !state.admission_queued {
        match (record.lane, record.kind) {
            (_, GitOperationKind::DiffFiles) => {
                registry.diff_files_waiters.push_back(Arc::clone(record));
            }
            (_, GitOperationKind::IndexedRead) => {
                registry.indexed_read_waiters.push_back(Arc::clone(record));
            }
            (JobLane::Interactive, _) => {
                registry.interactive_waiters.push_back(Arc::clone(record));
            }
            (JobLane::Background, _) => {
                registry.background_waiters.push_back(Arc::clone(record));
            }
        }
        state.admission_queued = true;
        inner.admission_changed.notify_waiters();
    }
    if matches!(record.kind, GitOperationKind::DiffFiles | GitOperationKind::IndexedRead) {
        let (waiters, admission) = if record.kind == GitOperationKind::DiffFiles {
            (&mut registry.diff_files_waiters, &inner.diff_files_admission)
        } else {
            (&mut registry.indexed_read_waiters, &inner.indexed_read_admission)
        };
        if !waiters.front().is_some_and(|waiting| Arc::ptr_eq(waiting, record)) {
            return Ok(false);
        }
        let permit = match Arc::clone(admission).try_acquire_owned() {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => return Ok(false),
            Err(tokio::sync::TryAcquireError::Closed) => return Err(ipc(CLOSED)),
        };
        waiters.pop_front().ok_or_else(|| invalid("admission queue is inconsistent"))?;
        state.admission_queued = false;
        state.admission = Some(AdmissionLease {
            shared: None,
            dedicated: Some(permit),
            changed: Arc::clone(&inner.admission_changed),
        });
        inner.admission_changed.notify_waiters();
        return Ok(true);
    }
    let first = match record.lane {
        JobLane::Interactive => registry.interactive_waiters.front(),
        JobLane::Background => registry.background_waiters.front(),
    }
    .is_some_and(|waiting| Arc::ptr_eq(waiting, record));
    if first {
        let background = if record.lane == JobLane::Background {
            match Arc::clone(&inner.background_admission).try_acquire_owned() {
                Ok(permit) => Some(permit),
                Err(tokio::sync::TryAcquireError::NoPermits) => None,
                Err(tokio::sync::TryAcquireError::Closed) => return Err(ipc(CLOSED)),
            }
        } else {
            None
        };
        let interactive_waiting = !registry.interactive_waiters.is_empty();
        let background_ready = !registry.background_waiters.is_empty()
            && (background.is_some() || inner.background_admission.available_permits() > 0);
        let background_turn = interactive_waiting
            && background_ready
            && registry.consecutive_interactive_admissions >= BACKGROUND_STARVATION_LIMIT;
        if (record.lane == JobLane::Interactive && !background_turn)
            || (record.lane == JobLane::Background
                && background.is_some()
                && (!interactive_waiting || background_turn))
        {
            let shared = if record.lane == JobLane::Interactive {
                match Arc::clone(&inner.admission).try_acquire_owned() {
                    Ok(permit) => Some(permit),
                    Err(tokio::sync::TryAcquireError::NoPermits) => None,
                    Err(tokio::sync::TryAcquireError::Closed) => return Err(ipc(CLOSED)),
                }
            } else {
                None
            };
            if shared.is_some() || background.is_some() {
                let waiters = match record.lane {
                    JobLane::Interactive => &mut registry.interactive_waiters,
                    JobLane::Background => &mut registry.background_waiters,
                };
                waiters.pop_front().ok_or_else(|| invalid("admission queue is inconsistent"))?;
                state.admission_queued = false;
                state.admission = Some(AdmissionLease {
                    shared,
                    dedicated: background,
                    changed: Arc::clone(&inner.admission_changed),
                });
                if record.lane == JobLane::Interactive {
                    registry.consecutive_interactive_admissions += usize::from(background_ready);
                } else {
                    registry.consecutive_interactive_admissions = 0;
                }
                inner.admission_changed.notify_waiters();
                return Ok(true);
            }
        }
    }
    Ok(false)
}

async fn acquire(slot: Arc<Semaphore>, record: &Record) -> Result<(), Error> {
    {
        let mut state = lock(&record.state)?;
        if let Some(reason) = state.cancellation {
            return Err(cancelled_error(&state.progress.job, reason));
        }
        state.slot_acquisition = Some(Box::pin(slot.acquire_owned()));
    }
    tokio::select! {
        permit = poll_fn(|context| {
            let mut state = match lock(&record.state) {
                Ok(state) => state,
                Err(error) => return std::task::Poll::Ready(Err(error)),
            };
            if let Some(reason) = state.cancellation {
                return std::task::Poll::Ready(Err(cancelled_error(&state.progress.job, reason)));
            }
            let acquisition = match state.slot_acquisition.as_mut() {
                Some(acquisition) => acquisition,
                None => return std::task::Poll::Ready(Err(invalid("slot acquisition is missing"))),
            };
            let result = acquisition.as_mut().poll(context).map(|permit| {
                permit.map(|permit| state.acquired_slots.push(permit)).map_err(|_| ipc(CLOSED))
            });
            if result.is_ready() {
                state.slot_acquisition.take();
            }
            result
        }) => permit,
        _ = record.notify.notified() => {
            let state = lock(&record.state)?;
            let reason = state.cancellation.ok_or_else(|| invalid("job cancellation notification has no reason"))?;
            Err(cancelled_error(&state.progress.job, reason))
        }
    }
}

fn request_cancellation(
    record: &Record,
    reason: JobCancellationReason,
    policy: RunningMutationPolicy,
) -> Result<(), Error> {
    let mut state = lock(&record.state)?;
    if terminal(&state.progress.phase) {
        return Ok(());
    }
    if record.kind.is_mutation() && matches!(state.progress.phase, JobPhase::Running) {
        if matches!(policy, RunningMutationPolicy::Leave) {
            return Ok(());
        }
        if record.kind == GitOperationKind::Mutation {
            match record.interruption {
                MutationInterruption::Unsupported => {
                    return Err(invalid(RUNNING_MUTATION_NOT_INTERRUPTIBLE));
                }
                MutationInterruption::ResumableAtSafePoint => {
                    if state.publication_started {
                        return Err(invalid(RUNNING_MUTATION_NOT_INTERRUPTIBLE));
                    }
                }
            }
        }
    }
    if state.cancellation.is_none() {
        state.cancellation = Some(reason);
    }
    if matches!(state.progress.phase, JobPhase::Running) && !record.kind.is_mutation() {
        state.progress.phase =
            JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint };
    }
    if matches!(state.progress.phase, JobPhase::Queued) {
        release_queue_resources(&mut state);
        let reason = state.cancellation.ok_or_else(|| invalid("cancellation reason is missing"))?;
        state.progress.phase =
            JobPhase::Cancelled { reason, point: JobCancellationPoint::BeforeExecution };
        state.finished = true;
    }
    record.notify.notify_one();
    if state.finished {
        record.result_notify.notify_waiters();
    }
    Ok(())
}

fn finish<T: Clone + Send + 'static>(
    inner: &Inner,
    record: &Record,
    result: &Result<T, Error>,
) -> Result<(), Error> {
    let mut state = lock(&record.state)?;
    if state.joiners > 0 {
        state.result = Some(Box::new(result.clone()));
    }
    if !matches!(state.progress.phase, JobPhase::Cancelled { .. }) {
        state.progress.phase = match result {
            Ok(_) => JobPhase::Succeeded,
            Err(error) => failed_phase(error),
        };
    }
    state.finished = true;
    record.result_notify.notify_waiters();
    drop(state);
    prune_terminal_waiters(inner, record)
}

fn queue_deadline_exceeded(query_key: &str) -> Error {
    Error::JobQueueDeadlineExceeded {
        query_key: query_key.to_owned(),
        seconds: READ_QUEUE_DEADLINE.as_secs(),
    }
}

fn failed_phase(error: &Error) -> JobPhase {
    JobPhase::Failed {
        detail: error.to_string().chars().take(ERROR_BYTES / 4).collect(),
        code: Some(error.code().to_string()),
    }
}

fn release_queue_resources(state: &mut RecordState) {
    state.slot_acquisition.take();
    state.acquired_slots.clear();
    state.admission.take();
}

fn fail_with(record: &Record, error: Error) -> Result<Error, Error> {
    let mut state = lock(&record.state)?;
    release_queue_resources(&mut state);
    if !terminal(&state.progress.phase) {
        state.progress.phase = failed_phase(&error);
    }
    Ok(error)
}

fn record_query_key(record: &Record) -> Result<String, Error> {
    Ok(lock(&record.state)?.progress.job.query_key.clone())
}

async fn bounded_queue<F>(record: &Record, queued: F) -> Result<(), Error>
where
    F: std::future::Future<Output = Result<(), Error>>,
{
    match tokio::time::timeout(READ_QUEUE_DEADLINE, queued).await {
        Ok(result) => result,
        Err(_) => Err(fail_with(record, queue_deadline_exceeded(&record_query_key(record)?))?),
    }
}

async fn bounded_run<T, Fut>(
    record: &Record,
    policy: ReadRunPolicy,
    running: Fut,
) -> Result<T, Error>
where
    Fut: std::future::Future<Output = Result<T, Error>>,
{
    let Some(deadline) = policy.deadline() else {
        return running.await;
    };
    match tokio::time::timeout(deadline, running).await {
        Ok(result) => result,
        Err(_) => Err(fail_with(
            record,
            Error::JobRunDeadlineExceeded {
                query_key: record_query_key(record)?,
                seconds: deadline.as_secs(),
            },
        )?),
    }
}

fn finish_if_pending<T: Clone + Send + 'static>(
    inner: &Inner,
    record: &Arc<Record>,
    result: &Result<T, Error>,
) {
    let pending = match lock(&record.state) {
        Ok(state) => state.result.is_none() && state.joiners > 0,
        Err(error) => {
            eprintln!("{error}");
            return;
        }
    };
    if pending && let Err(error) = finish(inner, record, result) {
        eprintln!("{error}");
    }
}

struct ExecutionSlots {
    mutation: Option<Arc<Semaphore>>,
    repository: Option<Arc<Semaphore>>,
    read: Option<Arc<Semaphore>>,
}

struct RegisteredExecution {
    kind: GitOperationKind,
    lane: JobLane,
    submitted_job: JobId,
    slots: ExecutionSlots,
}

async fn join_result<T: Clone + Send + 'static>(
    record: &Arc<Record>,
    job: &JobId,
    inner: &Arc<Inner>,
) -> Result<T, Error> {
    let _joiner =
        JoinGuard { record: Arc::clone(record), job: job.clone(), inner: Arc::clone(inner) };
    loop {
        let notified = record.result_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        {
            let state = lock(&record.state)?;
            if state.detached.contains(job) {
                return Err(cancelled_error(job, JobCancellationReason::RequestedByUser));
            }
            if let Some(result) = &state.result {
                return result
                    .downcast_ref::<Result<T, Error>>()
                    .ok_or_else(|| invalid("running job result type does not match query key"))?
                    .clone();
            }
            if state.finished {
                if let Some(reason) = state.cancellation {
                    return Err(cancelled_error(&state.progress.job, reason));
                }
                return Err(invalid("running job finished without a result"));
            }
        }
        notified.await;
    }
}

struct JoinGuard {
    record: Arc<Record>,
    job: JobId,
    inner: Arc<Inner>,
}

impl Drop for JoinGuard {
    fn drop(&mut self) {
        match lock(&self.record.state) {
            Ok(mut state) => {
                state.joiners -= 1;
                if state.subscribers.remove(&self.job) && !state.finished {
                    state.detached.insert(self.job.clone());
                }
                if state.joiners == 0 {
                    state.result = None;
                }
                let cancel = state.joiners == 0 && state.subscribers.is_empty() && !state.finished;
                drop(state);
                if cancel {
                    if let Err(error) = request_cancellation(
                        &self.record,
                        JobCancellationReason::RequestedByUser,
                        RunningMutationPolicy::Leave,
                    ) {
                        eprintln!("{error}");
                    }
                    self.inner.admission_changed.notify_waiters();
                }
            }
            Err(error) => eprintln!("{error}"),
        }
    }
}

fn prune_terminal_waiters(inner: &Inner, record: &Record) -> Result<(), Error> {
    let mut registry = lock(&inner.state)?;
    let state = lock(&record.state)?;
    if !terminal(&state.progress.phase) {
        return Ok(());
    }
    drop(state);
    prune_waiters(&mut registry.interactive_waiters)?;
    prune_waiters(&mut registry.background_waiters)?;
    prune_waiters(&mut registry.diff_files_waiters)?;
    prune_waiters(&mut registry.indexed_read_waiters)?;
    inner.admission_changed.notify_waiters();
    Ok(())
}

fn terminal(phase: &JobPhase) -> bool {
    matches!(phase, JobPhase::Succeeded | JobPhase::Failed { .. } | JobPhase::Cancelled { .. })
}
fn cancelled_progress(job: &JobId, reason: JobCancellationReason) -> JobProgress {
    cancelled_progress_at(job, reason, JobCancellationPoint::BeforeExecution)
}
pub(crate) fn cancelled_progress_at(
    job: &JobId,
    reason: JobCancellationReason,
    point: JobCancellationPoint,
) -> JobProgress {
    JobProgress {
        job: job.clone(),
        phase: JobPhase::Cancelled { reason, point },
        completed_units: 0,
        total_units: None,
    }
}
fn prune_cancellation_tombstones(tombstones: &mut VecDeque<CancellationTombstone>) {
    tombstones.retain(|entry| entry.created_at.elapsed() < CANCELLATION_TOMBSTONE_EXPIRY);
}
fn validate_job(job: &JobId) -> Result<(), Error> {
    if job.query_key.is_empty()
        || job.query_key.len() > QUERY_KEY_BYTES
        || job.query_key.chars().any(char::is_control)
    {
        return Err(invalid("job query key is invalid"));
    }
    if job.query_key == ANONYMOUS_QUERY {
        return Err(invalid("job query key is reserved"));
    }
    Ok(())
}

pub fn named_job(name: &str) -> Result<JobId, Error> {
    if name.is_empty() || name.len() > QUERY_KEY_BYTES / 2 || name.chars().any(char::is_control) {
        return Err(invalid("job name is invalid"));
    }
    let job = JobId { query_key: format!("gitvane:{name}"), sequence: issue_job_sequence()? };
    validate_job(&job)?;
    Ok(job)
}

pub fn named_job_for_scope(name: &str, scope: &Path) -> Result<JobId, Error> {
    if scope.as_os_str().is_empty() {
        return Err(invalid("job scope is invalid"));
    }
    let mut job = named_job(name)?;
    let digest = Sha256::digest(scope.as_os_str().as_encoded_bytes());
    job.query_key = format!("{}:{digest:x}", job.query_key);
    validate_job(&job)?;
    Ok(job)
}

pub fn named_job_for_request<T: Serialize>(
    name: &str,
    scope: &Path,
    request: &T,
) -> Result<JobId, Error> {
    let encoded = serde_json::to_vec(request)
        .map_err(|error| invalid(&format!("job request identity is invalid: {error}")))?;
    let digest = Sha256::digest(encoded);
    named_job_for_scope(&format!("{name}:{digest:x}"), scope)
}

pub fn mutation_submission_job(mut job: JobId) -> Result<JobId, Error> {
    validate_job(&job)?;
    job.query_key = format!("{}:{}", job.query_key, job.sequence);
    validate_job(&job)?;
    Ok(job)
}

fn cancellation_reason_text(reason: JobCancellationReason) -> &'static str {
    match reason {
        JobCancellationReason::RequestedByUser => "requested by the user",
        JobCancellationReason::SupersededByNewerRequest => "superseded by a newer request",
        JobCancellationReason::SchedulerShutdown => "the scheduler shut down",
    }
}
fn cancelled_error(job: &JobId, reason: JobCancellationReason) -> Error {
    Error::JobCancelled {
        query_key: job.query_key.clone(),
        sequence: job.sequence,
        reason: cancellation_reason_text(reason).to_owned(),
        cause: reason.into(),
    }
}
fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, Error> {
    mutex.lock().map_err(|_| ipc("job state lock poisoned"))
}
fn invalid(detail: &str) -> Error {
    Error::Validation { reason: detail.to_string() }
}
fn ipc(detail: &str) -> Error {
    Error::Ipc { detail: detail.to_string() }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SlowJobEvent {
    event: &'static str,
    job: JobId,
    lane: JobLane,
    queued_ms: u128,
    open_ms: u128,
    compute_ms: u128,
    serialize_ms: u128,
    total_ms: u128,
}

fn report_slow_job(
    record: &Record,
    queued: Duration,
    open: Duration,
    compute: Duration,
    serialize: Duration,
) {
    let total = record.submitted_at.elapsed();
    if record.lane != JobLane::Interactive
        || !matches!(record.kind, GitOperationKind::Read | GitOperationKind::Refresh)
        || total <= INTERACTIVE_READ_BUDGET
    {
        return;
    }
    let job = match record.state.lock() {
        Ok(state) => state.progress.job.clone(),
        Err(_) => return,
    };
    let event = SlowJobEvent {
        event: "slowGitJob",
        job,
        lane: record.lane,
        queued_ms: queued.as_millis(),
        open_ms: open.as_millis(),
        compute_ms: compute.as_millis(),
        serialize_ms: serialize.as_millis(),
        total_ms: total.as_millis(),
    };
    if let Ok(encoded) = serde_json::to_string(&event) {
        tracing::warn!(target: "gitvane::jobs", telemetry = %encoded);
    }
}

const RESULT_OPERATION: &str = "git_command_result";
struct ResultBudget {
    written: usize,
    maximum: usize,
    exceeded: bool,
}
impl Write for ResultBudget {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.maximum - self.written {
            self.exceeded = true;
            return Err(io::Error::other("Git command result exceeds the payload budget"));
        }
        self.written += buffer.len();
        Ok(buffer.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn check_job_result(record: &Record, value: &impl Serialize, maximum: usize) -> Result<(), Error> {
    match record.result_bound.load(Ordering::Acquire) {
        declared if declared != 0 && declared <= maximum => Ok(()),
        _ => check_result(value, maximum),
    }
}
fn check_result(value: &impl Serialize, maximum: usize) -> Result<(), Error> {
    let mut budget = ResultBudget { written: 0, maximum, exceeded: false };
    serde_json::to_writer(&mut budget, value).map_err(|error| {
        if budget.exceeded {
            Error::OutputLimitExceeded { operation: RESULT_OPERATION, limit: maximum }
        } else {
            invalid(&format!("Git command result rejected: {error}"))
        }
    })
}
