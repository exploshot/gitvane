use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread::JoinHandle;

use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use shared_errors::{Error, Result};
use shared_types::{CommitIndexStatus, CommitRange, GraphSeedFilter, HistoryIndexStatus};

const UNKNOWN_TOTAL: u64 = u64::MAX;
const MAX_INDEXERS: usize = 1;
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
    admission: HistoryAdmission,
    operation: F,
) -> Result<()>
where
    F: FnOnce(&HistoryAdmission, &JobContext) -> Result<()> + Send + 'static,
{
    scheduler
        .run(
            GitOperationKind::BackgroundRead,
            Some(admission.admission.common().to_path_buf()),
            None,
            move |context| {
                context.checkpoint()?;
                admission.checkpoint()?;
                operation(&admission, &context)?;
                admission.checkpoint()?;
                context.checkpoint()
            },
        )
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
}

type LiveKey = (String, String);

pub struct HistoryIndexService {
    db: Arc<store::StoreHandle>,
    progress: Arc<dyn Fn(IndexProgress) -> Result<()> + Send + Sync>,
    entries: Mutex<HashMap<LiveKey, Entry>>,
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

impl HistoryIndexService {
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
            entries: Mutex::new(HashMap::new()),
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
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        self.validate(&admission)?;
        let retained_admission = admission.clone();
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
        if let Some(mut old) = entries.remove(&live) {
            if let Some(worker) = old.worker.take() {
                worker.join().map_err(|_| invalid("previous history worker panicked"))?;
            }
        }
        let active = entries
            .values()
            .filter(|entry| entry.worker.as_ref().is_some_and(|worker| !worker.is_finished()))
            .count();
        if active >= MAX_INDEXERS {
            return Err(invalid("history index workers are busy; retry shortly"));
        }
        if entries.len() >= MAX_ENTRIES {
            let victim = entries
                .iter()
                .find(|(_, entry)| entry.worker.as_ref().is_none_or(JoinHandle::is_finished))
                .map(|(key, _)| key.clone());
            if let Some(victim) = victim {
                if let Some(mut old) = entries.remove(&victim) {
                    if let Some(worker) = old.worker.take() {
                        worker.join().map_err(|_| invalid("history worker panicked"))?;
                    }
                }
            } else {
                return Err(invalid("history index capacity is full; retry shortly"));
            }
        }
        let status = match store::get_commit_index_status(&self.db, &store_key)? {
            Some(status) if status.snapshot == token => status,
            _ => {
                CommitIndexStatus { snapshot: token.clone(), indexed_count: 0, is_complete: false }
            }
        };
        let total = Arc::new(AtomicU64::new(UNKNOWN_TOTAL));
        let initial_status = live_status(status.clone(), &total);
        let cancel = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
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
        };
        {
            let scheduler = self.scheduler.clone();
            let runtime = self.runtime.clone();
            let db = Arc::clone(&self.db);
            let progress = Arc::clone(&self.progress);
            let event_repo = entry.repo.clone();
            let worker_key = store_key;
            let worker = std::thread::Builder::new()
                .name("history-index".into())
                .spawn(move || {
                    let checkpoints = std::sync::atomic::AtomicUsize::new(0);
                    let work = move |admission: &HistoryAdmission,
                                     context: &JobContext|
                          -> Result<()> {
                        context.checkpoint()?;
                        admission.checkpoint()?;
                        if cancel.load(Ordering::Acquire) {
                            return Err(invalid(INDEX_STOPPED));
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
                        if initialized.is_complete {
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
                        let streamed_count = git_engine::stream_commit_history_with_membership(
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
                            |start, nodes, contains| {
                                admission.checkpoint()?;
                                context.checkpoint()?;
                                if cancel.load(Ordering::Acquire) {
                                    return Err(invalid(INDEX_STOPPED));
                                }
                                let end = start
                                    .checked_add(nodes.len() as u64)
                                    .ok_or_else(|| invalid("history index ordinal overflow"))?;
                                let (rows, resolved) = layout.push_batch(start, nodes, contains)?;
                                if end <= resumed {
                                    return Ok(());
                                }
                                let offset = resumed.saturating_sub(start) as usize;
                                let resolved = resolved
                                    .into_iter()
                                    .filter(|(_, edge)| edge.parent_row as u64 >= resumed)
                                    .collect::<Vec<_>>();
                                let status = store::append_indexed_commits(
                                    &db,
                                    &worker_key,
                                    &token,
                                    start.max(resumed),
                                    &nodes[offset..],
                                    &rows[offset..],
                                    &resolved,
                                )?;
                                admission.checkpoint()?;
                                context.checkpoint()?;
                                progress(IndexProgress {
                                    repo_path: event_repo.clone(),
                                    snapshot: status.snapshot,
                                    indexed_count: status.indexed_count,
                                    is_complete: status.is_complete,
                                    total_count: Some(total.load(Ordering::Acquire)),
                                })?;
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
                        let status = store::finish_commit_index(&db, &worker_key, &token)?;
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
                        runtime.block_on(run_history_operation(&scheduler, admission, work))
                    }));
                    let error = match outcome {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(_) => Some("history worker panicked".to_owned()),
                    };
                    if let Some(error) = error {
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
        entries.insert(live, entry);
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
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        self.validate(admission)?;
        let canonical_repo = admission.repository_key().to_path_buf();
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
        let mut range =
            store::get_commit_range(&self.db, &entry.store_key, snapshot, start, count)?;
        if let Some(sha) = pinned_sha {
            if let Some(lane) =
                store::get_commit_pinned_lane(&self.db, &entry.store_key, snapshot, sha)?
            {
                for row in &mut range.layout {
                    row.lane = swap_lane(row.lane, lane);
                    for edge in &mut row.edges {
                        edge.parent_lane = swap_lane(edge.parent_lane, lane);
                    }
                }
            }
        }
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
        self.cancel_owner_scope(scope);
        let stopped: Vec<Entry> = {
            let mut entries =
                self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
            let owned: Vec<LiveKey> = entries
                .iter()
                .filter(|(_, entry)| entry.authority.owner.key().starts_with(scope))
                .map(|(key, _)| key.clone())
                .collect();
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
        let mut failures = Vec::new();
        for mut entry in stopped {
            if let Some(worker) = entry.worker.take() {
                if worker.join().is_err() {
                    failures.push("history worker panicked during owner shutdown");
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(invalid(failures.join("; ")))
        }
    }

    pub fn shutdown(&self) -> Result<()> {
        let _shutdown =
            self.shutdown_lock.lock().map_err(|_| invalid("history shutdown lock poisoned"))?;
        self.stopped.store(true, Ordering::Release);
        let mut failures = Vec::new();
        let entries = match self.entries.lock() {
            Ok(mut entries) => std::mem::take(&mut *entries),
            Err(poisoned) => {
                failures.push("history index lock poisoned");
                std::mem::take(&mut *poisoned.into_inner())
            }
        };
        for entry in entries.values() {
            entry.cancel.store(true, Ordering::Release);
        }
        for (_, mut entry) in entries {
            if let Some(worker) = entry.worker.take() {
                if worker.join().is_err() {
                    failures.push("history worker panicked during shutdown");
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(invalid(failures.join("; ")))
        }
    }
}

fn swap_lane(current: usize, pinned: usize) -> usize {
    if current == 0 {
        pinned
    } else if current == pinned {
        0
    } else {
        current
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
