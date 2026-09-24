use std::collections::{HashMap, HashSet};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Condvar, Mutex, TryLockError, Weak,
};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use shared_errors::{Error, Result};
use shared_types::{CommitIndexStatus, CommitRange, GraphSeedFilter, HistoryIndexStatus};

const UNKNOWN_TOTAL: u64 = u64::MAX;
const MAX_INDEXERS: usize = 1;
const PIN_COVERAGE_POLL: Duration = Duration::from_millis(25);
const MAX_ENTRIES: usize = 16;
const BATCH_SIZE: usize = 256;
const GRANT_CHECK_INTERVAL: usize = 1_024;
const INDEX_STOPPED: &str = "history indexing was cancelled";
const OWNER_BYTES: usize = 512;
const LOCAL_OWNER: &str = "gitvane:in-process";
const OWNER_INVALID: &str = "history index owner is invalid";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexProgress {
    pub repo_path: String,
    pub snapshot: String,
    pub indexed_count: u64,
    pub is_complete: bool,
    pub total_count: Option<u64>,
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
    pub fn repository_key(&self) -> &std::path::Path {
        self.admission.canonical()
    }
    pub fn checkpoint(&self) -> Result<()> {
        self.scope.validate_repository_admission(&self.admission)
    }
}
async fn run_history_operation<F>(
    scheduler: &GitScheduler,
    kind: GitOperationKind,
    admission: HistoryAdmission,
    operation: F,
) -> Result<()>
where
    F: FnOnce(&HistoryAdmission, &JobContext) -> Result<()> + Send + 'static,
{
    scheduler
        .run(kind, Some(admission.admission.common().to_path_buf()), None, move |context| {
            context.checkpoint()?;
            admission.checkpoint()?;
            operation(&admission, &context)?;
            admission.checkpoint()?;
            context.checkpoint()
        })
        .await
}

struct Entry {
    canonical_repo: std::path::PathBuf,
    authority: HistoryAdmission,
    repo: String,
    snapshot: String,
    store_key: String,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    total: Arc<AtomicU64>,
    failure: Arc<Mutex<Option<String>>>,
    membership: Arc<Mutex<Option<Arc<HashSet<String>>>>>,
    preferred_pin: Option<String>,
    requested_pin: Option<String>,
    pin_failure: Option<(String, String)>,
    pin_workers: HashMap<String, PinWorker>,
    retired_pin_workers: Vec<PinWorker>,
    pin_guard: Arc<Mutex<()>>,
}

struct PinWorker {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<Result<()>>,
}

struct StartGate(Arc<AtomicBool>);

impl StartGate {
    fn when_retiring(has_retirees: bool) -> Option<Self> {
        has_retirees.then(|| Self(Arc::new(AtomicBool::new(false))))
    }
}

impl Drop for StartGate {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

type LiveKey = (String, String);

pub struct HistoryIndexService {
    db: Arc<store::StoreHandle>,
    progress: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync>,
    entries: Arc<Mutex<HashMap<LiveKey, Entry>>>,
    pin_guards: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    retirement_failures: Mutex<Vec<(HistoryOwner, String)>>,
    retiring: Mutex<HashMap<String, usize>>,
    retirement_ready: Condvar,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    runtime: tokio::runtime::Handle,
    shutdown_lock: Mutex<()>,
    stopped: AtomicBool,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn live_status(status: CommitIndexStatus, total: &AtomicU64) -> HistoryIndexStatus {
    let known = total.load(Ordering::Acquire);
    HistoryIndexStatus {
        snapshot: status.snapshot,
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
        .ok_or_else(|| invalid("history snapshot expired; reload history"))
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
            Ok(Err(Error::Validation { reason })) if reason == INDEX_STOPPED => {}
            Ok(Err(error)) => failures.push(error.to_string()),
            Err(_) => failures.push("pinned layout worker panicked".to_owned()),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(invalid(failures.join("; ")))
    }
}

fn cancel_and_join_unregistered_worker(cancel: &AtomicBool, worker: JoinHandle<()>) -> Result<()> {
    cancel.store(true, Ordering::Release);
    worker.join().map_err(|_| invalid("replacement history worker panicked while cancelling"))
}

fn reap_retired_pin_workers(entry: &mut Entry) -> Vec<String> {
    let mut running = Vec::new();
    let mut failures = Vec::new();
    for worker in entry.retired_pin_workers.drain(..) {
        if !worker.handle.is_finished() {
            running.push(worker);
            continue;
        }
        match worker.handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(Error::Validation { reason })) if reason == INDEX_STOPPED => {}
            Ok(Err(error)) => failures.push(error.to_string()),
            Err(_) => failures.push("pinned layout worker panicked".to_owned()),
        }
    }
    entry.retired_pin_workers = running;
    failures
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
            return Err(invalid(INDEX_STOPPED));
        }
        context.checkpoint()?;
        admission.checkpoint()?;
        if !store::cleanup_commit_index_batch(db, key, snapshot)? {
            return Ok(());
        }
        std::thread::yield_now();
    }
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
    failure: Arc<Mutex<Option<String>>>,
    maintenance_only: bool,
}

