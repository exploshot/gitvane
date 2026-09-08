use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread::JoinHandle;

use crate::ipc::dispatch::HistoryAdmission;
use shared_errors::{Error, Result};
use shared_types::{CommitIndexStatus, CommitRange, GraphSeedFilter, HistoryIndexStatus};
use tauri::Emitter;

const UNKNOWN_TOTAL: u64 = u64::MAX;
const MAX_INDEXERS: usize = 1;
const MAX_ENTRIES: usize = 16;
const BATCH_SIZE: usize = 10_000;
const GRANT_CHECK_INTERVAL: usize = 1_024;
const PROGRESS_EVENT: &str = "history-index-progress";
const INDEX_STOPPED: &str = "history indexing was cancelled";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct IndexProgress {
    repo_path: String,
    snapshot: String,
    indexed_count: u64,
    is_complete: bool,
    total_count: Option<u64>,
}

struct Entry {
    canonical_repo: std::path::PathBuf,
    repo: String,
    snapshot: String,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    total: Arc<AtomicU64>,
    failure: Arc<Mutex<Option<String>>>,
}

pub struct HistoryIndexService {
    db: Arc<store::StoreHandle>,
    progress: Arc<dyn Fn(IndexProgress) + Send + Sync>,
    entries: Mutex<HashMap<String, Entry>>,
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

fn reclaim_history_tail(
    db: &store::StoreHandle,
    key: &str,
    snapshot: &str,
    admission: &HistoryAdmission,
    context: &crate::ipc::dispatch::JobContext,
    cancel: &AtomicBool,
) -> Result<()> {
    loop {
        if cancel.load(Ordering::Acquire)
            || context.checkpoint().is_err()
            || admission.checkpoint().is_err()
        {
            return Ok(());
        }
        if !store::cleanup_commit_index_batch(db, key, snapshot)? {
            return Ok(());
        }
        std::thread::yield_now();
    }
}

impl HistoryIndexService {
    pub fn new(db: Arc<store::StoreHandle>, app: tauri::AppHandle) -> Self {
        Self::with_progress(
            db,
            Arc::new(move |progress| {
                let _ = app.emit(PROGRESS_EVENT, progress);
            }),
        )
    }

    fn with_progress(
        db: Arc<store::StoreHandle>,
        progress: Arc<dyn Fn(IndexProgress) + Send + Sync>,
    ) -> Self {
        Self { db, progress, entries: Mutex::new(HashMap::new()), stopped: AtomicBool::new(false) }
    }

    pub(crate) fn start(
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
        let key = store::commit_index_identity(&identity);
        let token = snapshot.identity().to_owned();
        let mut entries =
            self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        if let Some(entry) = entries.get(&key) {
            let finished = entry.worker.as_ref().is_none_or(JoinHandle::is_finished);
            let failure =
                entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?;
            let failed = failure.is_some();
            if entry.snapshot == token && (!retry_failed || !finished) {
                if let Some(message) = failure.as_ref() {
                    return Err(invalid(message.clone()));
                }
            }
            if entry.snapshot == token && !failed && !entry.cancel.load(Ordering::Acquire) {
                if let Some(status) = store::get_commit_index_status(&self.db, &key)? {
                    if status.snapshot == token {
                        return Ok(live_status(status, &entry.total));
                    }
                }
                if !finished {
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
        if let Some(mut old) = entries.remove(&key) {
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
        let status = match store::get_commit_index_status(&self.db, &key)? {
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
            repo,
            snapshot: token.clone(),
            cancel: Arc::clone(&cancel),
            worker: None,
            total: Arc::clone(&total),
            failure: Arc::clone(&failure),
        };
        {
            let db = Arc::clone(&self.db);
            let progress = Arc::clone(&self.progress);
            let event_repo = entry.repo.clone();
            let worker_key = key.clone();
            let worker = std::thread::Builder::new()
                .name("history-index".into())
                .spawn(move || {
                    let checkpoints = std::sync::atomic::AtomicUsize::new(0);
                    let work = move |admission: &HistoryAdmission,
                                     context: &crate::ipc::dispatch::JobContext|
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
                        let streamed_count = git_engine::stream_commit_history_with_progress(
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
                                });
                                Ok(())
                            },
                            |start, nodes| {
                                admission.checkpoint()?;
                                context.checkpoint()?;
                                if cancel.load(Ordering::Acquire) {
                                    return Err(invalid(INDEX_STOPPED));
                                }
                                let end = start
                                    .checked_add(nodes.len() as u64)
                                    .ok_or_else(|| invalid("history index ordinal overflow"))?;
                                if end <= resumed {
                                    return Ok(());
                                }
                                let offset = resumed.saturating_sub(start) as usize;
                                let status = store::append_indexed_commits(
                                    &db,
                                    &worker_key,
                                    &token,
                                    start.max(resumed),
                                    &nodes[offset..],
                                )?;
                                progress(IndexProgress {
                                    repo_path: event_repo.clone(),
                                    snapshot: status.snapshot,
                                    indexed_count: status.indexed_count,
                                    is_complete: status.is_complete,
                                    total_count: Some(total.load(Ordering::Acquire)),
                                });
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
                        progress(IndexProgress {
                            repo_path: event_repo.clone(),
                            snapshot: status.snapshot,
                            indexed_count: status.indexed_count,
                            is_complete: status.is_complete,
                            total_count: Some(status.indexed_count),
                        });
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
                        tauri::async_runtime::block_on(crate::ipc::dispatch::run_history_operation(
                            admission, work,
                        ))
                    }));
                    let error = match outcome {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => Some(error.message),
                        Err(_) => Some("history worker panicked".to_owned()),
                    };
                    if let Some(error) = error {
                        if let Ok(mut slot) = failure.lock() {
                            *slot = Some(error);
                        }
                    }
                })
                .map_err(|error| invalid(error.to_string()))?;
            entry.worker = Some(worker);
        }
        entries.insert(key, entry);
        Ok(initial_status)
    }

