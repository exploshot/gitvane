use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, TryLockError, Weak,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use crate::message_insights::{MessageInsightsSample, SAMPLE_LIMIT, sample};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use shared_errors::{Error, HistoryIndexRetry, Result};
use shared_types::repository_insights::{
    ActivityCommit, ActivityQuery, ActivityUnavailableReason, GRAPH_HEAT_RANGE_LIMIT,
    RepositoryActivity,
};
use shared_types::{
    CommitIndexStatus, CommitNode, CommitRange, GraphDateMap, GraphDateSelection, GraphHeatMetric,
    GraphHeatPoint, GraphHeatRange, GraphPageRef, GraphSeedFilter, HistoryIndexStatus,
};

const UNKNOWN_TOTAL: u64 = u64::MAX;
const STARTUP_TARGET: &str = "gitvane::startup";
const WORKER_STARTED_EVENT: &str = "history_worker_started";
const FIRST_BATCH_EVENT: &str = "history_first_batch_emitted";
const FIRST_BATCH_STEPS_EVENT: &str = "history_first_batch_steps";
const SETUP_STEP_EVENT: &str = "history_setup_step";
const SNAPSHOT_CAPTURED_EVENT: &str = "history_snapshot_captured";
const STEP_PREVIOUS: &str = "previous_status";
const STEP_OVERLAY: &str = "overlay_reuse";
const STEP_BEGIN_INDEX: &str = "begin_index";
const STEP_BEGIN_ACTIVITY: &str = "begin_activity";
const STREAM_STARTING_EVENT: &str = "history_stream_starting";
const POPULATION_READY_EVENT: &str = "history_population_ready";
const MILLIS_PER_SECOND: f64 = 1000.0;
const MAX_INDEXERS: usize = 1;
const HISTORY_ADMISSION_DEADLINE: Duration = Duration::from_secs(30);
const HISTORY_REFERENCE_RETRY_DELAY: Duration = Duration::from_millis(250);
const HISTORY_CANCEL_CHECK_INTERVAL: Duration = Duration::from_millis(25);
const PIN_COVERAGE_POLL: Duration = Duration::from_millis(25);
const MAX_ENTRIES: usize = 16;
const MAX_PIN_LAYOUT_WORKERS: usize = 16;
const PIN_LAYOUT_WORKER_CAPACITY: &str = "pinned layout worker capacity reached";
const BATCH_SIZE: usize = 256;
const LINE_BATCH_SIZE: u32 = 1_024;
const GRANT_CHECK_INTERVAL: usize = 1_024;
const HISTORY_WORKER_PANICKED: &str = "history worker panicked";
const PIN_WORKER_PANICKED: &str = "pinned layout worker panicked";
const FAILURE_SEPARATOR: &str = "; ";
const OWNER_BYTES: usize = 512;
const LOCAL_OWNER: &str = "gitvane:in-process";
const OWNER_INVALID: &str = "history index owner is invalid";
const OWNER_SCOPE_SEPARATOR: char = ':';
const MAX_RETIREMENT_FAILURES: usize = 256;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexProgress {
    pub repo_path: String,
    pub snapshot: String,
    pub indexed_count: u64,
    pub is_complete: bool,
    pub total_count: Option<u64>,
    pub activity_indexed_count: u64,
    pub line_indexed_count: u64,
    pub activity_complete: bool,
    pub activity_cancelled: bool,
    pub activity_failure: Option<String>,
    pub activity_failure_code: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct HistoryOwner(Arc<str>);
impl HistoryOwner {
    pub fn new(key: String) -> Result<Self> {
        if key.is_empty() || key.len() > OWNER_BYTES || key.chars().any(char::is_control) {
            return Err(invalid(OWNER_INVALID));
        }
        Ok(Self(Arc::from(key.as_str())))
    }
    pub fn in_process() -> Self {
        Self(Arc::from(LOCAL_OWNER))
    }
    pub fn key(&self) -> &str {
        &self.0
    }
}

fn owner_in_scope(owner: &str, scope: &str) -> bool {
    owner == scope
        || (scope.ends_with(OWNER_SCOPE_SEPARATOR) && owner.starts_with(scope))
        || owner.strip_prefix(scope).is_some_and(|suffix| suffix.starts_with(OWNER_SCOPE_SEPARATOR))
}

#[derive(Clone)]
pub struct HistoryAdmission {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    owner: HistoryOwner,
}
impl HistoryAdmission {
    pub fn new(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        owner: HistoryOwner,
    ) -> Result<Self> {
        scope.validate_repository_admission(&admission)?;
        Ok(Self { scope, admission, owner })
    }
    pub(crate) fn already_validated(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        owner: HistoryOwner,
    ) -> Self {
        Self { scope, admission, owner }
    }
    pub fn repository_key(&self) -> &std::path::Path {
        self.admission.canonical()
    }
    pub fn checkpoint(&self) -> Result<()> {
        self.scope.validate_repository_admission(&self.admission)
    }
}
fn drive_history_operation<F>(runtime: &tokio::runtime::Handle, operation: F) -> Option<Result<()>>
where
    F: std::future::Future<Output = Result<()>> + Send + 'static,
{
    if runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread {
        return Some(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| invalid(error.to_string()))
                .and_then(|private_runtime| private_runtime.block_on(operation)),
        );
    }
    match runtime.block_on(runtime.spawn(operation)) {
        Ok(outcome) => Some(outcome),
        Err(joined) if joined.is_panic() => Some(Err(invalid(HISTORY_WORKER_PANICKED))),
        Err(_) => None,
    }
}

async fn run_history_operation<F>(
    scheduler: &GitScheduler,
    kind: GitOperationKind,
    admission: HistoryAdmission,
    cancel: &AtomicBool,
    operation: F,
) -> Result<()>
where
    F: FnOnce(&HistoryAdmission, &JobContext) -> Result<()> + Send + 'static,
{
    scheduler
        .run_owned_cancellable(
            kind,
            Some(admission.admission.common().to_path_buf()),
            Some(history_job(admission.admission.common())?),
            cancel,
            move |context| {
                context.checkpoint()?;
                admission.checkpoint()?;
                admission.admission.with_binding(|| operation(&admission, &context))?;
                admission.checkpoint()?;
                context.checkpoint()
            },
        )
        .await
}

fn history_job(scope: &std::path::Path) -> Result<shared_types::JobId> {
    crate::jobs::mutation_submission_job(crate::jobs::named_job_for_scope("history-index", scope)?)
}

struct Entry {
    canonical_repo: std::path::PathBuf,
    authority: HistoryAdmission,
    repo: String,
    snapshot: String,
    refs: Vec<GraphPageRef>,
    store_key: String,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    finished: Arc<AtomicBool>,
    total: Arc<AtomicU64>,
    failure: Arc<Mutex<Option<Error>>>,
    membership: Arc<Mutex<Option<Arc<HashSet<String>>>>>,
    preferred_pin: Option<String>,
    requested_pin: Option<String>,
    pin_failure: Option<(String, Error)>,
    pin_workers: HashMap<String, PinWorker>,
    retired_pin_workers: Vec<PinWorker>,
    pin_guard: Arc<Mutex<()>>,
}

#[derive(Default)]
struct AdmissionReady {
    generation: AtomicU64,
    lock: Mutex<()>,
    changed: Condvar,
}

struct WorkerRelease {
    finished: Arc<AtomicBool>,
    ready: Arc<AdmissionReady>,
    progress: watch::Sender<HashMap<String, u64>>,
    repo: String,
}

impl Drop for WorkerRelease {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::Release);
        self.ready.generation.fetch_add(1, Ordering::AcqRel);
        drop(self.ready.lock.lock());
        self.ready.changed.notify_all();
        advance_generation(&self.progress, self.repo.clone());
    }
}

fn advance_generation(progress: &watch::Sender<HashMap<String, u64>>, repository: String) {
    progress.send_modify(|generations| *generations.entry(repository).or_default() += 1);
}

struct PinWorker {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<Result<()>>,
}

struct RetiringPinWorkers<'a> {
    count: &'a AtomicUsize,
    reserved: usize,
}

impl Drop for RetiringPinWorkers<'_> {
    fn drop(&mut self) {
        self.count.fetch_sub(self.reserved, Ordering::AcqRel);
    }
}

fn start_gate_when_retiring(
    has_retirees: bool,
) -> Option<(
    std::sync::mpsc::Sender<std::convert::Infallible>,
    std::sync::mpsc::Receiver<std::convert::Infallible>,
)> {
    has_retirees.then(std::sync::mpsc::channel)
}

type LiveKey = (String, String);

fn history_store_key(
    canonical_repo: &std::path::Path,
    repository_id: &str,
    filter: Option<GraphSeedFilter>,
) -> Result<String> {
    let mut normalized_filter = match filter {
        Some(filter) => filter,
        None => GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: None },
    };
    normalized_filter.hidden_refs.sort();
    normalized_filter.hidden_refs.dedup();
    let identity = serde_json::to_vec(&(canonical_repo, repository_id, normalized_filter))
        .map_err(|error| invalid(error.to_string()))?;
    Ok(store::commit_index_identity(&identity))
}

const HOTSPOT_MEMO_LIMIT: usize = 8;

type HotspotKey = (std::path::PathBuf, String, i64);
type HotspotSlot = Arc<Mutex<Option<crate::file_hotspots::FileHotspots>>>;

pub struct HistoryIndexService {
    db: Arc<store::StoreHandle>,
    progress: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync>,
    progress_changes: watch::Sender<HashMap<String, u64>>,
    entries: Arc<Mutex<HashMap<LiveKey, Entry>>>,
    pin_guards: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    validated_layouts: Arc<Mutex<HashSet<String>>>,
    #[cfg(feature = "test-support")]
    layout_validation_reads: Arc<AtomicUsize>,
    hotspot_memo: Mutex<HashMap<HotspotKey, HotspotSlot>>,
    #[cfg(feature = "test-support")]
    hotspot_analyses: AtomicUsize,
    retirement_failures: Mutex<Vec<(HistoryOwner, Error)>>,
    retiring: Mutex<HashMap<String, usize>>,
    retiring_pin_workers: AtomicUsize,
    retirement_ready: Condvar,
    admission_ready: Arc<AdmissionReady>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    runtime: tokio::runtime::Handle,
    shutdown_lock: Mutex<()>,
    stopped: AtomicBool,
}