fn pin_checkpoint(job: &PinLayoutJob, admission: &HistoryAdmission) -> Result<()> {
    admission.checkpoint()?;
    if job.cancel.load(Ordering::Acquire) || job.pin_cancel.load(Ordering::Acquire) {
        return Err(invalid(INDEX_STOPPED));
    }
    if let Some(message) =
        job.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
    {
        return Err(invalid(message.clone()));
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
            let _guard = loop {
                match job.guard.try_lock() {
                    Ok(guard) => break guard,
                    Err(TryLockError::WouldBlock) => {
                        pin_checkpoint(job, admission)?;
                        std::thread::sleep(PIN_COVERAGE_POLL);
                    }
                    Err(TryLockError::Poisoned(_)) => {
                        return Err(invalid("pin eviction lock poisoned"));
                    }
                }
            };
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
    let _guard = loop {
        match job.guard.try_lock() {
            Ok(guard) => break guard,
            Err(TryLockError::WouldBlock) => {
                pin_checkpoint(job, admission)?;
                std::thread::sleep(PIN_COVERAGE_POLL);
            }
            Err(TryLockError::Poisoned(_)) => {
                return Err(invalid("pin eviction lock poisoned"));
            }
        }
    };
    pin_checkpoint(job, admission)?;
    let protected = {
        let entries = loop {
            match job.entries.try_lock() {
                Ok(entries) => break entries,
                Err(TryLockError::WouldBlock) => {
                    pin_checkpoint(job, admission)?;
                    std::thread::sleep(PIN_COVERAGE_POLL);
                }
                Err(TryLockError::Poisoned(_)) => {
                    return Err(invalid("history index lock poisoned"));
                }
            }
        };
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

impl HistoryIndexService {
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
                active.keys().any(|owner| scope.is_none_or(|scope| owner.starts_with(scope)))
            })
            .map_err(|_| invalid("retired worker registry poisoned"))?;
        Ok(())
    }

    pub fn new(
        db: Arc<store::StoreHandle>,
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        runtime: tokio::runtime::Handle,
        progress: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync>,
    ) -> Self {
        Self {
            db,
            progress,
            entries: Arc::new(Mutex::new(HashMap::new())),
            pin_guards: Mutex::new(HashMap::new()),
            retirement_failures: Mutex::new(Vec::new()),
            retiring: Mutex::new(HashMap::new()),
            retirement_ready: Condvar::new(),
            stopped: AtomicBool::new(false),
            scope,
            scheduler,
            runtime,
            shutdown_lock: Mutex::new(()),
        }
    }

    fn validate(&self, admission: &HistoryAdmission) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        if !Arc::ptr_eq(&self.scope, &admission.scope) {
            return Err(Error::RepositoryNotInSession { path: None });
        }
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
        self.validate(&admission)?;
        let path = admission
            .repository_key()
            .to_str()
            .ok_or_else(|| invalid("history repository path is not UTF-8"))?;
        let snapshot = git_engine::capture_commit_history_snapshot(path, filter.as_ref(), || {
            admission.checkpoint()
        })?;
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
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        self.validate(&admission)?;
        let retained_admission = admission.clone();
        let preferred_pin = snapshot
            .refs()
            .tips()
            .iter()
            .find(|tip| tip.name() == "HEAD")
            .map(|tip| tip.target_oid().to_owned());
        let snapshot = Arc::new(snapshot);
        let canonical_repo = admission.repository_key().to_path_buf();
        let mut normalized_filter = match filter {
            Some(filter) => filter,
            None => GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: None },
        };
        normalized_filter.hidden_refs.sort();
        normalized_filter.hidden_refs.dedup();
        let identity =
            serde_json::to_vec(&(&canonical_repo, snapshot.repository_id(), normalized_filter))
                .map_err(|error| invalid(error.to_string()))?;
        let store_key = store::commit_index_identity(&identity);
        let pin_guard = self.pin_guard(&store_key)?;
        let pin_lock = pin_guard.lock().map_err(|_| invalid("pin eviction lock poisoned"))?;
        let live: LiveKey = (admission.owner.key().to_owned(), store_key.clone());
        let token = snapshot.identity().to_owned();
        let mut entries =
            self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        if let Some(entry) = entries.get(&live) {
            let finished = entry.worker.as_ref().is_none_or(JoinHandle::is_finished);
            let failure =
                entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?;
            let failed = failure.is_some();
            if entry.snapshot == token && (!retry_failed || !finished) {
                if let Some(message) = failure.as_ref() {
                    return Err(invalid(message.clone()));
                }
            }
            let authority_live = entry.authority.checkpoint().is_ok();
            if entry.snapshot == token
                && authority_live
                && !failed
                && !entry.cancel.load(Ordering::Acquire)
            {
                if let Some(status) = store::get_commit_index_status(&self.db, &store_key)? {
                    if status.snapshot == token {
                        self.validate(&admission)?;
                        return Ok(live_status(status, &entry.total));
                    }
                }
                if !finished {
                    self.validate(&admission)?;
                    return Ok(live_status(
                        CommitIndexStatus { snapshot: token, indexed_count: 0, is_complete: false },
                        &entry.total,
                    ));
                }
            }
            entry.cancel.store(true, Ordering::Release);
            if !finished {
                return Err(invalid("previous history index is stopping; retry shortly"));
            }
        }
        let active = entries
            .iter()
            .filter(|(key, entry)| {
                *key != &live && entry.worker.as_ref().is_some_and(|worker| !worker.is_finished())
            })
            .count();
        if active >= MAX_INDEXERS {
            return Err(invalid("history index workers are busy; retry shortly"));
        }
        let victim = if entries.len() >= MAX_ENTRIES && !entries.contains_key(&live) {
            Some(
                entries
                    .iter()
                    .find(|(_, entry)| entry.worker.as_ref().is_none_or(JoinHandle::is_finished))
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| invalid("history index capacity is full; retry shortly"))?,
            )
        } else {
            None
        };
        let has_retirees = entries.contains_key(&live) || victim.is_some();
        let status = match store::get_commit_index_status(&self.db, &store_key)? {
            Some(status) if status.snapshot == token => status,
            _ => {
                CommitIndexStatus { snapshot: token.clone(), indexed_count: 0, is_complete: false }
            }
        };
        let total = Arc::new(AtomicU64::new(UNKNOWN_TOTAL));
        let membership = Arc::new(Mutex::new(None));
        let initial_status = live_status(status.clone(), &total);
        let cancel = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
        let start_gate = StartGate::when_retiring(has_retirees);
        let mut entry = Entry {
            canonical_repo,
            authority: admission.clone(),
            repo,
            snapshot: token.clone(),
            store_key: store_key.clone(),
            cancel: Arc::clone(&cancel),
            worker: None,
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
        {
            let scheduler = self.scheduler.clone();
            let runtime = self.runtime.clone();
            let db = Arc::clone(&self.db);
            let progress = Arc::clone(&self.progress);
            let event_repo = entry.repo.clone();
            let worker_membership = Arc::clone(&membership);
            let worker_entries = Arc::clone(&self.entries);
            let worker_guard = Arc::clone(&pin_guard);
            let worker_gate = start_gate.as_ref().map(|gate| Arc::clone(&gate.0));
            let worker_key = store_key;
            let worker = std::thread::Builder::new()
                .name("history-index".into())
                .spawn(move || {
                    if let Some(worker_gate) = worker_gate {
                        while !worker_gate.load(Ordering::Acquire) {
                            if cancel.load(Ordering::Acquire) {
                                return;
                            }
                            std::thread::sleep(PIN_COVERAGE_POLL);
                        }
                    }
                    let checkpoints = std::sync::atomic::AtomicUsize::new(0);
                    let worker_cancel = Arc::clone(&cancel);
                    let worker_failure = Arc::clone(&failure);
                    let work = move |admission: &HistoryAdmission,
                                     context: &JobContext|
                          -> Result<()> {
                        context.checkpoint()?;
                        admission.checkpoint()?;
                        if cancel.load(Ordering::Acquire) {
                            return Err(invalid(INDEX_STOPPED));
                        }
                        if let Some(pin) = preferred_pin.as_deref() {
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
                        } else {
                            let _guard = worker_guard
                                .lock()
                                .map_err(|_| invalid("pin eviction lock poisoned"))?;
                            if cancel.load(Ordering::Acquire) {
                                return Err(invalid(INDEX_STOPPED));
                            }
                        }
                        let initialized = store::begin_commit_index_with_checkpoint(
                            &db,
                            &worker_key,
                            &token,
                            || {
                                context.checkpoint()?;
                                admission.checkpoint()?;
                                if cancel.load(Ordering::Acquire) {
                                    return Err(invalid(INDEX_STOPPED));
                                }
                                Ok(())
                            },
                        )?;
                        let preferred_coverage = match preferred_pin.as_deref() {
                            Some(pin) => {
                                store::get_pinned_layout_coverage(&db, &worker_key, &token, pin)?
                            }
                            None => initialized.indexed_count,
                        };
                        if initialized.is_complete
                            && preferred_coverage == initialized.indexed_count
                        {
                            reclaim_history_tail(
                                &db,
                                &worker_key,
                                &token,
                                admission,
                                context,
                                &cancel,
                            )?;
                            return Ok(());
                        }
                        let resumed = initialized.indexed_count;
                        let mut layout = git_engine::IncrementalGraphLayout::default();
                        let mut pinned_layout = preferred_pin
                            .as_deref()
                            .map(|pin| git_engine::IncrementalGraphLayout::with_pin(Some(pin)));
                        let streamed_count =
                            git_engine::stream_commit_history_with_membership_ready(
                                &snapshot,
                                BATCH_SIZE,
                                || {
                                    context.checkpoint()?;
                                    if cancel.load(Ordering::Acquire) {
                                        return Err(invalid(INDEX_STOPPED));
                                    }
                                    if checkpoints
                                        .fetch_add(1, Ordering::Relaxed)
                                        .is_multiple_of(GRANT_CHECK_INTERVAL)
                                    {
                                        admission.checkpoint()?;
                                    }
                                    Ok(())
                                },
                                |population| {
                                    admission.checkpoint()?;
                                    context.checkpoint()?;
                                    if cancel.load(Ordering::Acquire) {
                                        return Err(invalid(INDEX_STOPPED));
                                    }
                                    total.store(population, Ordering::Release);
                                    progress(IndexProgress {
                                        repo_path: event_repo.clone(),
                                        snapshot: token.clone(),
                                        indexed_count: resumed,
                                        is_complete: false,
                                        total_count: Some(population),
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
                                    if cancel.load(Ordering::Acquire) {
                                        return Err(invalid(INDEX_STOPPED));
                                    }
                                    let end = start
                                        .checked_add(nodes.len() as u64)
                                        .ok_or_else(|| invalid("history index ordinal overflow"))?;
                                    let (rows, resolved) =
                                        layout.push_batch(start, nodes, contains)?;
                                    let pinned = match pinned_layout.as_mut() {
                                        Some(pinned) => {
                                            Some(pinned.push_batch(start, nodes, contains)?)
                                        }
                                        None => None,
                                    };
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
                                    if let (Some(pin), Some((pin_rows, pin_edges))) =
                                        (preferred_pin.as_deref(), pinned)
                                    {
                                        if end > preferred_coverage {
                                            let offset =
                                                preferred_coverage.saturating_sub(start) as usize;
                                            let edges = pin_edges
                                                .into_iter()
                                                .filter(|(_, edge)| {
                                                    edge.parent_row as u64 >= preferred_coverage
                                                })
                                                .collect::<Vec<_>>();
                                            let _guard = loop {
                                                match worker_guard.try_lock() {
                                                    Ok(guard) => break guard,
                                                    Err(TryLockError::WouldBlock) => {
                                                        context.checkpoint()?;
                                                        admission.checkpoint()?;
                                                        if cancel.load(Ordering::Acquire) {
                                                            return Err(invalid(INDEX_STOPPED));
                                                        }
                                                        std::thread::sleep(PIN_COVERAGE_POLL);
                                                    }
                                                    Err(TryLockError::Poisoned(_)) => {
                                                        return Err(invalid(
                                                            "pin eviction lock poisoned",
                                                        ));
                                                    }
                                                }
                                            };
                                            if cancel.load(Ordering::Acquire) {
                                                return Err(invalid(INDEX_STOPPED));
                                            }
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
                                    }
                                    if let Some(status) = indexed {
                                        progress(IndexProgress {
                                            repo_path: event_repo.clone(),
                                            snapshot: status.snapshot,
                                            indexed_count: status.indexed_count,
                                            is_complete: status.is_complete,
                                            total_count: Some(total.load(Ordering::Acquire)),
                                        })?;
                                    }
                                    admission.checkpoint()?;
                                    context.checkpoint()?;
                                    Ok(())
                                },
                            )?;
                        context.checkpoint()?;
                        admission.checkpoint()?;
                        if cancel.load(Ordering::Acquire) {
                            return Err(invalid(INDEX_STOPPED));
                        }
                        let stored =
                            store::get_commit_index_status(&db, &worker_key)?.ok_or_else(|| {
                                invalid("history metadata disappeared before completion")
                            })?;
                        if stored.snapshot != token || stored.indexed_count != streamed_count {
                            return Err(invalid(
                                "history stream population does not match stored rows",
                            ));
                        }
                        let status = if initialized.is_complete {
                            initialized
                        } else {
                            store::finish_commit_index(&db, &worker_key, &token)?
                        };
                        admission.checkpoint()?;
                        context.checkpoint()?;
                        progress(IndexProgress {
                            repo_path: event_repo.clone(),
                            snapshot: status.snapshot,
                            indexed_count: status.indexed_count,
                            is_complete: status.is_complete,
                            total_count: Some(status.indexed_count),
                        })?;
                        reclaim_history_tail(
                            &db,
                            &worker_key,
                            &token,
                            admission,
                            context,
                            &cancel,
                        )?;
                        Ok(())
                    };
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        runtime.block_on(run_history_operation(
                            &scheduler,
                            GitOperationKind::BackgroundRead,
                            admission,
                            work,
                        ))
                    }));
                    let error = match outcome {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(_) => Some("history worker panicked".to_owned()),
                    };
                    if let Some(error) = error {
                        worker_cancel.store(true, Ordering::Release);
                        match failure.lock() {
                            Ok(mut slot) => *slot = Some(error),
                            Err(poisoned) => {
                                *poisoned.into_inner() = Some(error);
                            }
                        }
                    }
                })
                .map_err(|error| invalid(error.to_string()))?;
            entry.worker = Some(worker);
        }
        if has_retirees {
            let to_retire = entries
                .get(&live)
                .into_iter()
                .chain(victim.as_ref().and_then(|key| entries.get(key)));
            if let Err(error) = self.register_retiring_entries(to_retire) {
                let worker = entry
                    .worker
                    .take()
                    .ok_or_else(|| invalid("replacement history worker is missing"))?;
                if let Err(join_error) = cancel_and_join_unregistered_worker(&entry.cancel, worker)
                {
                    return Err(invalid(format!("{error}; {join_error}")));
                }
                return Err(error);
            }
        }
        let mut retired = Vec::new();
        if let Some(old) = entries.remove(&live) {
            old.cancel.store(true, Ordering::Release);
            retired.push(old);
        }
        if let Some(victim) = victim {
            if let Some(old) = entries.remove(&victim) {
                old.cancel.store(true, Ordering::Release);
                retired.push(old);
            }
        }
        entries.insert(live, entry);
        drop(entries);
        drop(shutdown);
        drop(pin_lock);
        let mut history_failure = None;
        let mut retirement_errors = Vec::new();
        for mut old in retired {
            if let Some(worker) = old.worker.take() {
                if worker.join().is_err() {
                    history_failure = Some("retired history worker panicked");
                }
            }
            if let Err(error) = join_pin_workers(&mut old) {
                match self.retirement_failures.lock() {
                    Ok(mut failures) => {
                        failures.push((old.authority.owner.clone(), error.to_string()));
                    }
                    Err(_) => retirement_errors.push(error.to_string()),
                }
            }
            if let Err(error) = self.finish_retiring(&old.authority.owner) {
                retirement_errors.push(error.to_string());
            }
        }
        drop(start_gate);
        if !retirement_errors.is_empty() {
            return Err(invalid(retirement_errors.join("; ")));
        }
        if let Some(message) = history_failure {
            return Err(invalid(message));
        }
        self.validate(&retained_admission)?;
        Ok(initial_status)
    }

    pub fn progress(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
    ) -> Result<HistoryIndexStatus> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        self.validate(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let entry = owned_entry(&entries, admission, &canonical_repo, snapshot)?;
        entry.authority.checkpoint()?;
        if let Some(message) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(invalid(message.clone()));
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        let running = entry.worker.as_ref().is_some_and(|worker| !worker.is_finished());
        let status = match store::get_commit_index_status(&self.db, &entry.store_key)? {
            Some(status) if status.snapshot == snapshot => status,
            _ if running => CommitIndexStatus {
                snapshot: snapshot.to_owned(),
                indexed_count: 0,
                is_complete: false,
            },
            _ => return Err(invalid("history snapshot metadata missing; reload history")),
        };
        self.validate(admission)?;
        entry.authority.checkpoint()?;
        Ok(live_status(status, &entry.total))
    }

    pub fn range(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        start: u64,
        count: u32,
        pinned_sha: Option<&str>,
    ) -> Result<CommitRange> {
        if let Some(sha) = pinned_sha {
            if !crate::graph_layout::valid_pinned_sha(sha) {
                return Err(invalid("pinned commit is not an object id"));
            }
        }
        let mut entries =
            self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        self.validate(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
        let own_key =
            owned_entry(&entries, admission, &canonical_repo, snapshot)?.store_key.clone();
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
            .ok_or_else(|| invalid("history snapshot expired; reload history"))?;
        let retired = reap_retired_pin_workers(entry);
        if !retired.is_empty() {
            self.retirement_failures
                .lock()
                .map_err(|_| invalid("retired pin failure lock poisoned"))?
                .extend(retired.into_iter().map(|error| (entry.authority.owner.clone(), error)));
        }
        entry.authority.checkpoint()?;
        if let Some(message) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(invalid(message.clone()));
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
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
                if let Some((_, message)) =
                    entry.pin_failure.as_ref().filter(|(failed_pin, _)| failed_pin.as_str() == pin)
                {
                    return Err(invalid(message.clone()));
                }
                let status = store::get_commit_index_status(&self.db, &entry.store_key)?
                    .ok_or_else(|| invalid("history snapshot metadata missing"))?;
                if status.snapshot != snapshot {
                    return Err(invalid("history snapshot expired; reload history"));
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
                            let message = error.to_string();
                            entry.pin_failure = Some((pin.to_owned(), message.clone()));
                            return Err(invalid(message));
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
                        && entry.worker.as_ref().is_some_and(|worker| !worker.is_finished());
                    if !shared_pin_worker && !entry.pin_workers.contains_key(pin) {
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
        entry.authority.checkpoint()?;
        self.validate(admission)?;
        Ok(range)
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
        self.validate(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
        let (key, cancel, authority) = {
            let entries =
                self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
            let entry = owned_entry(&entries, admission, &canonical_repo, snapshot)?;
            entry.authority.checkpoint()?;
            if let Some(message) =
                entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
            {
                return Err(invalid(message.clone()));
            }
            entry.authority.checkpoint()?;
            (entry.store_key.clone(), Arc::clone(&entry.cancel), entry.authority.clone())
        };
        let mut checks = 0usize;
        let position = store::get_commit_position(&self.db, &key, snapshot, sha, || {
            if self.stopped.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                return Err(invalid(INDEX_STOPPED));
            }
            let validate = checks.is_multiple_of(GRANT_CHECK_INTERVAL);
            checks = checks.wrapping_add(1);
            if validate {
                self.validate(admission)?;
                authority.checkpoint()?;
                checkpoint()?;
            }
            Ok(())
        })?;
        self.validate(admission)?;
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
            if entry.authority.owner.key().starts_with(scope) {
                entry.cancel.store(true, Ordering::Release);
            }
        }
    }

    pub fn stop_owner_scope(&self, scope: &str) -> Result<()> {
        let shutdown =
            self.shutdown_lock.lock().map_err(|_| invalid("history shutdown lock poisoned"))?;
        self.cancel_owner_scope(scope);
        let stopped: Vec<Entry> = {
            let mut entries =
                self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
            let owned: Vec<LiveKey> = entries
                .iter()
                .filter(|(_, entry)| entry.authority.owner.key().starts_with(scope))
                .map(|(key, _)| key.clone())
                .collect();
            self.register_retiring_entries(
                entries.values().filter(|entry| entry.authority.owner.key().starts_with(scope)),
            )?;
            let mut removed = Vec::with_capacity(owned.len());
            for key in owned {
                removed.push(
                    entries
                        .remove(&key)
                        .ok_or_else(|| invalid("history index registry is inconsistent"))?,
                );
            }
            removed
        };
        drop(shutdown);
        let mut failures = Vec::new();
        for mut entry in stopped {
            if let Some(worker) = entry.worker.take() {
                if worker.join().is_err() {
                    failures.push("history worker panicked during owner shutdown".to_owned());
                }
            }
            if let Err(error) = join_pin_workers(&mut entry) {
                failures.push(error.to_string());
            }
            self.finish_retiring(&entry.authority.owner)?;
        }
        self.wait_retiring(Some(scope))?;
        self.retirement_failures
            .lock()
            .map_err(|_| invalid("retired pin failure lock poisoned"))?
            .retain(|(owner, error)| {
                if owner.key().starts_with(scope) {
                    failures.push(error.clone());
                    false
                } else {
                    true
                }
            });
        if failures.is_empty() {
            Ok(())
        } else {
            Err(invalid(failures.join("; ")))
        }
    }

    pub fn shutdown(&self) -> Result<()> {
        let shutdown =
            self.shutdown_lock.lock().map_err(|_| invalid("history shutdown lock poisoned"))?;
        self.stopped.store(true, Ordering::Release);
        let mut failures = Vec::new();
        let entries = match self.entries.lock() {
            Ok(mut entries) => {
                self.register_retiring_entries(entries.values())?;
                std::mem::take(&mut *entries)
            }
            Err(poisoned) => {
                failures.push("history index lock poisoned".to_owned());
                let mut entries = poisoned.into_inner();
                self.register_retiring_entries(entries.values())?;
                std::mem::take(&mut *entries)
            }
        };
        for entry in entries.values() {
            entry.cancel.store(true, Ordering::Release);
        }
        drop(shutdown);
        for (_, mut entry) in entries {
            if let Some(worker) = entry.worker.take() {
                if worker.join().is_err() {
                    failures.push("history worker panicked during shutdown".to_owned());
                }
            }
            if let Err(error) = join_pin_workers(&mut entry) {
                failures.push(error.to_string());
            }
            self.finish_retiring(&entry.authority.owner)?;
        }
        self.wait_retiring(None)?;
        failures.extend(
            self.retirement_failures
                .lock()
                .map_err(|_| invalid("retired pin failure lock poisoned"))?
                .drain(..)
                .map(|(_, error)| error),
        );
        if failures.is_empty() {
            Ok(())
        } else {
            Err(invalid(failures.join("; ")))
        }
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