    pub(crate) fn progress(&self, repo: &str, snapshot: &str) -> Result<HistoryIndexStatus> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        let local = match shared_types::parse_repository_endpoint(repo)? {
            shared_types::RepositoryEndpoint::Local { path } => path,
            shared_types::RepositoryEndpoint::Remote { .. } => {
                return Err(invalid("remote history indexing is not available"))
            }
        };
        let canonical_repo = local.canonicalize().map_err(|error| invalid(error.to_string()))?;
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let (key, entry) = entries
            .iter()
            .find(|(_, entry)| entry.canonical_repo == canonical_repo && entry.snapshot == snapshot)
            .ok_or_else(|| invalid("history snapshot expired; reload history"))?;
        if let Some(message) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(invalid(message.clone()));
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        let running = entry.worker.as_ref().is_some_and(|worker| !worker.is_finished());
        let status = match store::get_commit_index_status(&self.db, key)? {
            Some(status) if status.snapshot == snapshot => status,
            _ if running => CommitIndexStatus {
                snapshot: snapshot.to_owned(),
                indexed_count: 0,
                is_complete: false,
            },
            _ => return Err(invalid("history snapshot metadata missing; reload history")),
        };
        Ok(live_status(status, &entry.total))
    }

    pub(crate) fn range(
        &self,
        repo: &str,
        snapshot: &str,
        start: u64,
        count: u32,
    ) -> Result<CommitRange> {
        let entries = self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
        let local = match shared_types::parse_repository_endpoint(repo)? {
            shared_types::RepositoryEndpoint::Local { path } => path,
            shared_types::RepositoryEndpoint::Remote { .. } => {
                return Err(invalid("remote history indexing is not available"))
            }
        };
        let canonical_repo = local.canonicalize().map_err(|error| invalid(error.to_string()))?;
        let (key, entry) = entries
            .iter()
            .find(|(_, entry)| entry.canonical_repo == canonical_repo && entry.snapshot == snapshot)
            .ok_or_else(|| invalid("history snapshot expired; reload history"))?;
        if let Some(message) =
            entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
        {
            return Err(invalid(message.clone()));
        }
        if entry.cancel.load(Ordering::Acquire) {
            return Err(invalid(INDEX_STOPPED));
        }
        store::get_commit_range(&self.db, key, snapshot, start, count)
    }

    pub(crate) fn position<C>(
        &self,
        repo: &str,
        snapshot: &str,
        sha: &str,
        mut checkpoint: C,
    ) -> Result<Option<u64>>
    where
        C: FnMut() -> Result<()>,
    {
        let local = match shared_types::parse_repository_endpoint(repo)? {
            shared_types::RepositoryEndpoint::Local { path } => path,
            shared_types::RepositoryEndpoint::Remote { .. } => {
                return Err(invalid("remote history indexing is not available"))
            }
        };
        let canonical_repo = local.canonicalize().map_err(|error| invalid(error.to_string()))?;
        let (key, cancel) = {
            let entries =
                self.entries.lock().map_err(|_| invalid("history index lock poisoned"))?;
            let (key, entry) = entries
                .iter()
                .find(|(_, entry)| {
                    entry.canonical_repo == canonical_repo && entry.snapshot == snapshot
                })
                .ok_or_else(|| invalid("history snapshot expired; reload history"))?;
            if let Some(message) =
                entry.failure.lock().map_err(|_| invalid("history failure lock poisoned"))?.as_ref()
            {
                return Err(invalid(message.clone()));
            }
            (key.clone(), Arc::clone(&entry.cancel))
        };
        let mut checks = 0usize;
        store::get_commit_position(&self.db, &key, snapshot, sha, || {
            if self.stopped.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                return Err(invalid(INDEX_STOPPED));
            }
            let validate = checks.is_multiple_of(GRANT_CHECK_INTERVAL);
            checks = checks.wrapping_add(1);
            if validate {
                checkpoint()?;
            }
            Ok(())
        })
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        let entries = match self.entries.lock() {
            Ok(mut entries) => std::mem::take(&mut *entries),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        };
        for entry in entries.values() {
            entry.cancel.store(true, Ordering::Release);
        }
        for (_, mut entry) in entries {
            if let Some(worker) = entry.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/history_index.rs"]
mod tests;