pub(crate) fn attach_resolved_edges(
    nodes: &[CommitNode],
    rows: &mut [shared_types::GraphLayoutRow],
    resolved_edges: Vec<(u64, shared_types::GraphLayoutEdge)>,
) -> Result<()> {
    for (child, edge) in resolved_edges {
        let index = usize::try_from(child).map_err(|_| invalid("history child row overflow"))?;
        let row = rows.get_mut(index).ok_or_else(|| invalid("history child row is missing"))?;
        row.edges.push(edge);
    }
    for (node, row) in nodes.iter().zip(rows) {
        row.edges
            .sort_by_key(|edge| node.parents.iter().position(|parent| parent == &edge.parent_sha));
    }
    Ok(())
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn failure_detail(error: &Error) -> String {
    match error {
        Error::Validation { reason } => reason.clone(),
        error => error.to_string(),
    }
}

fn settle(failures: Vec<Error>) -> Result<()> {
    let mut remaining = failures.into_iter();
    let Some(first) = remaining.next() else { return Ok(()) };
    let rest = remaining.collect::<Vec<_>>();
    if rest.is_empty() {
        return Err(first);
    }
    Err(invalid(
        std::iter::once(&first)
            .chain(&rest)
            .map(failure_detail)
            .collect::<Vec<_>>()
            .join(FAILURE_SEPARATOR),
    ))
}

fn retain_retirement_failures(
    failures: &Mutex<Vec<(HistoryOwner, Error)>>,
    owner: &HistoryOwner,
    errors: Vec<Error>,
) -> Result<()> {
    let mut retained = failures.lock().map_err(|_| invalid("retired pin failure lock poisoned"))?;
    let remaining = MAX_RETIREMENT_FAILURES.saturating_sub(retained.len());
    let dropped = errors.len().saturating_sub(remaining);
    retained.extend(errors.into_iter().take(remaining).map(|error| (owner.clone(), error)));
    if dropped > 0 {
        return Err(Error::HistoryPinRetirementOverflow {
            limit: MAX_RETIREMENT_FAILURES,
            dropped,
        });
    }
    Ok(())
}

fn trace_history(event: &'static str, since: Instant, rows: Option<u64>) {
    tracing::event!(
        target: STARTUP_TARGET,
        tracing::Level::INFO,
        event,
        rows,
        elapsed_ms = since.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
    );
}

fn trace_setup_step(step: &'static str, since: Instant) {
    tracing::event!(
        target: STARTUP_TARGET,
        tracing::Level::INFO,
        event = SETUP_STEP_EVENT,
        step,
        elapsed_ms = since.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
    );
}

fn live_status(
    status: CommitIndexStatus,
    total: &AtomicU64,
    refs: &[GraphPageRef],
) -> HistoryIndexStatus {
    let known = total.load(Ordering::Acquire);
    HistoryIndexStatus {
        snapshot: status.snapshot,
        refs: refs.to_vec(),
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
        total_count: if status.is_complete {
            Some(status.indexed_count)
        } else if known != UNKNOWN_TOTAL {
            Some(known)
        } else {
            None
        },
    }
}

fn owned_entry<'entries>(
    entries: &'entries HashMap<LiveKey, Entry>,
    admission: &HistoryAdmission,
    canonical_repo: &std::path::Path,
    snapshot: &str,
) -> Result<&'entries Entry> {
    entries
        .values()
        .find(|entry| {
            entry.authority.owner == admission.owner
                && entry.canonical_repo == canonical_repo
                && entry.snapshot == snapshot
        })
        .ok_or(Error::HistorySnapshotExpired)
}

fn join_pin_workers(entry: &mut Entry) -> Result<()> {
    let mut failures = Vec::new();
    for worker in entry
        .pin_workers
        .drain()
        .map(|(_, worker)| worker)
        .chain(entry.retired_pin_workers.drain(..))
    {
        worker.cancel.store(true, Ordering::Release);
        match worker.handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(Error::HistoryIndexCancelled)) => {}
            Ok(Err(error)) => failures.push(error),
            Err(_) => failures.push(invalid(PIN_WORKER_PANICKED)),
        }
    }
    settle(failures)
}

fn cancel_and_join_unregistered_worker(cancel: &AtomicBool, worker: JoinHandle<()>) -> Result<()> {
    cancel.store(true, Ordering::Release);
    worker.join().map_err(|_| invalid("replacement history worker panicked while cancelling"))
}

fn reap_retired_pin_workers(entry: &mut Entry) -> Vec<Error> {
    let mut running = Vec::new();
    let mut failures = Vec::new();
    for worker in entry.retired_pin_workers.drain(..) {
        if !worker.handle.is_finished() {
            running.push(worker);
            continue;
        }
        match worker.handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(Error::HistoryIndexCancelled)) => {}
            Ok(Err(error)) => failures.push(error),
            Err(_) => failures.push(invalid(PIN_WORKER_PANICKED)),
        }
    }
    entry.retired_pin_workers = running;
    failures
}

fn live_pin_worker_count(entries: &HashMap<LiveKey, Entry>) -> usize {
    entries.values().map(entry_live_pin_worker_count).sum()
}

fn entry_live_pin_worker_count(entry: &Entry) -> usize {
    entry.pin_workers.values().filter(|worker| !worker.handle.is_finished()).count()
        + entry.retired_pin_workers.iter().filter(|worker| !worker.handle.is_finished()).count()
}

fn reclaim_history_tail(
    db: &store::StoreHandle,
    key: &str,
    snapshot: &str,
    admission: &HistoryAdmission,
    context: &JobContext,
    cancel: &AtomicBool,
) -> Result<()> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::HistoryIndexCancelled);
        }
        context.checkpoint()?;
        admission.checkpoint()?;
        if !store::cleanup_commit_index_batch(db, key, snapshot)? {
            return Ok(());
        }
        std::thread::yield_now();
    }
}

fn activity_line_statistics<F>(
    db: &store::StoreHandle,
    repository: &str,
    nodes: &[CommitNode],
    compute: F,
) -> Result<Vec<(u64, u64)>>
where
    F: FnOnce(&[CommitNode]) -> Result<Vec<(u64, u64)>>,
{
    let cached = store::get_repository_activity_line_statistics(db, repository, nodes)?;
    if cached.len() != nodes.len() {
        return Err(invalid("activity line cache length differs from requested commits"));
    }
    let missing = nodes
        .iter()
        .zip(&cached)
        .filter(|(_, value)| value.is_none())
        .map(|(node, _)| node.clone())
        .collect::<Vec<_>>();
    let computed = if missing.is_empty() { Vec::new() } else { compute(&missing)? };
    if computed.len() != missing.len() {
        return Err(invalid("computed activity line count differs from missing commits"));
    }
    let mut computed = computed.into_iter();
    let result = cached
        .into_iter()
        .map(|value| match value {
            Some(value) => Ok(value),
            None => {
                computed.next().ok_or_else(|| invalid("computed activity line record is missing"))
            }
        })
        .collect::<Result<Vec<_>>>()?;
    if computed.next().is_some() {
        return Err(invalid("computed activity line records exceed requested commits"));
    }
    Ok(result)
}

struct IndexWork {
    spawned: Instant,
    snapshot: Arc<git_engine::CommitHistorySnapshot>,
    db: Arc<store::StoreHandle>,
    progress: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync>,
    event_repo: String,
    worker_membership: Arc<Mutex<Option<Arc<HashSet<String>>>>>,
    worker_entries: Arc<Mutex<HashMap<LiveKey, Entry>>>,
    worker_guard: Arc<Mutex<()>>,
    worker_key: String,
    validated_layouts: Arc<Mutex<HashSet<String>>>,
    #[cfg(feature = "test-support")]
    layout_validation_reads: Arc<AtomicUsize>,
    token: String,
    cancel: Arc<AtomicBool>,
    total: Arc<AtomicU64>,
    preferred_pin: Option<String>,
    worker_failure: Arc<Mutex<Option<Error>>>,
}

fn captured_tip_overlay(snapshot: &git_engine::CommitHistorySnapshot) -> store::CommitIndexTips {
    let mut tips = snapshot
        .refs()
        .tips()
        .iter()
        .map(|tip| tip.target_oid().to_owned())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    tips.sort_unstable();
    let mut shallow = snapshot.refs().shallow_boundaries().map(str::to_owned).collect::<Vec<_>>();
    shallow.sort_unstable();
    shallow.dedup();
    store::CommitIndexTips { snapshot: snapshot.identity().to_owned(), tips, shallow }
}

fn ensure_live(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(Error::HistoryIndexCancelled);
    }
    Ok(())
}

fn report_activity_progress(context: &JobContext, completed: u64, population: u64) -> Result<()> {
    let total =
        population.checked_mul(2).ok_or_else(|| invalid("activity progress total overflow"))?;
    context.report(
        u32::try_from(completed)
            .map_err(|_| invalid("activity progress exceeds supported range"))?,
        Some(
            u32::try_from(total)
                .map_err(|_| invalid("activity progress total exceeds supported range"))?,
        ),
    )
}

struct PinLayoutJob {
    db: Arc<store::StoreHandle>,
    entries: Arc<Mutex<HashMap<LiveKey, Entry>>>,
    guard: Arc<Mutex<()>>,
    membership: Arc<Mutex<Option<Arc<HashSet<String>>>>>,
    key: String,
    token: String,
    pin: String,
    cancel: Arc<AtomicBool>,
    pin_cancel: Arc<AtomicBool>,
    failure: Arc<Mutex<Option<Error>>>,
    maintenance_only: bool,
}

fn activity_commit(node: &CommitNode, additions: u64, deletions: u64) -> ActivityCommit {
    ActivityCommit {
        sha: node.sha.clone(),
        summary: node.summary.clone(),
        author: node.author.name.clone(),
        timestamp: node.committer.timestamp,
        additions,
        deletions,
    }
}

fn lock_until_free<'a, T>(
    mutex: &'a Mutex<T>,
    poisoned: &'static str,
    mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<MutexGuard<'a, T>> {
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::WouldBlock) => {
                checkpoint()?;
                std::thread::sleep(PIN_COVERAGE_POLL);
            }
            Err(TryLockError::Poisoned(_)) => return Err(invalid(poisoned)),
        }
    }
}

fn pin_checkpoint(job: &PinLayoutJob, admission: &HistoryAdmission) -> Result<()> {
    admission.checkpoint()?;
    if job.cancel.load(Ordering::Acquire) || job.pin_cancel.load(Ordering::Acquire) {
        return Err(Error::HistoryIndexCancelled);
    }
    if let Some(error) =
        job.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
    {
        return Err(error.clone());
    }
    Ok(())
}

fn pin_membership(
    job: &PinLayoutJob,
    admission: &HistoryAdmission,
) -> Result<Arc<HashSet<String>>> {
    loop {
        pin_checkpoint(job, admission)?;
        let ready = {
            let membership =
                job.membership.lock().map_err(|_| invalid("history membership lock poisoned"))?;
            membership.as_ref().map(Arc::clone)
        };
        if let Some(members) = ready {
            return Ok(members);
        }
        let status = store::get_commit_index_status(&job.db, &job.key)?
            .ok_or_else(|| invalid("history metadata disappeared during pinned layout"))?;
        if status.snapshot != job.token {
            return Err(invalid("history changed during pinned layout"));
        }
        if status.is_complete {
            let members =
                Arc::new(store::get_commit_index_membership(&job.db, &job.key, &job.token)?);
            let mut slot =
                job.membership.lock().map_err(|_| invalid("history membership lock poisoned"))?;
            *slot = Some(Arc::clone(&members));
            return Ok(members);
        }
        std::thread::sleep(PIN_COVERAGE_POLL);
    }
}

fn reindex_pin(job: &PinLayoutJob, admission: &HistoryAdmission) -> Result<()> {
    let members = pin_membership(job, admission)?;
    let resumed = store::get_pinned_layout_coverage(&job.db, &job.key, &job.token, &job.pin)?;
    let mut layout = git_engine::IncrementalGraphLayout::with_pin(
        members.contains(&job.pin).then_some(job.pin.as_str()),
    );
    let mut start = 0;
    loop {
        pin_checkpoint(job, admission)?;
        let status = store::get_commit_index_status(&job.db, &job.key)?
            .ok_or_else(|| invalid("history metadata disappeared during pinned layout"))?;
        if status.snapshot != job.token {
            return Err(invalid("history changed during pinned layout"));
        }
        if start >= status.indexed_count {
            if status.is_complete {
                break;
            }
            std::thread::sleep(PIN_COVERAGE_POLL);
            continue;
        }
        let count = (status.indexed_count - start).min(BATCH_SIZE as u64) as u32;
        let nodes = store::get_commit_layout_inputs(&job.db, &job.key, &job.token, start, count)?;
        if nodes.is_empty() {
            return Err(invalid("indexed layout replay row is missing"));
        }
        let (rows, edges) =
            layout.push_compact_batch(start, &nodes, &|sha| Ok(members.contains(sha)))?;
        let end = start
            .checked_add(nodes.len() as u64)
            .ok_or_else(|| invalid("pinned layout ordinal overflow"))?;
        if end > resumed {
            let offset = resumed.saturating_sub(start) as usize;
            let edges = edges
                .into_iter()
                .filter(|(_, edge)| edge.parent_row as u64 >= resumed)
                .collect::<Vec<_>>();
            let _guard = lock_until_free(&*job.guard, "pin eviction lock poisoned", || {
                pin_checkpoint(job, admission)
            })?;
            pin_checkpoint(job, admission)?;
            store::append_pinned_layout(
                &job.db,
                &job.key,
                &job.token,
                &job.pin,
                start.max(resumed),
                &rows[offset..],
                &edges,
            )?;
        }
        start = end;
    }
    if store::get_pinned_layout_coverage(&job.db, &job.key, &job.token, &job.pin)? != start {
        return Err(invalid("pinned layout is incomplete"));
    }
    Ok(())
}

