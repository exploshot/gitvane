use std::collections::{HashMap, HashSet, VecDeque};
use std::future::{Future, poll_fn};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId, JobPhase, JobProgress,
};
use store::JobSequenceLedger;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitOperationKind {
    Read,
    IndexedRead,
    Refresh,
    HeavyRead,
    BackgroundRead,
    Mutation,
    TransportMutation,
    BackgroundTransportMutation,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum JobLane {
    Interactive,
    Background,
}

impl GitOperationKind {
    pub fn lane(self) -> JobLane {
        match self {
            Self::BackgroundRead | Self::BackgroundTransportMutation => JobLane::Background,
            _ => JobLane::Interactive,
        }
    }

    fn is_mutation(self) -> bool {
        matches!(self, Self::Mutation | Self::TransportMutation | Self::BackgroundTransportMutation)
    }

    fn is_transport(self) -> bool {
        matches!(self, Self::TransportMutation | Self::BackgroundTransportMutation)
    }
}

const INTERACTIVE_SLOT_FLOOR: usize = 4;
const INTERACTIVE_SLOT_CAP: usize = 32;
const BACKGROUND_SLOT_FLOOR: usize = 1;
const BACKGROUND_SLOT_CAP: usize = 8;
const BACKGROUND_SLOT_DIVISOR: usize = 4;
pub const INTERACTIVE_READ_BUDGET: std::time::Duration = std::time::Duration::from_millis(100);
const BACKGROUND_ADMISSION_CAPACITY: usize = 128;
const MUTATION_CAPACITY: usize = 4;
const MUTATION_REPOSITORY_CAPACITY: usize = 1;
const ADMISSION_CAPACITY: usize = 128;
const JOB_CAPACITY: usize = 512;
const INTERACTIVE_ADMISSION_RESERVE_DIVISOR: usize = 2;
const BACKGROUND_ADMISSION_RESERVE: usize = 1;
const SEQUENCE_MARKS_PER_RECORD: usize = 256;
const RESULT_BYTES: usize = 32 * 1024 * 1024;
const QUERY_KEY_BYTES: usize = 256;
const ERROR_BYTES: usize = 1024;
const ANONYMOUS_QUERY: &str = "gitvane:anonymous";
pub const RUNNING_MUTATION_NOT_INTERRUPTIBLE: &str =
    "a running Git mutation cannot be cancelled; wait for completion";
const CLOSED: &str = "Git command dispatcher is closed";
const FAILED_WORKER: &str = "Git command worker did not complete";
const RUNTIME_UNAVAILABLE: &str = "Git command requires an active Tokio runtime";
const JOB_SEQUENCE_EXHAUSTED: &str = "job sequence is exhausted";
static JOB_SEQUENCE: AtomicU32 = AtomicU32::new(0);

pub fn issue_job_sequence() -> Result<u32, Error> {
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
    Ordinary,
    Refresh,
    Heavy,
}

struct State {
    closed: bool,
    anonymous_sequence: u32,
    latest_sequences: HashSet<String>,
    sequence_order: VecDeque<String>,
    sequence_ledger: Option<JobSequenceLedger>,
    records: HashMap<JobId, Arc<Record>>,
    read_aliases: HashMap<JobId, (JobId, PathBuf)>,
    order: VecDeque<JobId>,
    interactive_waiters: VecDeque<Arc<Record>>,
    background_waiters: VecDeque<Arc<Record>>,
    repository_slots: HashMap<PathBuf, Weak<Semaphore>>,
    mutation_slots: HashMap<PathBuf, Weak<Semaphore>>,
    background_repository_slots: HashMap<PathBuf, Weak<Semaphore>>,
    read_slots: HashMap<(PathBuf, ReadClass), Weak<Semaphore>>,
}

struct Inner {
    state: Mutex<State>,
    active_mutations: AtomicUsize,
    submitted_jobs: AtomicUsize,
    mutations_drained: Notify,
    admission: Arc<Semaphore>,
    background_admission: Arc<Semaphore>,
    admission_changed: Arc<Notify>,
    reads: Arc<Semaphore>,
    interactive_capacity: usize,
    background_capacity: usize,
    refresh: Arc<Semaphore>,
    indexed: Arc<Semaphore>,
    heavy: Arc<Semaphore>,
    background: Arc<Semaphore>,
    mutations: Arc<Semaphore>,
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
    admission: Option<AdmissionLease>,
    progress: JobProgress,
    cancellation: Option<JobCancellationReason>,
    publication_started: bool,
}
struct Record {
    state: Mutex<RecordState>,
    repository: Option<PathBuf>,
    kind: GitOperationKind,
    lane: JobLane,
    interruption: MutationInterruption,
    notify: Notify,
    submitted_at: Instant,
}

struct AdmissionLease {
    shared: Option<OwnedSemaphorePermit>,
    background: Option<OwnedSemaphorePermit>,
    changed: Arc<Notify>,
}

impl Drop for AdmissionLease {
    fn drop(&mut self) {
        drop(self.shared.take());
        drop(self.background.take());
        self.changed.notify_waiters();
    }
}

struct RegisteredJob {
    record: Arc<Record>,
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
                mutations_drained: Notify::new(),
                admission: Arc::new(Semaphore::new(limits.admitted)),
                background_admission: Arc::new(Semaphore::new(BACKGROUND_ADMISSION_CAPACITY)),
                admission_changed: Arc::new(Notify::new()),
                reads: Arc::new(Semaphore::new(interactive)),
                interactive_capacity: interactive,
                background_capacity: background,
                refresh: Arc::new(Semaphore::new(interactive)),
                indexed: Arc::new(Semaphore::new(interactive)),
                heavy: Arc::new(Semaphore::new(interactive)),
                background: Arc::new(Semaphore::new(background)),
                mutations: Arc::new(Semaphore::new(MUTATION_CAPACITY)),
                legacy_mutation: Arc::new(Semaphore::new(MUTATION_REPOSITORY_CAPACITY)),
                state: Mutex::new(State {
                    closed: false,
                    anonymous_sequence: 0,
                    latest_sequences: HashSet::new(),
                    sequence_order: VecDeque::new(),
                    sequence_ledger: None,
                    records: HashMap::new(),
                    read_aliases: HashMap::new(),
                    order: VecDeque::new(),
                    interactive_waiters: VecDeque::new(),
                    background_waiters: VecDeque::new(),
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
        let pending_alias = {
            let state = lock(&self.inner.state)?;
            state
                .read_aliases
                .get(job)
                .is_some_and(|(primary, _)| !state.records.contains_key(primary))
        };
        if pending_alias {
            return Ok(JobProgress {
                job: job.clone(),
                phase: JobPhase::Queued,
                completed_units: 0,
                total_units: None,
            });
        }
        let record = self.record(job)?;
        let mut progress = lock(&record.state)?.progress.clone();
        progress.job = job.clone();
        Ok(progress)
    }

    pub fn poll_for_repository(
        &self,
        job: &JobId,
        repository: &Path,
    ) -> Result<JobProgress, Error> {
        let record = self.record_for_repository(job, repository)?;
        let mut progress = lock(&record.state)?.progress.clone();
        progress.job = job.clone();
        Ok(progress)
    }

    pub fn retained_sequence_count(&self) -> Result<usize, Error> {
        Ok(lock(&self.inner.state)?.latest_sequences.len())
    }

    pub fn submitted_job_count(&self) -> usize {
        self.inner.submitted_jobs.load(Ordering::Acquire)
    }

    pub fn registry_identity(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    pub fn interactive_read_capacity(&self) -> usize {
        self.inner.interactive_capacity
    }

    pub fn admitted_count(&self) -> usize {
        self.inner.limits.admitted - self.inner.admission.available_permits()
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_sequence_write(&self) -> Result<(), Error> {
        let mut state = lock(&self.inner.state)?;
        state
            .sequence_ledger
            .as_mut()
            .ok_or_else(|| invalid("job sequence ledger is missing"))?
            .fail_next_write();
        Ok(())
    }

    fn record(&self, job: &JobId) -> Result<Arc<Record>, Error> {
        validate_job(job)?;
        let state = lock(&self.inner.state)?;
        let primary = match state.read_aliases.get(job) {
            Some((primary, _)) => primary,
            None => job,
        };
        state.records.get(primary).cloned().ok_or_else(|| Error::JobNotFound {
            query_key: job.query_key.clone(),
            sequence: job.sequence,
        })
    }

    pub fn join_read_flight(
        &self,
        primary: &JobId,
        joined: JobId,
        repository: PathBuf,
    ) -> Result<(), Error> {
        validate_job(&joined)?;
        if joined.query_key == ANONYMOUS_QUERY {
            return Err(invalid("job query key is reserved"));
        }
        let mut state = lock(&self.inner.state)?;
        if state.closed {
            return Err(ipc(CLOSED));
        }
        if state.records.contains_key(&joined) || state.read_aliases.contains_key(&joined) {
            return Err(invalid("job identity has already been submitted"));
        }
        if let Some(record) = state.records.get(primary)
            && terminal(&lock(&record.state)?.progress.phase)
        {
            return Err(invalid("completed read flight cannot accept an alias"));
        }
        prune_waiters(&mut state.interactive_waiters)?;
        prune_waiters(&mut state.background_waiters)?;
        let pending_primaries = state
            .read_aliases
            .values()
            .filter_map(|(target, _)| (!state.records.contains_key(target)).then_some(target))
            .collect::<HashSet<_>>();
        let queued = state.interactive_waiters.len()
            + state.background_waiters.len()
            + state.read_aliases.len()
            + pending_primaries.len()
            + usize::from(
                !state.records.contains_key(primary) && !pending_primaries.contains(primary),
            );
        if queued >= self.inner.limits.records {
            return Err(Error::SchedulerSaturated {
                queued: queued as u32,
                capacity: self.inner.limits.records as u32,
            });
        }
        state.read_aliases.insert(joined, (primary.clone(), repository));
        Ok(())
    }

    pub fn discard_unregistered_read_aliases(&self, primary: &JobId) -> Result<(), Error> {
        let mut state = lock(&self.inner.state)?;
        if !state.records.contains_key(primary) {
            state.read_aliases.retain(|_, (target, _)| target != primary);
        }
        Ok(())
    }

    fn record_for_repository(&self, job: &JobId, repository: &Path) -> Result<Arc<Record>, Error> {
        let record = self.record(job)?;
        let alias_repository =
            lock(&self.inner.state)?.read_aliases.get(job).map(|(_, path)| path.clone());
        if alias_repository.as_deref().or(record.repository.as_deref()) != Some(repository) {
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
        let record = self.record(&request.job)?;
        request_cancellation(&record, request.reason, RunningMutationPolicy::Interrupt)?;
        self.inner.admission_changed.notify_waiters();
        let mut progress = lock(&record.state)?.progress.clone();
        progress.job = request.job.clone();
        remove_terminal_aliases(&self.inner, &record)?;
        Ok(progress)
    }

    pub fn cancel_for_repository(
        &self,
        request: &JobCancelRequest,
        repository: &Path,
    ) -> Result<JobProgress, Error> {
        if request.reason != JobCancellationReason::RequestedByUser {
            return Err(invalid("only user-requested cancellation may be submitted"));
        }
        let record = self.record_for_repository(&request.job, repository)?;
        request_cancellation(&record, request.reason, RunningMutationPolicy::Interrupt)?;
        self.inner.admission_changed.notify_waiters();
        let mut progress = lock(&record.state)?.progress.clone();
        progress.job = request.job.clone();
        remove_terminal_aliases(&self.inner, &record)?;
        Ok(progress)
    }

    pub fn supersede_reads(&self, job: &JobId) -> Result<(), Error> {
        validate_job(job)?;
        let mut state = lock(&self.inner.state)?;
        if state.closed {
            return Err(ipc(CLOSED));
        }
        for (id, record) in &state.records {
            if id.query_key == job.query_key
                && id.sequence < job.sequence
                && !record.kind.is_mutation()
            {
                request_cancellation(
                    record,
                    JobCancellationReason::SupersededByNewerRequest,
                    RunningMutationPolicy::Leave,
                )?;
            }
        }
        prune_terminal_aliases(&mut state)?;
        self.inner.admission_changed.notify_waiters();
        Ok(())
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
        for record in state.records.values() {
            request_cancellation(
                record,
                JobCancellationReason::SchedulerShutdown,
                RunningMutationPolicy::Leave,
            )?;
        }
        prune_terminal_aliases(&mut state)?;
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
        T: Serialize + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        let kind = if crate::review_precompute::background_lane_active() && !kind.is_mutation() {
            GitOperationKind::BackgroundRead
        } else {
            kind
        };
        self.submit(
            kind,
            kind.lane(),
            MutationInterruption::Unsupported,
            repository,
            job,
            Instant::now(),
            false,
            operation,
        )
        .await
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
        T: Serialize + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.run_read_in_lane_started(kind, lane, repository, job, Instant::now(), false, operation)
            .await
    }

    pub(crate) async fn run_read_in_lane_started<T, F>(
        &self,
        kind: GitOperationKind,
        lane: JobLane,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        submitted_at: Instant,
        internal: bool,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        if kind.is_mutation() {
            return Err(invalid("read submission cannot run a mutation"));
        }
        let lane = if crate::review_precompute::background_lane_active() {
            JobLane::Background
        } else {
            lane
        };
        self.submit(
            kind,
            lane,
            MutationInterruption::Unsupported,
            repository,
            job,
            submitted_at,
            internal,
            operation,
        )
        .await
    }

    pub async fn run_read_async<T, F, Fut>(&self, job: JobId, operation: F) -> Result<T, Error>
    where
        T: Serialize,
        F: FnOnce(JobContext) -> Fut,
        Fut: std::future::Future<Output = Result<T, Error>>,
    {
        let kind = if crate::review_precompute::background_lane_active() {
            GitOperationKind::BackgroundRead
        } else {
            GitOperationKind::Read
        };
        let RegisteredJob { record, .. } = self.register(
            kind,
            kind.lane(),
            MutationInterruption::Unsupported,
            None,
            Some(job),
            Instant::now(),
            false,
        )?;
        let _guard = AsyncReadGuard(Arc::clone(&record), Arc::clone(&self.inner));
        acquire_admission(&self.inner, &record).await?;
        let slot = if kind.lane() == JobLane::Background {
            &self.inner.background
        } else {
            &self.inner.reads
        };
        acquire(Arc::clone(slot), &record).await?;
        let context = JobContext { record: Arc::clone(&record) };
        let _permits = {
            let mut state = lock(&record.state)?;
            if let Some(reason) = state.cancellation {
                return Err(cancelled_error(&state.progress.job, reason));
            }
            state.progress.phase = JobPhase::Running;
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
            result = operation(context.clone()) => result.and_then(|value| {
                context.checkpoint()?;
                check_result(&value, self.inner.limits.result_bytes)?;
                Ok(value)
            }),
        };
        finish(&self.inner, &record, &result)?;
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
        T: Serialize + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.submit(
            GitOperationKind::Mutation,
            JobLane::Interactive,
            interruption,
            repository,
            job,
            Instant::now(),
            false,
            operation,
        )
        .await
    }

    async fn submit<T, F>(
        &self,
        kind: GitOperationKind,
        lane: JobLane,
        interruption: MutationInterruption,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        submitted_at: Instant,
        internal: bool,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| ipc(RUNTIME_UNAVAILABLE))?;
        let RegisteredJob { record, mutation_slot, repository_slot, read_slot } =
            self.register(kind, lane, interruption, repository, job, submitted_at, internal)?;
        let mut guard = QueuedGuard {
            record: Arc::clone(&record),
            inner: Arc::clone(&self.inner),
            started: false,
        };
        acquire_admission(&self.inner, &record).await?;
        if let Some(slot) = mutation_slot {
            acquire(slot, &record).await?;
        }
        if let Some(slot) = repository_slot {
            acquire(slot, &record).await?;
        }
        if let Some(slot) = read_slot {
            acquire(slot, &record).await?;
        }
        let slots = match (lane, kind) {
            (
                _,
                GitOperationKind::Mutation
                | GitOperationKind::TransportMutation
                | GitOperationKind::BackgroundTransportMutation,
            ) => &self.inner.mutations,
            (JobLane::Background, _) => &self.inner.background,
            (_, GitOperationKind::Read) => &self.inner.reads,
            (_, GitOperationKind::Refresh) => &self.inner.refresh,
            (_, GitOperationKind::IndexedRead) => &self.inner.indexed,
            (_, GitOperationKind::HeavyRead) => &self.inner.heavy,
            (_, GitOperationKind::BackgroundRead) => &self.inner.background,
        };
        acquire(Arc::clone(slots), &record).await?;
        let queued = record.submitted_at.elapsed();
        let permits = {
            let mut state = lock(&record.state)?;
            if let Some(reason) = state.cancellation {
                state.progress.phase =
                    JobPhase::Cancelled { reason, point: JobCancellationPoint::BeforeExecution };
                return Err(cancelled_error(&state.progress.job, reason));
            }
            if kind.is_mutation() {
                self.inner.active_mutations.fetch_add(1, Ordering::AcqRel);
            }
            state.progress.phase = JobPhase::Running;
            let admission =
                state.admission.take().ok_or_else(|| invalid("queued admission is missing"))?;
            (admission, std::mem::take(&mut state.acquired_slots))
        };
        let mutation =
            MutationCompletion { inner: Arc::clone(&self.inner), active: kind.is_mutation() };
        guard.started = true;
        let result_bytes = self.inner.limits.result_bytes;
        let inner = Arc::clone(&self.inner);
        runtime
            .spawn_blocking(move || {
                let _mutation = mutation;
                let _permits = permits;
                let context = JobContext { record: Arc::clone(&record) };
                git_engine::take_read_open_time();
                let compute_started = Instant::now();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    operation(context.clone())
                }))
                .map_err(|_| ipc(FAILED_WORKER))
                .and_then(|result| result);
                let open = git_engine::take_read_open_time();
                let compute = compute_started.elapsed().saturating_sub(open);
                let serialize_started = Instant::now();
                let result = result.and_then(|value| {
                    context.checkpoint()?;
                    check_result(&value, result_bytes)?;
                    Ok(value)
                });
                let serialize = serialize_started.elapsed();
                report_slow_job(&record, queued, open, compute, serialize);
                finish(&inner, &record, &result)?;
                result
            })
            .await
            .map_err(|_| ipc(FAILED_WORKER))?
    }

    fn register(
        &self,
        kind: GitOperationKind,
        lane: JobLane,
        interruption: MutationInterruption,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        submitted_at: Instant,
        internal: bool,
    ) -> Result<RegisteredJob, Error> {
        let mut state = lock(&self.inner.state)?;
        if state.closed {
            return Err(ipc(CLOSED));
        }
        let explicit = job.is_some() && !internal;
        let job = match job {
            Some(job) => {
                validate_job(&job)?;
                if job.query_key == ANONYMOUS_QUERY {
                    return Err(invalid("job query key is reserved"));
                }
                job
            }
            None => {
                state.anonymous_sequence = state
                    .anonymous_sequence
                    .checked_add(1)
                    .ok_or_else(|| invalid("anonymous job sequence exhausted"))?;
                JobId { query_key: ANONYMOUS_QUERY.to_string(), sequence: state.anonymous_sequence }
            }
        };
        if state.records.contains_key(&job) || state.read_aliases.contains_key(&job) {
            return Err(invalid("job identity has already been submitted"));
        }
        if explicit {
            let ledger = match state.sequence_ledger.as_ref() {
                Some(ledger) => ledger,
                None => {
                    state.sequence_ledger = Some(JobSequenceLedger::new()?);
                    state
                        .sequence_ledger
                        .as_ref()
                        .ok_or_else(|| invalid("job sequence ledger is missing"))?
                }
            };
            if ledger.get(&job.query_key)?.is_some_and(|sequence| sequence >= job.sequence) {
                return Err(invalid("job sequence must increase"));
            }
        }
        prune_waiters(&mut state.interactive_waiters)?;
        prune_waiters(&mut state.background_waiters)?;
        let waiters = match lane {
            JobLane::Interactive => &state.interactive_waiters,
            JobLane::Background => &state.background_waiters,
        };
        let mut superseded_waiter = false;
        if explicit {
            for old in waiters {
                let old_state = lock(&old.state)?;
                if old_state.progress.job.query_key == job.query_key
                    && old_state.progress.job.sequence < job.sequence
                {
                    superseded_waiter = true;
                    break;
                }
            }
        }
        let pending_primaries = state
            .read_aliases
            .values()
            .filter_map(|(target, _)| (!state.records.contains_key(target)).then_some(target))
            .collect::<HashSet<_>>();
        let queued = waiters.len() + state.read_aliases.len() + pending_primaries.len()
            - usize::from(pending_primaries.contains(&job));
        if queued >= self.inner.limits.records && !superseded_waiter {
            return Err(Error::SchedulerSaturated {
                queued: queued as u32,
                capacity: self.inner.limits.records as u32,
            });
        }
        let lane_records = state.records.values().filter(|record| record.lane == lane).count();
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
                if terminal(&old_state.progress.phase)
                    || (explicit
                        && id.query_key == job.query_key
                        && matches!(old_state.progress.phase, JobPhase::Queued))
                {
                    removable.push(id.clone());
                }
            }
        }
        if explicit {
            state
                .sequence_ledger
                .as_mut()
                .ok_or_else(|| invalid("job sequence ledger is missing"))?
                .put(&job.query_key, job.sequence)?;
            for (id, old) in &state.records {
                if id.query_key == job.query_key {
                    if !old.kind.is_mutation()
                        && !matches!(lock(&old.state)?.progress.phase, JobPhase::Queued)
                    {
                        continue;
                    }
                    request_cancellation(
                        old,
                        JobCancellationReason::SupersededByNewerRequest,
                        RunningMutationPolicy::Leave,
                    )?;
                }
            }
            prune_terminal_aliases(&mut state)?;
            prune_waiters(&mut state.interactive_waiters)?;
            prune_waiters(&mut state.background_waiters)?;
        }
        for id in removable {
            state.order.retain(|ordered| ordered != &id);
            state.records.remove(&id).ok_or_else(|| invalid("job registry is inconsistent"))?;
            state.read_aliases.retain(|_, (primary, _)| primary != &id);
        }
        if explicit
            && !state.latest_sequences.contains(&job.query_key)
            && state.sequence_order.len() >= self.inner.limits.records * SEQUENCE_MARKS_PER_RECORD
        {
            evict_sequence_mark(&mut state)?;
        }
        let record = Arc::new(Record {
            repository: repository.clone(),
            kind,
            lane,
            interruption,
            notify: Notify::new(),
            submitted_at,
            state: Mutex::new(RecordState {
                admission: None,
                slot_acquisition: None,
                acquired_slots: Vec::new(),
                progress: JobProgress {
                    job: job.clone(),
                    phase: JobPhase::Queued,
                    completed_units: 0,
                    total_units: None,
                },
                cancellation: None,
                publication_started: false,
            }),
        });
        state.order.push_back(job.clone());
        if explicit && state.latest_sequences.insert(job.query_key.clone()) {
            state.sequence_order.push_back(job.query_key.clone());
        }
        state.records.insert(job, Arc::clone(&record));
        self.inner.submitted_jobs.fetch_add(1, Ordering::AcqRel);
        match lane {
            JobLane::Interactive => state.interactive_waiters.push_back(Arc::clone(&record)),
            JobLane::Background => state.background_waiters.push_back(Arc::clone(&record)),
        }
        self.inner.admission_changed.notify_waiters();
        state.read_slots.retain(|_, slot| slot.strong_count() > 0);
        let read_class = match (lane, kind) {
            (JobLane::Interactive, GitOperationKind::Read) => Some(ReadClass::Ordinary),
            (JobLane::Interactive, GitOperationKind::Refresh) => Some(ReadClass::Refresh),
            (JobLane::Interactive, GitOperationKind::HeavyRead) => Some(ReadClass::Heavy),
            _ => None,
        };
        let read_slot = match (repository.as_ref(), read_class) {
            (Some(path), Some(class)) => {
                let key = (path.clone(), class);
                let slot = match state.read_slots.get(&key).and_then(Weak::upgrade) {
                    Some(slot) => slot,
                    None => {
                        let slot = Arc::new(Semaphore::new(self.inner.interactive_capacity));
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
        let repository_slot = if lane == JobLane::Background && !kind.is_mutation() {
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
        } else if matches!(kind, GitOperationKind::Mutation | GitOperationKind::TransportMutation) {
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
        } else {
            None
        };
        Ok(RegisteredJob { record, mutation_slot, repository_slot, read_slot })
    }
}

fn evict_sequence_mark(state: &mut State) -> Result<(), Error> {
    let candidates = state.sequence_order.len();
    for _ in 0..candidates {
        let key = state
            .sequence_order
            .pop_front()
            .ok_or_else(|| invalid("job sequence order is inconsistent"))?;
        if state.records.keys().any(|id| id.query_key == key) {
            state.sequence_order.push_back(key);
            continue;
        }
        if !state.latest_sequences.remove(&key) {
            return Err(invalid("job sequence mark is missing"));
        }
        return Ok(());
    }
    Err(invalid("job sequence registry has no evictable mark"))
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

fn prune_terminal_aliases(state: &mut State) -> Result<(), Error> {
    let terminal_ids = state
        .records
        .iter()
        .filter_map(|(id, record)| match lock(&record.state) {
            Ok(record_state) if terminal(&record_state.progress.phase) => Some(Ok(id.clone())),
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect::<Result<HashSet<_>, _>>()?;
    state.read_aliases.retain(|_, (primary, _)| !terminal_ids.contains(primary));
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
        if let Err(error) = remove_terminal_aliases(&self.1, &self.0) {
            eprintln!("{error}");
        }
    }
}

struct QueuedGuard {
    record: Arc<Record>,
    inner: Arc<Inner>,
    started: bool,
}
impl Drop for QueuedGuard {
    fn drop(&mut self) {
        if self.started {
            return;
        }
        match self.record.state.lock() {
            Ok(mut state) => {
                state.slot_acquisition.take();
                state.acquired_slots.clear();
                state.admission.take();
                if matches!(state.progress.phase, JobPhase::Queued) {
                    let reason = match state.cancellation {
                        Some(reason) => reason,
                        None => JobCancellationReason::RequestedByUser,
                    };
                    state.progress.phase = JobPhase::Cancelled {
                        reason,
                        point: JobCancellationPoint::BeforeExecution,
                    };
                }
            }
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                state.slot_acquisition.take();
                state.acquired_slots.clear();
                state.admission.take();
                state.progress.phase =
                    JobPhase::Failed { detail: "job state lock poisoned".to_string() };
            }
        }
        self.inner.admission_changed.notify_waiters();
        if let Err(error) = remove_terminal_aliases(&self.inner, &self.record) {
            eprintln!("{error}");
        }
    }
}

async fn acquire_admission(inner: &Inner, record: &Record) -> Result<(), Error> {
    loop {
        let notified = inner.admission_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let mut registry = lock(&inner.state)?;
        prune_waiters(&mut registry.interactive_waiters)?;
        prune_waiters(&mut registry.background_waiters)?;
        let mut state = lock(&record.state)?;
        if let Some(reason) = state.cancellation {
            return Err(cancelled_error(&state.progress.job, reason));
        }
        if registry.closed {
            return Err(ipc(CLOSED));
        }
        let first = match record.lane {
            JobLane::Interactive => registry.interactive_waiters.front(),
            JobLane::Background => registry.background_waiters.front(),
        }
        .is_some_and(|waiting| std::ptr::eq(Arc::as_ptr(waiting), record));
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
            let available = inner.admission.available_permits();
            let interactive_reserved = (inner.limits.admitted
                / INTERACTIVE_ADMISSION_RESERVE_DIVISOR)
                .min(inner.limits.admitted.saturating_sub(BACKGROUND_ADMISSION_RESERVE));
            let background_admitted =
                BACKGROUND_ADMISSION_CAPACITY - inner.background_admission.available_permits();
            if (record.lane == JobLane::Interactive
                && (registry.background_waiters.is_empty()
                    || background_admitted > 0
                    || available > BACKGROUND_ADMISSION_RESERVE))
                || (background.is_some()
                    && background_admitted <= inner.limits.admitted - interactive_reserved)
            {
                let shared = match Arc::clone(&inner.admission).try_acquire_owned() {
                    Ok(permit) => Some(permit),
                    Err(tokio::sync::TryAcquireError::NoPermits) => None,
                    Err(tokio::sync::TryAcquireError::Closed) => return Err(ipc(CLOSED)),
                };
                if let Some(shared) = shared {
                    let waiters = match record.lane {
                        JobLane::Interactive => &mut registry.interactive_waiters,
                        JobLane::Background => &mut registry.background_waiters,
                    };
                    waiters
                        .pop_front()
                        .ok_or_else(|| invalid("admission queue is inconsistent"))?;
                    state.admission = Some(AdmissionLease {
                        shared: Some(shared),
                        background,
                        changed: Arc::clone(&inner.admission_changed),
                    });
                    inner.admission_changed.notify_waiters();
                    return Ok(());
                }
            }
        }
        drop(state);
        drop(registry);
        notified.await;
    }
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
    if record.kind == GitOperationKind::Mutation
        && matches!(state.progress.phase, JobPhase::Running)
    {
        match (policy, record.interruption) {
            (RunningMutationPolicy::Leave, _) => return Ok(()),
            (RunningMutationPolicy::Interrupt, MutationInterruption::Unsupported) => {
                return Err(invalid(RUNNING_MUTATION_NOT_INTERRUPTIBLE));
            }
            (RunningMutationPolicy::Interrupt, MutationInterruption::ResumableAtSafePoint) => {
                if state.publication_started {
                    return Err(invalid(RUNNING_MUTATION_NOT_INTERRUPTIBLE));
                }
            }
        }
    }
    if state.cancellation.is_none() {
        state.cancellation = Some(reason);
    }
    if matches!(state.progress.phase, JobPhase::Queued) {
        state.slot_acquisition.take();
        state.acquired_slots.clear();
        state.admission.take();
        let reason = state.cancellation.ok_or_else(|| invalid("cancellation reason is missing"))?;
        state.progress.phase =
            JobPhase::Cancelled { reason, point: JobCancellationPoint::BeforeExecution };
    }
    record.notify.notify_one();
    Ok(())
}

fn finish<T>(inner: &Inner, record: &Record, result: &Result<T, Error>) -> Result<(), Error> {
    let mut state = lock(&record.state)?;
    if !matches!(state.progress.phase, JobPhase::Cancelled { .. }) {
        state.progress.phase = match result {
            Ok(_) => JobPhase::Succeeded,
            Err(error) => JobPhase::Failed {
                detail: error.to_string().chars().take(ERROR_BYTES / 4).collect(),
            },
        };
    }
    drop(state);
    remove_terminal_aliases(inner, record)
}

fn remove_terminal_aliases(inner: &Inner, record: &Record) -> Result<(), Error> {
    let mut registry = lock(&inner.state)?;
    let state = lock(&record.state)?;
    if !terminal(&state.progress.phase) {
        return Ok(());
    }
    let job = &state.progress.job;
    registry.read_aliases.retain(|_, (primary, _)| primary != job);
    drop(state);
    prune_waiters(&mut registry.interactive_waiters)?;
    prune_waiters(&mut registry.background_waiters)?;
    inner.admission_changed.notify_waiters();
    Ok(())
}

fn terminal(phase: &JobPhase) -> bool {
    matches!(phase, JobPhase::Succeeded | JobPhase::Failed { .. } | JobPhase::Cancelled { .. })
}
fn validate_job(job: &JobId) -> Result<(), Error> {
    if job.query_key.is_empty()
        || job.query_key.len() > QUERY_KEY_BYTES
        || job.query_key.chars().any(char::is_control)
    {
        return Err(invalid("job query key is invalid"));
    }
    Ok(())
}
fn cancelled_error(job: &JobId, reason: JobCancellationReason) -> Error {
    Error::JobCancelled {
        query_key: job.query_key.clone(),
        sequence: job.sequence,
        reason: format!("{reason:?}"),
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
        eprintln!("{encoded}");
    }
}

struct ResultBudget {
    written: usize,
    maximum: usize,
}
impl Write for ResultBudget {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.maximum - self.written {
            return Err(io::Error::other("Git command result exceeds the payload budget"));
        }
        self.written += buffer.len();
        Ok(buffer.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn check_result(value: &impl Serialize, maximum: usize) -> Result<(), Error> {
    serde_json::to_writer(ResultBudget { written: 0, maximum }, value)
        .map_err(|error| invalid(&format!("Git command result rejected: {error}")))
}