fn finish_pin_job(job: &PinLayoutJob, admission: &HistoryAdmission) -> Result<()> {
    if job.maintenance_only {
        loop {
            pin_checkpoint(job, admission)?;
            let status = store::get_commit_index_status(&job.db, &job.key)?
                .ok_or_else(|| invalid("history metadata disappeared during pin maintenance"))?;
            if status.snapshot != job.token {
                return Err(invalid("history changed during pin maintenance"));
            }
            if status.is_complete {
                let covered =
                    store::get_pinned_layout_coverage(&job.db, &job.key, &job.token, &job.pin)?;
                if covered == status.indexed_count {
                    break;
                }
            }
            std::thread::sleep(PIN_COVERAGE_POLL);
        }
    } else {
        let status = store::get_commit_index_status(&job.db, &job.key)?
            .ok_or_else(|| invalid("history metadata disappeared during pinned layout"))?;
        if status.snapshot != job.token {
            return Err(invalid("history changed during pinned layout"));
        }
        let covered = store::get_pinned_layout_coverage(&job.db, &job.key, &job.token, &job.pin)?;
        if !status.is_complete || covered != status.indexed_count {
            reindex_pin(job, admission)?;
        }
    }
    evict_unrequested_pins(job, admission)
}

fn evict_unrequested_pins(job: &PinLayoutJob, admission: &HistoryAdmission) -> Result<()> {
    pin_checkpoint(job, admission)?;
    let _guard = lock_until_free(&*job.guard, "pin eviction lock poisoned", || {
        pin_checkpoint(job, admission)
    })?;
    pin_checkpoint(job, admission)?;
    let protected = {
        let entries = lock_until_free(&*job.entries, "history index lock poisoned", || {
            pin_checkpoint(job, admission)
        })?;
        entries
            .values()
            .filter(|entry| entry.store_key == job.key)
            .flat_map(|entry| {
                entry
                    .preferred_pin
                    .iter()
                    .chain(entry.requested_pin.iter())
                    .map(|pin| (entry.snapshot.clone(), pin.clone()))
            })
            .collect::<Vec<_>>()
    };
    store::evict_pinned_layouts_except_many(&job.db, &job.key, &protected)
}

fn evict_for_capacity(
    entries: &HashMap<LiveKey, Entry>,
    live: &LiveKey,
) -> Result<Option<LiveKey>> {
    let active = entries
        .iter()
        .filter(|(key, entry)| *key != live && !entry.finished.load(Ordering::Acquire))
        .count();
    let victim = if entries.len() >= MAX_ENTRIES && !entries.contains_key(live) {
        Some(
            entries
                .iter()
                .find(|(_, entry)| entry.finished.load(Ordering::Acquire))
                .map(|(key, _)| key.clone())
                .ok_or(Error::HistoryIndexRetry { reason: HistoryIndexRetry::CapacityFull })?,
        )
    } else {
        None
    };
    if active >= MAX_INDEXERS {
        Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy })
    } else {
        Ok(victim)
    }
}

fn index_snapshot(
    work: IndexWork,
    admission: &HistoryAdmission,
    context: &JobContext,
) -> Result<()> {
    let IndexWork {
        spawned,
        snapshot,
        db,
        progress,
        event_repo,
        worker_membership,
        worker_entries,
        worker_guard,
        worker_key,
        validated_layouts,
        #[cfg(feature = "test-support")]
        layout_validation_reads,
        token,
        cancel,
        total,
        preferred_pin,
        worker_failure,
    } = work;
    let checkpoints = std::sync::atomic::AtomicUsize::new(0);
    trace_history(WORKER_STARTED_EVENT, spawned, None);
    let mut first_batch_traced = false;
    context.checkpoint()?;
    admission.checkpoint()?;
    ensure_live(&cancel)?;
    let previous = {
        let _guard = worker_guard.lock().map_err(|_| invalid("pin eviction lock poisoned"))?;
        ensure_live(&cancel)?;
        let mut previous = store::get_commit_index_status(&db, &worker_key)?;
        if let Some(status) = previous.as_ref() {
            let validated = validated_layouts
                .lock()
                .map_err(|_| invalid("history layout validation lock poisoned"))?
                .contains(&worker_key);
            if !validated {
                let (complete, _reads) = store::commit_index_layout_is_complete_with_reads(
                    &db,
                    &worker_key,
                    &status.snapshot,
                )?;
                #[cfg(feature = "test-support")]
                layout_validation_reads.fetch_add(_reads, Ordering::AcqRel);
                if complete {
                    validated_layouts
                        .lock()
                        .map_err(|_| invalid("history layout validation lock poisoned"))?
                        .insert(worker_key.clone());
                } else {
                    store::invalidate_commit_index(&db, &worker_key, &status.snapshot)?;
                    previous = None;
                }
            }
        }
        previous
    };
    trace_setup_step(STEP_PREVIOUS, spawned);
    let tip_overlay = captured_tip_overlay(&snapshot);
    let mut cached_nodes_for_update = None;
    let reused_overlay = if let Some(previous) = previous.as_ref()
        && previous.is_complete
        && previous.snapshot != token
    {
        let preserved = match store::get_commit_index_tips(&db, &worker_key)? {
            Some(tips) if tips.snapshot == previous.snapshot => {
                git_engine::preserved_tip_history(&snapshot, &tips.tips, &tips.shallow)?
            }
            _ => false,
        };
        let members = store::get_commit_index_membership(&db, &worker_key, &previous.snapshot)?;
        let matches = if preserved {
            true
        } else {
            let cached = store::get_repository_indexed_commit_nodes(&db, &worker_key)?;
            let matches = git_engine::cached_history_matches(&snapshot, &cached, &members);
            cached_nodes_for_update = Some(cached);
            matches
        };
        if matches
            && store::rebind_repository_activity_snapshot(
                &db,
                &worker_key,
                &previous.snapshot,
                &token,
                previous.indexed_count,
            )?
        {
            store::rebind_commit_index_snapshot(&db, &worker_key, &previous.snapshot, &token)?;
            store::put_commit_index_tips(&db, &worker_key, &tip_overlay)?;
            let mut slot = worker_membership
                .lock()
                .map_err(|_| invalid("history membership lock poisoned"))?;
            *slot = Some(Arc::new(members));
            true
        } else {
            false
        }
    } else {
        false
    };
    trace_setup_step(STEP_OVERLAY, spawned);
    if !reused_overlay
        && let Some(previous) = previous.as_ref()
        && previous.is_complete
        && previous.snapshot != token
        && store::get_commit_index_row_origin(&db, &worker_key)?.is_some()
        && store::repository_activity_ready(
            &db,
            &worker_key,
            &previous.snapshot,
            previous.indexed_count,
        )?
    {
        let old_order = store::get_commit_index_order(&db, &worker_key, &previous.snapshot)?;
        let cached_nodes = match cached_nodes_for_update.take() {
            Some(cached) => cached,
            None => store::get_repository_indexed_commit_nodes(&db, &worker_key)?,
        };
        let mut nodes = Vec::new();
        let mut rows = Vec::new();
        let mut resolved_edges = Vec::new();
        let mut graph = git_engine::IncrementalGraphLayout::default();
        let mut membership = None;
        let population = git_engine::stream_commit_history_from_cache(
            &snapshot,
            &cached_nodes,
            BATCH_SIZE,
            || {
                context.checkpoint()?;
                admission.checkpoint()?;
                ensure_live(&cancel)
            },
            |count| {
                total.store(count, Ordering::Release);
                Ok(())
            },
            |members| {
                membership = Some(members);
                Ok(())
            },
            |start, batch, contains| {
                let (batch_rows, batch_edges) = graph.push_batch(start, batch, contains)?;
                nodes.extend_from_slice(batch);
                rows.extend(batch_rows);
                resolved_edges.extend(batch_edges);
                Ok(())
            },
        )?;
        if population != nodes.len() as u64 || rows.len() != nodes.len() {
            return Err(invalid("incremental history population differs"));
        }
        attach_resolved_edges(&nodes, &mut rows, resolved_edges)?;
        if old_order.len() as u64 != previous.indexed_count {
            return Err(invalid("incremental history old order population differs"));
        }
        let old_ids = old_order.iter().map(String::as_str).collect::<HashSet<_>>();
        let new_ids = nodes.iter().map(|node| node.sha.as_str()).collect::<HashSet<_>>();
        if new_ids.len() != nodes.len() {
            return Err(invalid("incremental history has duplicate commits"));
        }
        let mut removed = Vec::new();
        for (ordinal, oid) in old_order.iter().enumerate() {
            if new_ids.contains(oid.as_str()) {
                continue;
            }
            let range =
                store::get_commit_range(&db, &worker_key, &previous.snapshot, ordinal as u64, 1)?;
            let node = range
                .nodes
                .into_iter()
                .next()
                .ok_or_else(|| invalid("incremental history removed row is incomplete"))?;
            if node.sha != *oid {
                return Err(invalid("incremental history removed row differs"));
            }
            removed.push(node);
        }
        let fresh = nodes
            .iter()
            .filter(|node| !old_ids.contains(node.sha.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        let churn = activity_line_statistics(&db, &worker_key, &fresh, |missing| {
            git_engine::commit_churn(&snapshot, missing, || {
                context.checkpoint()?;
                admission.checkpoint()?;
                ensure_live(&cancel)
            })
        })?;
        let activity = fresh
            .iter()
            .zip(churn)
            .map(|(node, (additions, deletions))| activity_commit(node, additions, deletions))
            .collect::<Vec<_>>();
        context.checkpoint()?;
        admission.checkpoint()?;
        ensure_live(&cancel)?;
        let update = store::replace_commit_index_order(
            &db,
            &worker_key,
            &previous.snapshot,
            &token,
            &nodes,
            &rows,
        )?;
        store::replace_repository_activity_prefix(
            &db,
            &worker_key,
            &previous.snapshot,
            &token,
            previous.indexed_count,
            &removed,
            &activity,
        )?;
        store::put_commit_index_tips(&db, &worker_key, &tip_overlay)?;
        let membership =
            membership.ok_or_else(|| invalid("history membership was not captured"))?;
        let mut slot =
            worker_membership.lock().map_err(|_| invalid("history membership lock poisoned"))?;
        *slot = Some(Arc::new(membership));
        progress(IndexProgress {
            repo_path: event_repo,
            snapshot: token,
            indexed_count: update.status.indexed_count,
            is_complete: true,
            total_count: Some(update.status.indexed_count),
            activity_indexed_count: update.status.indexed_count,
            line_indexed_count: update.status.indexed_count,
            activity_complete: true,
            activity_cancelled: false,
            activity_failure: None,
            activity_failure_code: None,
        })?;
        return Ok(());
    }
    if !reused_overlay && let Some(pin) = preferred_pin.as_deref() {
        let cleanup = PinLayoutJob {
            db: Arc::clone(&db),
            entries: Arc::clone(&worker_entries),
            guard: Arc::clone(&worker_guard),
            membership: Arc::clone(&worker_membership),
            key: worker_key.clone(),
            token: token.clone(),
            pin: pin.to_owned(),
            cancel: Arc::clone(&cancel),
            pin_cancel: Arc::clone(&cancel),
            failure: Arc::clone(&worker_failure),
            maintenance_only: true,
        };
        evict_unrequested_pins(&cleanup, admission)?;
    }
    let initialized = store::begin_commit_index_with_checkpoint(&db, &worker_key, &token, || {
        context.checkpoint()?;
        admission.checkpoint()?;
        ensure_live(&cancel)?;
        Ok(())
    })?;
    trace_setup_step(STEP_BEGIN_INDEX, spawned);
    let (mut activity_coverage, activity_ready) =
        store::begin_repository_activity(&db, &worker_key, &token, initialized.indexed_count)?;
    let (mut line_coverage, lines_ready) = store::begin_repository_activity_lines(
        &db,
        &worker_key,
        &token,
        initialized.indexed_count,
    )?;
    trace_setup_step(STEP_BEGIN_ACTIVITY, spawned);
    let preferred_coverage = match preferred_pin.as_deref() {
        Some(pin) => store::get_pinned_layout_coverage(&db, &worker_key, &token, pin)?,
        None => initialized.indexed_count,
    };
    if initialized.is_complete
        && (reused_overlay || preferred_coverage == initialized.indexed_count)
        && activity_coverage == initialized.indexed_count
        && activity_ready
        && lines_ready
    {
        store::put_commit_index_tips(&db, &worker_key, &tip_overlay)?;
        progress(IndexProgress {
            repo_path: event_repo.clone(),
            snapshot: token.clone(),
            indexed_count: initialized.indexed_count,
            is_complete: true,
            total_count: Some(initialized.indexed_count),
            activity_indexed_count: activity_coverage,
            line_indexed_count: line_coverage,
            activity_complete: true,
            activity_cancelled: false,
            activity_failure: None,
            activity_failure_code: None,
        })?;
        if !reused_overlay {
            reclaim_history_tail(&db, &worker_key, &token, admission, context, &cancel)?;
        }
        validated_layouts
            .lock()
            .map_err(|_| invalid("history layout validation lock poisoned"))?
            .insert(worker_key);
        return Ok(());
    }
    trace_history(STREAM_STARTING_EVENT, spawned, None);
    let resumed = initialized.indexed_count;
    let cached_nodes = store::get_repository_indexed_commit_nodes(&db, &worker_key)?;
    let initial_activity_coverage = activity_coverage;
    let mut layout = git_engine::IncrementalGraphLayout::default();
    let mut pinned_layout =
        preferred_pin.as_deref().map(|pin| git_engine::IncrementalGraphLayout::with_pin(Some(pin)));
    let streamed_count = git_engine::stream_commit_history_from_cache(
        &snapshot,
        &cached_nodes,
        BATCH_SIZE,
        || {
            context.checkpoint()?;
            ensure_live(&cancel)?;
            if checkpoints.fetch_add(1, Ordering::Relaxed).is_multiple_of(GRANT_CHECK_INTERVAL) {
                admission.checkpoint()?;
            }
            Ok(())
        },
        |population| {
            admission.checkpoint()?;
            context.checkpoint()?;
            ensure_live(&cancel)?;
            total.store(population, Ordering::Release);
            trace_history(POPULATION_READY_EVENT, spawned, Some(population));
            progress(IndexProgress {
                repo_path: event_repo.clone(),
                snapshot: token.clone(),
                indexed_count: resumed,
                is_complete: false,
                total_count: Some(population),
                activity_indexed_count: initial_activity_coverage,
                line_indexed_count: line_coverage,
                activity_complete: false,
                activity_cancelled: false,
                activity_failure: None,
                activity_failure_code: None,
            })?;
            Ok(())
        },
        |members| {
            let mut slot = worker_membership
                .lock()
                .map_err(|_| invalid("history membership lock poisoned"))?;
            *slot = Some(Arc::new(members));
            Ok(())
        },
        |start, nodes, contains| {
            admission.checkpoint()?;
            context.checkpoint()?;
            ensure_live(&cancel)?;
            let end = start
                .checked_add(nodes.len() as u64)
                .ok_or_else(|| invalid("history index ordinal overflow"))?;
            let tracing_batch = !first_batch_traced;
            if tracing_batch {
                first_batch_traced = true;
                trace_history(FIRST_BATCH_EVENT, spawned, Some(nodes.len() as u64));
            }
            let step = Instant::now();
            let (rows, resolved) = layout.push_batch(start, nodes, contains)?;
            let pinned = match pinned_layout.as_mut() {
                Some(pinned) => Some(pinned.push_batch(start, nodes, contains)?),
                None => None,
            };
            let layout_ms = step.elapsed();
            let step = Instant::now();
            let indexed = if end > resumed {
                let offset = resumed.saturating_sub(start) as usize;
                let base_edges = resolved
                    .into_iter()
                    .filter(|(_, edge)| edge.parent_row as u64 >= resumed)
                    .collect::<Vec<_>>();
                Some(store::append_indexed_commits(
                    &db,
                    &worker_key,
                    &token,
                    start.max(resumed),
                    &nodes[offset..],
                    &rows[offset..],
                    &base_edges,
                )?)
            } else {
                None
            };
            let append_ms = step.elapsed();
            let step = Instant::now();
            if end > activity_coverage {
                let offset = activity_coverage.saturating_sub(start) as usize;
                let fresh = &nodes[offset..];
                let missing = store::missing_repository_activity(&db, &worker_key, &token, fresh)?;
                let unseen = fresh
                    .iter()
                    .zip(missing)
                    .filter(|(_, missing)| *missing)
                    .map(|(node, _)| node.clone())
                    .collect::<Vec<_>>();
                let activity =
                    unseen.iter().map(|node| activity_commit(node, 0, 0)).collect::<Vec<_>>();
                activity_coverage = store::append_repository_activity(
                    &db,
                    &worker_key,
                    &token,
                    start.max(activity_coverage),
                    fresh.len(),
                    &activity,
                )?;
            }
            let activity_ms = step.elapsed();
            let known_total = total.load(Ordering::Acquire);
            if known_total != UNKNOWN_TOTAL {
                report_activity_progress(context, activity_coverage, known_total)?;
            }
            if let (Some(pin), Some((pin_rows, pin_edges))) = (preferred_pin.as_deref(), pinned)
                && end > preferred_coverage
            {
                let offset = preferred_coverage.saturating_sub(start) as usize;
                let edges = pin_edges
                    .into_iter()
                    .filter(|(_, edge)| edge.parent_row as u64 >= preferred_coverage)
                    .collect::<Vec<_>>();
                let _guard = lock_until_free(&*worker_guard, "pin eviction lock poisoned", || {
                    context.checkpoint()?;
                    admission.checkpoint()?;
                    ensure_live(&cancel)
                })?;
                ensure_live(&cancel)?;
                admission.checkpoint()?;
                store::append_pinned_layout(
                    &db,
                    &worker_key,
                    &token,
                    pin,
                    start.max(preferred_coverage),
                    &pin_rows[offset..],
                    &edges,
                )?;
            }
            let step = Instant::now();
            let status = match indexed {
                Some(status) => status,
                None => CommitIndexStatus {
                    snapshot: token.clone(),
                    indexed_count: resumed,
                    is_complete: initialized.is_complete,
                },
            };
            progress(IndexProgress {
                repo_path: event_repo.clone(),
                snapshot: status.snapshot,
                indexed_count: status.indexed_count,
                is_complete: status.is_complete,
                total_count: Some(total.load(Ordering::Acquire)),
                activity_indexed_count: activity_coverage,
                line_indexed_count: line_coverage,
                activity_complete: false,
                activity_cancelled: false,
                activity_failure: None,
                activity_failure_code: None,
            })?;
            if tracing_batch {
                tracing::event!(
                    target: STARTUP_TARGET,
                    tracing::Level::INFO,
                    event = FIRST_BATCH_STEPS_EVENT,
                    layout_ms = layout_ms.as_secs_f64() * MILLIS_PER_SECOND,
                    append_ms = append_ms.as_secs_f64() * MILLIS_PER_SECOND,
                    activity_ms = activity_ms.as_secs_f64() * MILLIS_PER_SECOND,
                    progress_ms = step.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
                );
            }
            admission.checkpoint()?;
            context.checkpoint()?;
            Ok(())
        },
    )?;
    context.checkpoint()?;
    admission.checkpoint()?;
    ensure_live(&cancel)?;
    let stored = store::get_commit_index_status(&db, &worker_key)?
        .ok_or_else(|| invalid("history metadata disappeared before completion"))?;
    if stored.snapshot != token || stored.indexed_count != streamed_count {
        return Err(invalid("history stream population does not match stored rows"));
    }
    let membership = worker_membership
        .lock()
        .map_err(|_| invalid("history membership lock poisoned"))?
        .as_ref()
        .cloned()
        .ok_or_else(|| invalid("history membership was not captured"))?;
    store::finish_repository_activity(&db, &worker_key, &token, streamed_count, &membership)?;
    report_activity_progress(context, streamed_count, streamed_count)?;
    let (resumed_lines, lines_ready) =
        store::begin_repository_activity_lines(&db, &worker_key, &token, streamed_count)?;
    line_coverage = resumed_lines;
    if !lines_ready {
        while line_coverage < streamed_count {
            context.checkpoint()?;
            admission.checkpoint()?;
            ensure_live(&cancel)?;
            let range =
                store::get_commit_range(&db, &worker_key, &token, line_coverage, LINE_BATCH_SIZE)?;
            if range.nodes.is_empty() || range.indexed_count != streamed_count {
                return Err(invalid("activity line range is incomplete"));
            }
            let churn = activity_line_statistics(&db, &worker_key, &range.nodes, |missing| {
                git_engine::commit_churn(&snapshot, missing, || {
                    context.checkpoint()?;
                    admission.checkpoint()?;
                    ensure_live(&cancel)
                })
            })?;
            let commits = range
                .nodes
                .iter()
                .zip(churn)
                .map(|(node, (additions, deletions))| activity_commit(node, additions, deletions))
                .collect::<Vec<_>>();
            for stored in commits.chunks(BATCH_SIZE) {
                context.checkpoint()?;
                admission.checkpoint()?;
                ensure_live(&cancel)?;
                line_coverage = store::append_repository_activity_lines(
                    &db,
                    &worker_key,
                    &token,
                    line_coverage,
                    stored,
                )?;
                let completed = streamed_count
                    .checked_add(line_coverage)
                    .ok_or_else(|| invalid("activity line progress overflow"))?;
                report_activity_progress(context, completed, streamed_count)?;
                progress(IndexProgress {
                    repo_path: event_repo.clone(),
                    snapshot: token.clone(),
                    indexed_count: streamed_count,
                    is_complete: initialized.is_complete,
                    total_count: Some(streamed_count),
                    activity_indexed_count: streamed_count,
                    line_indexed_count: line_coverage,
                    activity_complete: false,
                    activity_cancelled: false,
                    activity_failure: None,
                    activity_failure_code: None,
                })?;
            }
        }
        store::finish_repository_activity_lines(&db, &worker_key, &token, streamed_count, || {
            context.checkpoint()?;
            admission.checkpoint()?;
            ensure_live(&cancel)
        })?;
    }
    let status = if initialized.is_complete {
        initialized
    } else {
        store::finish_commit_index(&db, &worker_key, &token)?
    };
    store::put_commit_index_tips(&db, &worker_key, &tip_overlay)?;
    let finished_units =
        streamed_count.checked_mul(2).ok_or_else(|| invalid("activity progress overflow"))?;
    report_activity_progress(context, finished_units, streamed_count)?;
    admission.checkpoint()?;
    context.checkpoint()?;
    progress(IndexProgress {
        repo_path: event_repo.clone(),
        snapshot: status.snapshot,
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
        total_count: Some(status.indexed_count),
        activity_indexed_count: streamed_count,
        line_indexed_count: streamed_count,
        activity_complete: true,
        activity_cancelled: false,
        activity_failure: None,
        activity_failure_code: None,
    })?;
    reclaim_history_tail(&db, &worker_key, &token, admission, context, &cancel)?;
    validated_layouts
        .lock()
        .map_err(|_| invalid("history layout validation lock poisoned"))?
        .insert(worker_key);
    Ok(())
}

impl HistoryIndexService {
    pub fn completed_commit_order(
        &self,
        admission: &HistoryAdmission,
    ) -> Result<Option<Vec<String>>> {
        self.validate(admission)?;
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let Some(entry) = entries.values().find(|entry| {
            entry.authority.owner == admission.owner
                && entry.canonical_repo.as_path() == admission.repository_key()
                && !entry.cancel.load(Ordering::Acquire)
        }) else {
            return Ok(None);
        };
        if entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.is_some() {
            return Ok(None);
        }
        let Some(status) = store::get_commit_index_status(&self.db, &entry.store_key)? else {
            return Ok(None);
        };
        if !status.is_complete || status.snapshot != entry.snapshot {
            return Ok(None);
        }
        let mut commits = Vec::new();
        let mut start = 0;
        while start < status.indexed_count {
            admission.checkpoint()?;
            let page = store::get_commit_range(
                &self.db,
                &entry.store_key,
                &entry.snapshot,
                start,
                BATCH_SIZE as u32,
            )?;
            if page.nodes.is_empty() {
                return Err(invalid("completed history index has a missing page"));
            }
            start += page.nodes.len() as u64;
            commits.extend(page.nodes.into_iter().map(|node| node.sha));
        }
        self.validate(admission)?;
        Ok(Some(commits))
    }

    pub fn complete_nodes(
        &self,
        admission: &HistoryAdmission,
        max_nodes: u64,
    ) -> Result<Option<Vec<shared_types::CommitNode>>> {
        self.validate(admission)?;
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let entry = entries.values().find(|entry| {
            entry.authority.owner == admission.owner
                && entry.canonical_repo.as_path() == admission.repository_key()
        });
        let Some(entry) = entry else { return Ok(None) };
        let status = store::get_commit_index_status(&self.db, &entry.store_key)?;
        let Some(status) = status else { return Ok(None) };
        if !status.is_complete
            || status.snapshot != entry.snapshot
            || status.indexed_count > max_nodes
        {
            return Ok(None);
        }
        let mut nodes = Vec::with_capacity(status.indexed_count as usize);
        while (nodes.len() as u64) < status.indexed_count {
            let range = store::get_commit_range(
                &self.db,
                &entry.store_key,
                &entry.snapshot,
                nodes.len() as u64,
                store::COMMIT_INDEX_MAX_RANGE,
            )?;
            if range.nodes.is_empty() {
                return Err(invalid("complete history index has a missing range"));
            }
            nodes.extend(range.nodes);
        }
        self.validate(admission)?;
        Ok(Some(nodes))
    }
    fn hotspot_snapshot_replaced(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
    ) -> Result<bool> {
        admission.checkpoint()?;
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let owned = |entry: &Entry| {
            entry.authority.owner == admission.owner
                && entry.canonical_repo == admission.repository_key()
        };
        if let Some(entry) =
            entries.values().find(|entry| owned(entry) && entry.snapshot == snapshot)
        {
            return Ok(store::get_commit_index_status(&self.db, &entry.store_key)?
                .is_some_and(|status| status.snapshot != snapshot));
        }
        Ok(entries.values().any(owned))
    }

    fn hotspot_snapshot_result<T>(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        result: Result<T>,
    ) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                if self.hotspot_snapshot_replaced(admission, snapshot)? {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }

    fn hotspot_slot(&self, key: HotspotKey) -> Result<HotspotSlot> {
        let mut memo =
            self.hotspot_memo.lock().map_err(|_| invalid("hotspot memo registry poisoned"))?;
        if !memo.contains_key(&key) && memo.len() >= HOTSPOT_MEMO_LIMIT {
            memo.clear();
        }
        Ok(Arc::clone(memo.entry(key).or_default()))
    }

    pub fn file_hotspots(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        since: i64,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<crate::file_hotspots::FileHotspots> {
        let slot = self.hotspot_slot((
            admission.repository_key().to_path_buf(),
            snapshot.to_owned(),
            since,
        ))?;
        let mut analysed = slot.lock().map_err(|_| invalid("hotspot memo poisoned"))?;
        if let Some(cached) = analysed.as_ref() {
            return Ok(cached.clone());
        }
        let result = self.analyze_hotspots(admission, snapshot, since, checkpoint)?;
        if matches!(result, crate::file_hotspots::FileHotspots::Available { .. }) {
            *analysed = Some(result.clone());
        }
        Ok(result)
    }

    fn analyze_hotspots(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        since: i64,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<crate::file_hotspots::FileHotspots> {
        use crate::file_hotspots::{FileHotspots, MAX_HOTSPOT_COMMITS, MAX_HOTSPOT_SOURCE_BYTES};

        #[cfg(feature = "test-support")]
        self.hotspot_analyses.fetch_add(1, Ordering::AcqRel);
        let Some(status) =
            self.hotspot_snapshot_result(admission, snapshot, self.progress(admission, snapshot))?
        else {
            return Ok(FileHotspots::SnapshotReplaced);
        };
        if !status.is_complete {
            return Ok(FileHotspots::IndexBuilding);
        }
        let mut nodes = Vec::new();
        let mut source_total = 0usize;
        let mut start = 0u64;
        while start < status.indexed_count {
            checkpoint()?;
            let count =
                (status.indexed_count - start).min(u64::from(store::COMMIT_INDEX_MAX_RANGE)) as u32;
            let Some(page) = self.hotspot_snapshot_result(
                admission,
                snapshot,
                self.range(admission, snapshot, start, count, None),
            )?
            else {
                return Ok(FileHotspots::SnapshotReplaced);
            };
            if page.nodes.is_empty() {
                return Ok(FileHotspots::Unavailable {
                    reason: "indexed history has an incomplete page".to_owned(),
                });
            }
            let page_len = page.nodes.len();
            start = start
                .checked_add(page_len as u64)
                .ok_or_else(|| invalid("hotspot history position overflowed"))?;
            for node in page.nodes.into_iter().filter(|node| node.committer.timestamp >= since) {
                source_total =
                    source_total.saturating_add(crate::file_hotspots::source_bytes(&node));
                if source_total > MAX_HOTSPOT_SOURCE_BYTES {
                    return Ok(FileHotspots::Unavailable {
                        reason: "history exceeds the hotspot memory limit".to_owned(),
                    });
                }
                nodes.push(node);
            }
            if nodes.len() > MAX_HOTSPOT_COMMITS {
                return Ok(FileHotspots::Unavailable {
                    reason: "history exceeds the hotspot analysis limit".to_owned(),
                });
            }
        }
        let Some(current) =
            self.hotspot_snapshot_result(admission, snapshot, self.progress(admission, snapshot))?
        else {
            return Ok(FileHotspots::SnapshotReplaced);
        };
        if current.snapshot != status.snapshot || current.indexed_count != status.indexed_count {
            return Ok(FileHotspots::SnapshotReplaced);
        }
        let path = admission
            .repository_key()
            .to_str()
            .ok_or_else(|| invalid("hotspot repository path is not UTF-8"))?;
        let result = crate::file_hotspots::from_indexed_commits(path, &nodes, since, checkpoint)?;
        let Some(latest) =
            self.hotspot_snapshot_result(admission, snapshot, self.progress(admission, snapshot))?
        else {
            return Ok(FileHotspots::SnapshotReplaced);
        };
        if latest.snapshot != status.snapshot || latest.indexed_count != status.indexed_count {
            return Ok(FileHotspots::SnapshotReplaced);
        }
        Ok(result)
    }

    pub fn current_file_hotspots(
        &self,
        repo: &str,
        admission: &HistoryAdmission,
        since: i64,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<crate::file_hotspots::FileHotspots> {
        use crate::file_hotspots::FileHotspots;

        match self.start_history_attempt(repo.to_owned(), None, admission.clone(), false) {
            Ok(status) => self.file_hotspots(admission, &status.snapshot, since, checkpoint),
            Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::PreviousStopping }) => {
                Ok(FileHotspots::SnapshotReplaced)
            }
            Err(Error::HistoryIndexRetry {
                reason:
                    HistoryIndexRetry::WorkersBusy
                    | HistoryIndexRetry::CapacityFull
                    | HistoryIndexRetry::ReferencesChanged,
            }) => Ok(FileHotspots::IndexBuilding),
            Err(error) => Err(error),
        }
    }

    pub fn current_ownership_gaps(
        &self,
        repo: &str,
        admission: &HistoryAdmission,
        since: i64,
        provider_kind: Option<shared_types::provider::ProviderKind>,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<shared_types::repository_insights::OwnershipGaps> {
        let hotspots = match self.current_file_hotspots(repo, admission, since, checkpoint) {
            Ok(hotspots) => hotspots,
            Err(error) if error.is_repository_unavailable() => {
                return Ok(
                    shared_types::repository_insights::OwnershipGaps::RepositoryUnavailable {
                        reason: crate::ownership_gaps::UNAVAILABLE_REPOSITORY.to_owned(),
                    },
                );
            }
            Err(error) => return Err(error),
        };
        checkpoint()?;
        crate::ownership_gaps::from_hotspots(&self.db, repo, provider_kind, hotspots)
    }
    fn reserve_retiring_pin_workers<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a Entry>,
    ) -> RetiringPinWorkers<'_> {
        let reserved = entries.into_iter().map(entry_live_pin_worker_count).sum();
        self.retiring_pin_workers.fetch_add(reserved, Ordering::AcqRel);
        RetiringPinWorkers { count: &self.retiring_pin_workers, reserved }
    }

    fn register_retiring_entries<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a Entry>,
    ) -> Result<()> {
        let mut retiring =
            self.retiring.lock().map_err(|_| invalid("retired worker registry poisoned"))?;
        for entry in entries {
            *retiring.entry(entry.authority.owner.key().to_owned()).or_insert(0) += 1;
        }
        Ok(())
    }

    fn finish_retiring(&self, owner: &HistoryOwner) -> Result<()> {
        let mut retiring =
            self.retiring.lock().map_err(|_| invalid("retired worker registry poisoned"))?;
        let count = retiring
            .get_mut(owner.key())
            .ok_or_else(|| invalid("retired worker registry is inconsistent"))?;
        if *count == 0 {
            return Err(invalid("retired worker registry is inconsistent"));
        }
        *count -= 1;
        if *count == 0 {
            retiring.remove(owner.key());
        }
        self.retirement_ready.notify_all();
        Ok(())
    }

    fn wait_retiring(&self, scope: Option<&str>) -> Result<()> {
        let retiring =
            self.retiring.lock().map_err(|_| invalid("retired worker registry poisoned"))?;
        let _retiring = self
            .retirement_ready
            .wait_while(retiring, |active| {
                active.keys().any(|owner| scope.is_none_or(|scope| owner_in_scope(owner, scope)))
            })
            .map_err(|_| invalid("retired worker registry poisoned"))?;
        Ok(())
    }

    pub fn new(
        db: Arc<store::StoreHandle>,
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        runtime: tokio::runtime::Handle,
        observer: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync>,
    ) -> Self {
        let (progress_changes, _) = watch::channel(HashMap::<String, u64>::new());
        let notifier = progress_changes.clone();
        let progress: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync> =
            Arc::new(move |event| {
                let repository = event.repo_path.clone();
                let outcome = observer(event);
                advance_generation(&notifier, repository);
                outcome
            });
        Self {
            db,
            progress,
            progress_changes,
            entries: Arc::new(Mutex::new(HashMap::new())),
            pin_guards: Mutex::new(HashMap::new()),
            validated_layouts: Arc::new(Mutex::new(HashSet::new())),
            #[cfg(feature = "test-support")]
            layout_validation_reads: Arc::new(AtomicUsize::new(0)),
            hotspot_memo: Mutex::new(HashMap::new()),
            #[cfg(feature = "test-support")]
            hotspot_analyses: AtomicUsize::new(0),
            retirement_failures: Mutex::new(Vec::new()),
            retiring: Mutex::new(HashMap::new()),
            retiring_pin_workers: AtomicUsize::new(0),
            retirement_ready: Condvar::new(),
            admission_ready: Arc::new(AdmissionReady::default()),
            stopped: AtomicBool::new(false),
            scope,
            scheduler,
            runtime,
            shutdown_lock: Mutex::new(()),
        }
    }

    pub fn scheduler(&self) -> GitScheduler {
        self.scheduler.clone()
    }

    pub fn subscribe_progress(&self) -> watch::Receiver<HashMap<String, u64>> {
        self.progress_changes.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub fn layout_validation_reads_for_test(&self) -> usize {
        self.layout_validation_reads.load(Ordering::Acquire)
    }

    #[cfg(feature = "test-support")]
    pub fn hotspot_analyses_for_test(&self) -> usize {
        self.hotspot_analyses.load(Ordering::Acquire)
    }

    fn ensure_running(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(Error::HistoryIndexServiceStopped);
        }
        Ok(())
    }

    fn cancellation(&self) -> Error {
        match self.ensure_running() {
            Err(stopped) => stopped,
            Ok(()) => Error::HistoryIndexCancelled,
        }
    }

    fn accepts(&self, admission: &HistoryAdmission) -> Result<()> {
        self.ensure_running()?;
        if !Arc::ptr_eq(&self.scope, &admission.scope) {
            return Err(Error::RepositoryNotInSession { path: None });
        }
        Ok(())
    }

    fn validate(&self, admission: &HistoryAdmission) -> Result<()> {
        self.accepts(admission)?;
        admission.checkpoint()
    }

    fn pin_guard(&self, key: &str) -> Result<Arc<Mutex<()>>> {
        let mut guards =
            self.pin_guards.lock().map_err(|_| invalid("pin guard registry poisoned"))?;
        guards.retain(|_, guard| guard.strong_count() > 0);
        if let Some(guard) = guards.get(key).and_then(Weak::upgrade) {
            return Ok(guard);
        }
        let guard = Arc::new(Mutex::new(()));
        guards.insert(key.to_owned(), Arc::downgrade(&guard));
        Ok(guard)
    }

    pub fn start_admitted_history(
        &self,
        repo: String,
        filter: Option<GraphSeedFilter>,
        admission: HistoryAdmission,
        retry_failed: bool,
    ) -> Result<HistoryIndexStatus> {
        self.wait_for_admission(
            Instant::now() + HISTORY_ADMISSION_DEADLINE,
            || self.validate(&admission),
            || {
                self.start_history_attempt(
                    repo.clone(),
                    filter.clone(),
                    admission.clone(),
                    retry_failed,
                )
            },
        )
    }

    fn wait_for_admission<T>(
        &self,
        deadline: Instant,
        checkpoint: impl Fn() -> Result<()>,
        mut attempt: impl FnMut() -> Result<T>,
    ) -> Result<T> {
        let ready = &self.admission_ready;
        loop {
            checkpoint()?;
            let observed = ready.generation.load(Ordering::Acquire);
            let error = match attempt() {
                Err(error @ Error::HistoryIndexRetry { .. }) => error,
                outcome => return outcome,
            };
            let retry_at = match error {
                Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged } => {
                    deadline.min(Instant::now() + HISTORY_REFERENCE_RETRY_DELAY)
                }
                _ => deadline,
            };
            loop {
                checkpoint()?;
                let current =
                    ready.lock.lock().map_err(|_| invalid("history admission lock poisoned"))?;
                let now = Instant::now();
                if now >= deadline {
                    return Err(error);
                }
                if ready.generation.load(Ordering::Acquire) != observed || now >= retry_at {
                    break;
                }
                let _wait = ready
                    .changed
                    .wait_timeout(current, HISTORY_CANCEL_CHECK_INTERVAL.min(retry_at - now))
                    .map_err(|_| invalid("history admission lock poisoned"))?;
            }
        }
    }

    fn start_history_attempt(
        &self,
        repo: String,
        filter: Option<GraphSeedFilter>,
        admission: HistoryAdmission,
        retry_failed: bool,
    ) -> Result<HistoryIndexStatus> {
        let attempt_started = Instant::now();
        self.validate(&admission)?;
        let path = admission
            .repository_key()
            .to_str()
            .ok_or_else(|| invalid("history repository path is not UTF-8"))?;
        let canonical_repo = admission.repository_key();
        let snapshot = git_engine::capture_commit_history_snapshot_trusting(
            path,
            filter.as_ref(),
            |repository_id, identity| {
                let key = history_store_key(canonical_repo, repository_id, filter.clone())?;
                Ok(store::get_commit_index_status(&self.db, &key)?
                    .is_some_and(|status| status.snapshot == identity))
            },
            || admission.checkpoint(),
        )?;
        trace_history(SNAPSHOT_CAPTURED_EVENT, attempt_started, None);
        self.validate(&admission)?;
        self.start_snapshot(repo, filter, snapshot, admission, retry_failed)
    }

    fn start_snapshot(
        &self,
        repo: String,
        filter: Option<GraphSeedFilter>,
        snapshot: git_engine::CommitHistorySnapshot,
        admission: HistoryAdmission,
        retry_failed: bool,
    ) -> Result<HistoryIndexStatus> {
        let shutdown =
            self.shutdown_lock.lock().map_err(|_| invalid("history shutdown lock poisoned"))?;
        self.ensure_running()?;
        self.validate(&admission)?;
        let retained_admission = admission.clone();
        let preferred_pin = snapshot
            .refs()
            .tips()
            .iter()
            .find(|tip| tip.name() == "HEAD")
            .map(|tip| tip.target_oid().to_owned());
        let snapshot = Arc::new(snapshot);
        let refs = snapshot.refs().graph_refs();
        let canonical_repo = admission.repository_key().to_path_buf();
        let store_key = history_store_key(&canonical_repo, snapshot.repository_id(), filter)?;
        let pin_guard = self.pin_guard(&store_key)?;
        let pin_lock = pin_guard.lock().map_err(|_| invalid("pin eviction lock poisoned"))?;
        let live: LiveKey = (admission.owner.key().to_owned(), store_key.clone());
        let token = snapshot.identity().to_owned();
        let mut entries =
            self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        self.ensure_running()?;
        if let Some(status) = self.reclaim_or_reuse_entry(
            &entries,
            &live,
            &token,
            &store_key,
            &admission,
            retry_failed,
        )? {
            return Ok(status);
        }
        let victim = evict_for_capacity(&entries, &live)?;
        let has_retirees = entries.contains_key(&live) || victim.is_some();
        let status = match store::get_commit_index_status(&self.db, &store_key)? {
            Some(status) if status.snapshot == token => status,
            _ => {
                CommitIndexStatus { snapshot: token.clone(), indexed_count: 0, is_complete: false }
            }
        };
        let total = Arc::new(AtomicU64::new(UNKNOWN_TOTAL));
        let membership = Arc::new(Mutex::new(None));
        let initial_status = live_status(status.clone(), &total, &refs);
        let cancel = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
        let (start_gate, worker_gate) = start_gate_when_retiring(has_retirees).unzip();
        let mut entry = Entry {
            canonical_repo,
            authority: admission.clone(),
            repo,
            snapshot: token.clone(),
            refs,
            store_key: store_key.clone(),
            cancel: Arc::clone(&cancel),
            worker: None,
            finished: Arc::new(AtomicBool::new(false)),
            total: Arc::clone(&total),
            failure: Arc::clone(&failure),
            membership: Arc::clone(&membership),
            preferred_pin: preferred_pin.clone(),
            requested_pin: preferred_pin.clone(),
            pin_failure: None,
            pin_workers: HashMap::new(),
            retired_pin_workers: Vec::new(),
            pin_guard: Arc::clone(&pin_guard),
        };
        let worker = {
            let release = WorkerRelease {
                finished: Arc::clone(&entry.finished),
                ready: Arc::clone(&self.admission_ready),
                progress: self.progress_changes.clone(),
                repo: entry.repo.clone(),
            };
            let scheduler = self.scheduler.clone();
            let runtime = self.runtime.clone();
            let db = Arc::clone(&self.db);
            let progress = Arc::clone(&self.progress);
            let terminal_progress = Arc::clone(&progress);
            let event_repo = entry.repo.clone();
            let terminal_repo = event_repo.clone();
            let terminal_token = token.clone();
            let terminal_total = Arc::clone(&total);
            let terminal_indexed = status.indexed_count;
            let terminal_complete = status.is_complete;
            let worker_membership = Arc::clone(&membership);
            let worker_entries = Arc::clone(&self.entries);
            let worker_guard = Arc::clone(&pin_guard);
            let worker_key = store_key;
            let validated_layouts = Arc::clone(&self.validated_layouts);
            #[cfg(feature = "test-support")]
            let layout_validation_reads = Arc::clone(&self.layout_validation_reads);
            std::thread::Builder::new()
                .name("history-index".into())
                .spawn(move || {
                    let _release = release;
                    if let Some(worker_gate) = worker_gate {
                        if let Ok(never) = worker_gate.recv() {
                            match never {}
                        }
                        if cancel.load(Ordering::Acquire) {
                            return;
                        }
                    }
                    let worker_cancel = Arc::clone(&cancel);
                    let spawned = Instant::now();
                    let operation_cancel = Arc::clone(&cancel);
                    let worker_failure = Arc::clone(&failure);
                    let index_work = IndexWork {
                        spawned,
                        snapshot,
                        db,
                        progress,
                        event_repo,
                        worker_membership,
                        worker_entries,
                        worker_guard,
                        worker_key: worker_key.clone(),
                        validated_layouts: Arc::clone(&validated_layouts),
                        #[cfg(feature = "test-support")]
                        layout_validation_reads,
                        token,
                        cancel,
                        total,
                        preferred_pin,
                        worker_failure,
                    };
                    let work = move |admission: &HistoryAdmission, context: &JobContext| {
                        index_snapshot(index_work, admission, context)
                    };
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let operation = async move {
                            run_history_operation(
                                &scheduler,
                                GitOperationKind::IndexBuild,
                                admission,
                                &operation_cancel,
                                work,
                            )
                            .await
                        };
                        drive_history_operation(&runtime, operation)
                    }));
                    let mut error = match outcome {
                        Ok(Some(Ok(()))) => None,
                        Ok(Some(Err(error))) => Some(error),
                        Ok(None) => return,
                        Err(_) => Some(invalid(HISTORY_WORKER_PANICKED)),
                    };
                    if error.is_some()
                        && let Err(validation_error) = validated_layouts
                            .lock()
                            .map_err(|_| invalid("history layout validation lock poisoned"))
                            .map(|mut validated| {
                                validated.remove(&worker_key);
                            })
                    {
                        error = Some(validation_error);
                    }
                    if let Some(error) = error {
                        let cancelled = worker_cancel.load(Ordering::Acquire);
                        let total_count = terminal_total.load(Ordering::Acquire);
                        let terminal = IndexProgress {
                            repo_path: terminal_repo,
                            snapshot: terminal_token,
                            indexed_count: terminal_indexed,
                            is_complete: terminal_complete,
                            total_count: (total_count != UNKNOWN_TOTAL).then_some(total_count),
                            activity_indexed_count: 0,
                            line_indexed_count: 0,
                            activity_complete: false,
                            activity_cancelled: cancelled,
                            activity_failure: (!cancelled).then(|| error.to_string()),
                            activity_failure_code: (!cancelled).then(|| error.code().to_owned()),
                        };
                        let error = if cancelled {
                            error
                        } else {
                            match terminal_progress(terminal) {
                                Ok(()) => error,
                                Err(report_error)
                                    if report_error.to_string() == error.to_string() =>
                                {
                                    error
                                }
                                Err(report_error) => invalid(format!("{error}; {report_error}")),
                            }
                        };
                        worker_cancel.store(true, Ordering::Release);
                        match failure.lock() {
                            Ok(mut slot) => *slot = Some(error),
                            Err(poisoned) => {
                                *poisoned.into_inner() = Some(error);
                            }
                        }
                    }
                })
                .map_err(|error| invalid(error.to_string()))?
        };
        if has_retirees {
            let to_retire = entries
                .get(&live)
                .into_iter()
                .chain(victim.as_ref().and_then(|key| entries.get(key)));
            if let Err(error) = self.register_retiring_entries(to_retire) {
                entry.cancel.store(true, Ordering::Release);
                drop(start_gate);
                if let Err(join_error) = cancel_and_join_unregistered_worker(&entry.cancel, worker)
                {
                    return Err(invalid(format!("{error}; {join_error}")));
                }
                return Err(error);
            }
        }
        let retiring_pin_workers = self.reserve_retiring_pin_workers(
            entries.get(&live).into_iter().chain(victim.as_ref().and_then(|key| entries.get(key))),
        );
        entry.worker = Some(worker);
        let mut retired = Vec::new();
        if let Some(old) = entries.remove(&live) {
            old.cancel.store(true, Ordering::Release);
            retired.push(old);
        }
        if let Some(victim) = victim
            && let Some(old) = entries.remove(&victim)
        {
            old.cancel.store(true, Ordering::Release);
            retired.push(old);
        }
        let replacement_cancel = Arc::clone(&entry.cancel);
        entries.insert(live, entry);
        drop(entries);
        drop(shutdown);
        drop(pin_lock);
        let mut history_failure = None;
        let mut retirement_errors = Vec::new();
        for mut old in retired {
            if let Some(worker) = old.worker.take()
                && worker.join().is_err()
            {
                history_failure = Some("retired history worker panicked");
            }
            if let Err(error) = join_pin_workers(&mut old) {
                retirement_errors.push(error);
            }
            if let Err(error) = self.finish_retiring(&old.authority.owner) {
                retirement_errors.push(error);
            }
        }
        drop(retiring_pin_workers);
        let retirement_result = settle(retirement_errors);
        if retirement_result.is_err() || history_failure.is_some() {
            replacement_cancel.store(true, Ordering::Release);
        }
        drop(start_gate);
        retirement_result?;
        if let Some(message) = history_failure {
            return Err(invalid(message));
        }
        self.validate(&retained_admission)?;
        Ok(initial_status)
    }

    fn reclaim_or_reuse_entry(
        &self,
        entries: &HashMap<LiveKey, Entry>,
        live: &LiveKey,
        token: &str,
        store_key: &str,
        admission: &HistoryAdmission,
        retry_failed: bool,
    ) -> Result<Option<HistoryIndexStatus>> {
        if let Some(entry) = entries.get(live) {
            let finished = entry.finished.load(Ordering::Acquire);
            let failure =
                entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?;
            let failed = failure.is_some();
            if entry.snapshot == token
                && (!retry_failed || !finished)
                && let Some(error) = failure.as_ref()
            {
                return Err(error.clone());
            }
            entry.authority.checkpoint()?;
            if entry.snapshot == token && !failed && !entry.cancel.load(Ordering::Acquire) {
                if let Some(status) = store::get_commit_index_status(&self.db, store_key)?
                    && status.snapshot == token
                {
                    self.validate(admission)?;
                    return Ok(Some(live_status(status, &entry.total, &entry.refs)));
                }
                if !finished {
                    self.validate(admission)?;
                    return Ok(Some(live_status(
                        CommitIndexStatus {
                            snapshot: token.to_owned(),
                            indexed_count: 0,
                            is_complete: false,
                        },
                        &entry.total,
                        &entry.refs,
                    )));
                }
            }
            entry.cancel.store(true, Ordering::Release);
            if !finished {
                return Err(Error::HistoryIndexRetry {
                    reason: HistoryIndexRetry::PreviousStopping,
                });
            }
        }
        Ok(None)
    }

    pub fn progress(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
    ) -> Result<HistoryIndexStatus> {
        self.ensure_running()?;
        self.validate(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let entry = owned_entry(&entries, admission, &canonical_repo, snapshot)?;
        entry.authority.checkpoint()?;
        if let Some(error) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(error.clone());
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(self.cancellation());
        }
        let status = match store::get_commit_index_status(&self.db, &entry.store_key)? {
            Some(status) if status.snapshot == snapshot => status,
            _ if !entry.finished.load(Ordering::Acquire) => CommitIndexStatus {
                snapshot: snapshot.to_owned(),
                indexed_count: 0,
                is_complete: false,
            },
            _ => return Err(invalid("history snapshot metadata missing; reload history")),
        };
        self.validate(admission)?;
        entry.authority.checkpoint()?;
        Ok(live_status(status, &entry.total, &entry.refs))
    }

    pub fn activity(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        query: &ActivityQuery,
    ) -> Result<RepositoryActivity> {
        crate::repository_insights::validate_query(query)?;
        let status = self.progress(admission, snapshot)?;
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let entry = owned_entry(&entries, admission, admission.repository_key(), snapshot)?;
        entry.authority.checkpoint()?;
        let building = !entry.finished.load(Ordering::Acquire);
        let cached = store::get_repository_activity_days(
            &self.db,
            &entry.store_key,
            snapshot,
            query.from_day,
            query.through_day,
        )?;
        let Some((coverage, days)) = cached else {
            return Ok(if building {
                RepositoryActivity::Building
            } else {
                RepositoryActivity::Unavailable { reason: ActivityUnavailableReason::Cache }
            });
        };
        if coverage.indexed_count > status.indexed_count {
            return Ok(if building {
                RepositoryActivity::Building
            } else {
                RepositoryActivity::Unavailable { reason: ActivityUnavailableReason::Cache }
            });
        }
        let matches = query
            .selection
            .as_ref()
            .map(|selection| {
                store::get_repository_activity_commits(
                    &self.db,
                    &entry.store_key,
                    snapshot,
                    selection,
                )
            })
            .transpose()?
            .flatten();
        if query.selection.is_some() && matches.is_none() {
            return Ok(if building {
                RepositoryActivity::Building
            } else {
                RepositoryActivity::Unavailable { reason: ActivityUnavailableReason::Cache }
            });
        }
        crate::repository_insights::summarize(
            crate::repository_insights::ActivityCoverage {
                snapshot: status.snapshot,
                indexed_count: coverage.indexed_count,
                is_complete: status.is_complete
                    && coverage.counts_complete
                    && coverage.lines_complete
                    && coverage.indexed_count == status.indexed_count
                    && coverage.line_indexed_count == coverage.indexed_count,
                counts_complete: coverage.counts_complete
                    && coverage.indexed_count == status.indexed_count,
                line_indexed_count: coverage.line_indexed_count,
                lines_complete: coverage.lines_complete
                    && coverage.line_indexed_count == coverage.indexed_count,
            },
            query,
            &days,
            matches,
        )
    }

    pub fn message_insights_sample(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        staged_paths: Vec<String>,
    ) -> Result<MessageInsightsSample> {
        let progress = self.progress(admission, snapshot)?;
        let count = progress.indexed_count.min(u64::from(SAMPLE_LIMIT)) as u32;
        let sample = if count == 0 {
            sample(&[], staged_paths, progress.is_complete)
        } else {
            let range = self.range(admission, snapshot, 0, count, None)?;
            sample(&range.nodes, staged_paths, progress.is_complete)
        };
        Ok(sample)
    }

    pub fn range(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        start: u64,
        count: u32,
        pinned_sha: Option<&str>,
    ) -> Result<CommitRange> {
        if let Some(sha) = pinned_sha
            && !crate::graph_layout::valid_pinned_sha(sha)
        {
            return Err(invalid("pinned commit is not an object id"));
        }
        let mut entries =
            self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        self.accepts(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
        let own_key =
            owned_entry(&entries, admission, &canonical_repo, snapshot)?.store_key.clone();
        let live_pin_workers =
            live_pin_worker_count(&entries) + self.retiring_pin_workers.load(Ordering::Acquire);
        let shared_pin_worker = pinned_sha.is_some_and(|pin| {
            entries.values().any(|other| {
                other.store_key == own_key
                    && other.snapshot == snapshot
                    && other.pin_workers.get(pin).is_some_and(|worker| !worker.handle.is_finished())
            })
        });
        let entry = entries
            .values_mut()
            .find(|entry| {
                entry.authority.owner == admission.owner
                    && entry.canonical_repo == canonical_repo
                    && entry.snapshot == snapshot
            })
            .ok_or(Error::HistorySnapshotExpired)?;
        let retired = reap_retired_pin_workers(entry);
        if !retired.is_empty() {
            retain_retirement_failures(&self.retirement_failures, &entry.authority.owner, retired)?;
        }
        entry.authority.checkpoint()?;
        if let Some(error) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(error.clone());
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(self.cancellation());
        }
        let pin_changed = pinned_sha.is_some_and(|pin| entry.requested_pin.as_deref() != Some(pin));
        if let Some(pin) = pinned_sha.filter(|_| pin_changed) {
            let _pin_guard = match entry.pin_guard.try_lock() {
                Ok(guard) => guard,
                Err(TryLockError::WouldBlock) => {
                    let mut pending = store::get_commit_range(
                        &self.db,
                        &entry.store_key,
                        snapshot,
                        start,
                        count,
                    )?;
                    pending.nodes.clear();
                    pending.layout.clear();
                    pending.layout_pending = true;
                    return Ok(pending);
                }
                Err(TryLockError::Poisoned(_)) => {
                    return Err(invalid("pin eviction lock poisoned"));
                }
            };
            for (_, worker) in entry.pin_workers.drain() {
                worker.cancel.store(true, Ordering::Release);
                entry.retired_pin_workers.push(worker);
            }
            entry.requested_pin = Some(pin.to_owned());
            entry.pin_failure = None;
        }
        let range = match pinned_sha {
            None => store::get_commit_range(&self.db, &entry.store_key, snapshot, start, count)?,
            Some(pin) => {
                if let Some((_, error)) =
                    entry.pin_failure.as_ref().filter(|(failed_pin, _)| failed_pin.as_str() == pin)
                {
                    return Err(error.clone());
                }
                let status = store::get_commit_index_status(&self.db, &entry.store_key)?
                    .ok_or_else(|| invalid("history snapshot metadata missing"))?;
                if status.snapshot != snapshot {
                    return Err(Error::HistorySnapshotExpired);
                }
                let mut covered =
                    store::get_pinned_layout_coverage(&self.db, &entry.store_key, snapshot, pin)?;
                if entry.pin_workers.get(pin).is_some_and(|worker| worker.handle.is_finished()) {
                    let worker = entry
                        .pin_workers
                        .remove(pin)
                        .ok_or_else(|| invalid("pinned layout worker disappeared"))?;
                    match worker.handle.join() {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            entry.pin_failure = Some((pin.to_owned(), error.clone()));
                            return Err(error);
                        }
                        Err(_) => return Err(invalid("pinned layout worker panicked")),
                    }
                    covered = store::get_pinned_layout_coverage(
                        &self.db,
                        &entry.store_key,
                        snapshot,
                        pin,
                    )?;
                }
                if covered < status.indexed_count || pin_changed {
                    let head_running = entry.preferred_pin.as_deref() == Some(pin)
                        && !entry.finished.load(Ordering::Acquire);
                    if !shared_pin_worker && !entry.pin_workers.contains_key(pin) {
                        if live_pin_workers >= MAX_PIN_LAYOUT_WORKERS {
                            return Err(invalid(PIN_LAYOUT_WORKER_CAPACITY));
                        }
                        let pin_cancel = Arc::new(AtomicBool::new(false));
                        let job = PinLayoutJob {
                            db: Arc::clone(&self.db),
                            entries: Arc::clone(&self.entries),
                            guard: Arc::clone(&entry.pin_guard),
                            membership: Arc::clone(&entry.membership),
                            key: entry.store_key.clone(),
                            token: entry.snapshot.clone(),
                            pin: pin.to_owned(),
                            cancel: Arc::clone(&entry.cancel),
                            pin_cancel: Arc::clone(&pin_cancel),
                            failure: Arc::clone(&entry.failure),
                            maintenance_only: head_running,
                        };
                        let authority = entry.authority.clone();
                        let worker = std::thread::Builder::new()
                            .name("history-pin-layout".into())
                            .spawn(move || finish_pin_job(&job, &authority))
                            .map_err(|error| invalid(error.to_string()))?;
                        entry.pin_workers.insert(
                            pin.to_owned(),
                            PinWorker { cancel: pin_cancel, handle: worker },
                        );
                    }
                }
                store::get_commit_range_with_pin(
                    &self.db,
                    &entry.store_key,
                    snapshot,
                    start,
                    count,
                    pin,
                )?
            }
        };
        Ok(range)
    }

    fn insights_key(&self, admission: &HistoryAdmission, snapshot: &str) -> Result<String> {
        self.validate(admission)?;
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let entry = owned_entry(&entries, admission, admission.repository_key(), snapshot)?;
        entry.authority.checkpoint()?;
        if let Some(error) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(error.clone());
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(self.cancellation());
        }
        Ok(entry.store_key.clone())
    }

    fn check_insights_snapshot(&self, key: &str, snapshot: &str, indexed_count: u64) -> Result<()> {
        let status = store::get_commit_index_status(&self.db, key)?
            .ok_or_else(|| invalid("history insight index is unavailable"))?;
        if status.snapshot != snapshot || status.indexed_count != indexed_count {
            return Err(invalid("history insight snapshot changed; reload history"));
        }
        Ok(())
    }

    pub fn graph_date_map(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
    ) -> Result<GraphDateMap> {
        let key = self.insights_key(admission, snapshot)?;
        let map = store::graph_date_map(&self.db, &key, snapshot)?;
        self.check_insights_snapshot(&key, snapshot, map.indexed_count)?;
        self.validate(admission)?;
        admission.checkpoint()?;
        Ok(map)
    }

    pub fn graph_date_selection(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        from_timestamp: i64,
        to_timestamp: i64,
    ) -> Result<GraphDateSelection> {
        let key = self.insights_key(admission, snapshot)?;
        let selection =
            store::graph_date_selection(&self.db, &key, snapshot, from_timestamp, to_timestamp)?;
        self.check_insights_snapshot(&key, snapshot, selection.indexed_count)?;
        self.validate(admission)?;
        admission.checkpoint()?;
        Ok(selection)
    }

    pub fn graph_heat_range(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        start: u64,
        count: u32,
        metric: GraphHeatMetric,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<GraphHeatRange> {
        if count == 0 || count > GRAPH_HEAT_RANGE_LIMIT {
            return Err(invalid("commit heat range size is invalid"));
        }
        let key = self.insights_key(admission, snapshot)?;
        let range = store::get_commit_range(&self.db, &key, snapshot, start, count)?;
        let indexed_count = range.indexed_count;
        let mut missing = Vec::new();
        let mut values = Vec::with_capacity(range.nodes.len());
        for node in &range.nodes {
            checkpoint()?;
            admission.checkpoint()?;
            let cached = store::get_commit_heat(&self.db, &key, &node.sha)?;
            if cached.is_none() {
                missing.push(node.sha.clone());
            }
            values.push(cached);
        }
        if !missing.is_empty() {
            let repo_path = admission
                .repository_key()
                .to_str()
                .ok_or_else(|| invalid("history repository path is not UTF-8"))?;
            let computed = git_engine::commit_heat_batch(repo_path, &missing, checkpoint)?;
            let entries = missing
                .into_iter()
                .zip(computed)
                .map(|(sha, heat)| {
                    (
                        sha,
                        store::CachedCommitHeat {
                            files_changed: heat.files_changed,
                            churn: heat.churn,
                        },
                    )
                })
                .collect::<Vec<_>>();
            self.validate(admission)?;
            admission.checkpoint()?;
            store::put_commit_heat(&self.db, &key, &entries)?;
            let by_sha = entries.into_iter().collect::<HashMap<_, _>>();
            for (node, value) in range.nodes.iter().zip(&mut values) {
                if value.is_none() {
                    *value = by_sha.get(&node.sha).copied();
                }
            }
        }
        let points = values
            .into_iter()
            .enumerate()
            .map(|(offset, heat)| {
                let heat = heat.ok_or_else(|| invalid("commit heat cache entry is missing"))?;
                let position = start
                    .checked_add(offset as u64)
                    .ok_or_else(|| invalid("commit heat position overflow"))?;
                let value = match metric {
                    GraphHeatMetric::Churn => heat.churn,
                    GraphHeatMetric::FilesChanged => heat.files_changed,
                };
                Ok(GraphHeatPoint { position, value })
            })
            .collect::<Result<Vec<_>>>()?;
        self.check_insights_snapshot(&key, snapshot, indexed_count)?;
        self.validate(admission)?;
        admission.checkpoint()?;
        checkpoint()?;
        Ok(GraphHeatRange { snapshot: snapshot.to_owned(), start, metric, points })
    }

    pub fn position<C>(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        sha: &str,
        mut checkpoint: C,
    ) -> Result<Option<u64>>
    where
        C: FnMut() -> Result<()>,
    {
        self.accepts(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
        let (key, cancel, authority) = {
            let entries =
                self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
            let entry = owned_entry(&entries, admission, &canonical_repo, snapshot)?;
            if let Some(error) =
                entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
            {
                return Err(error.clone());
            }
            (entry.store_key.clone(), Arc::clone(&entry.cancel), entry.authority.clone())
        };
        let position = match store::get_commit_position(&self.db, &key, snapshot, sha)? {
            store::CommitPosition::Found(position) => Some(position),
            store::CommitPosition::Absent | store::CommitPosition::NotReady => None,
        };
        if cancel.load(Ordering::Acquire) {
            return Err(self.cancellation());
        }
        authority.checkpoint()?;
        checkpoint()?;
        Ok(position)
    }

    pub fn cancel_owner_scope(&self, scope: &str) {
        let entries = match self.entries.lock() {
            Ok(entries) => entries,
            Err(poisoned) => poisoned.into_inner(),
        };
        for entry in entries.values() {
            if owner_in_scope(entry.authority.owner.key(), scope) {
                entry.cancel.store(true, Ordering::Release);
            }
        }
    }

    pub fn stop_owner_scope(&self, scope: &str) -> Result<()> {
        let shutdown =
            self.shutdown_lock.lock().map_err(|_| invalid("history shutdown lock poisoned"))?;
        self.cancel_owner_scope(scope);
        let (stopped, retiring_pin_workers) = {
            let mut entries =
                self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
            let owned: Vec<LiveKey> = entries
                .iter()
                .filter(|(_, entry)| owner_in_scope(entry.authority.owner.key(), scope))
                .map(|(key, _)| key.clone())
                .collect();
            self.register_retiring_entries(
                entries.values().filter(|entry| owner_in_scope(entry.authority.owner.key(), scope)),
            )?;
            let retiring_pin_workers = self.reserve_retiring_pin_workers(
                entries.values().filter(|entry| owner_in_scope(entry.authority.owner.key(), scope)),
            );
            let mut removed = Vec::with_capacity(owned.len());
            for key in owned {
                removed.push(
                    entries
                        .remove(&key)
                        .ok_or_else(|| invalid("history index registry is inconsistent"))?,
                );
            }
            (removed, retiring_pin_workers)
        };
        drop(shutdown);
        let mut failures = Vec::new();
        for mut entry in stopped {
            if let Some(worker) = entry.worker.take()
                && worker.join().is_err()
            {
                failures.push(invalid("history worker panicked during owner shutdown"));
            }
            if let Err(error) = join_pin_workers(&mut entry) {
                failures.push(error);
            }
            self.finish_retiring(&entry.authority.owner)?;
        }
        drop(retiring_pin_workers);
        self.wait_retiring(Some(scope))?;
        self.retirement_failures
            .lock()
            .map_err(|_| invalid("retired pin failure lock poisoned"))?
            .retain(|(owner, error)| {
                if owner_in_scope(owner.key(), scope) {
                    failures.push(error.clone());
                    false
                } else {
                    true
                }
            });
        settle(failures)
    }

    pub fn shutdown(&self) -> Result<()> {
        let shutdown =
            self.shutdown_lock.lock().map_err(|_| invalid("history shutdown lock poisoned"))?;
        self.stopped.store(true, Ordering::Release);
        let mut failures = Vec::new();
        let (entries, retiring_pin_workers) = match self.entries.lock() {
            Ok(mut entries) => {
                self.register_retiring_entries(entries.values())?;
                let retiring_pin_workers = self.reserve_retiring_pin_workers(entries.values());
                (std::mem::take(&mut *entries), retiring_pin_workers)
            }
            Err(poisoned) => {
                failures.push(invalid("history index lock poisoned"));
                let mut entries = poisoned.into_inner();
                self.register_retiring_entries(entries.values())?;
                let retiring_pin_workers = self.reserve_retiring_pin_workers(entries.values());
                (std::mem::take(&mut *entries), retiring_pin_workers)
            }
        };
        for entry in entries.values() {
            entry.cancel.store(true, Ordering::Release);
        }
        drop(shutdown);
        for (_, mut entry) in entries {
            if let Some(worker) = entry.worker.take()
                && worker.join().is_err()
            {
                failures.push(invalid("history worker panicked during shutdown"));
            }
            if let Err(error) = join_pin_workers(&mut entry) {
                failures.push(error);
            }
            self.finish_retiring(&entry.authority.owner)?;
        }
        drop(retiring_pin_workers);
        self.wait_retiring(None)?;
        failures.extend(
            self.retirement_failures
                .lock()
                .map_err(|_| invalid("retired pin failure lock poisoned"))?
                .drain(..)
                .map(|(_, error)| error),
        );
        settle(failures)
    }
}

impl Drop for HistoryIndexService {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            eprintln!("history index shutdown failed: {error}");
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/history_index.rs"]
mod tests;
