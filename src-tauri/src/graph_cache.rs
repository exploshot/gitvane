use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use shared_errors::Error;
use shared_types::CommitNode;

const MEMO_ENTRY_LIMIT: usize = 16;
const MEMO_BYTE_LIMIT: usize = store::GLOBAL_CACHE_BUDGET_BYTES;
const MEMO_REPOSITORY_BYTE_LIMIT: usize = store::REPOSITORY_CACHE_BUDGET_BYTES;
const WRITE_QUEUE_CAPACITY: usize = 4;
const WRITE_JOB_BYTE_LIMIT: usize = 2 * store::REPOSITORY_CACHE_BUDGET_BYTES;
const WRITER_THREAD_NAME: &str = "gitvane-graph-cache";
const SHALLOW_CACHE_DISCRIMINATOR: &str = "shallow";

type DiagnosticSink = Arc<dyn Fn(&Error) -> Result<(), Error> + Send + Sync>;

struct MemoEntry {
    repository_id: String,
    cache_key: Vec<u8>,
    nodes: Arc<Vec<CommitNode>>,
    bytes: usize,
}

struct WriteJob {
    repository_id: String,
    cache_key: Vec<u8>,
    nodes: Arc<Vec<CommitNode>>,
    new_nodes: Vec<CommitNode>,
}

struct CacheState {
    memo: VecDeque<MemoEntry>,
    memo_bytes: usize,
    sender: Option<SyncSender<WriteJob>>,
    worker: Option<JoinHandle<Result<(), Error>>>,
}

pub struct GraphCacheService {
    database: Arc<store::StoreHandle>,
    state: Mutex<CacheState>,
    diagnostic: DiagnosticSink,
}

impl GraphCacheService {
    pub fn new(database: Arc<store::StoreHandle>) -> Result<Self, Error> {
        Self::with_diagnostics(database, |error| {
            writeln!(std::io::stderr().lock(), "{error}")
                .map_err(|error| cache_error("cache_diagnostic_write", error))
        })
    }

    pub fn with_diagnostics(
        database: Arc<store::StoreHandle>,
        diagnostic: impl Fn(&Error) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let (sender, receiver) = mpsc::sync_channel(WRITE_QUEUE_CAPACITY);
        let diagnostic: DiagnosticSink = Arc::new(diagnostic);
        let worker_database = Arc::clone(&database);
        let worker_diagnostic = Arc::clone(&diagnostic);
        let worker = std::thread::Builder::new()
            .name(WRITER_THREAD_NAME.to_string())
            .spawn(move || write_jobs(worker_database, receiver, worker_diagnostic))
            .map_err(|error| cache_error("cache_writer_spawn", error))?;
        Ok(Self {
            database,
            state: Mutex::new(CacheState {
                memo: VecDeque::new(),
                memo_bytes: 0,
                sender: Some(sender),
                worker: Some(worker),
            }),
            diagnostic,
        })
    }

    pub fn load(
        &self,
        snapshot: &git_engine::CommitGraphRefSnapshot,
    ) -> Result<Vec<CommitNode>, Error> {
        let mut tips: Vec<_> =
            snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
        tips.extend(snapshot.shallow_boundaries().map(|oid| (SHALLOW_CACHE_DISCRIMINATOR, oid)));
        let key = store::commit_graph_cache_key(snapshot.repository_id(), &tips);
        self.load_with(snapshot.repository_id(), &key, |cached| {
            git_engine::get_commit_graph_from_snapshot_with_cache(snapshot, cached)
        })
    }

    pub fn load_with(
        &self,
        repository_id: &str,
        cache_key: &[u8],
        compute: impl FnOnce(Vec<CommitNode>) -> Result<git_engine::CommitGraphBuild, Error>,
    ) -> Result<Vec<CommitNode>, Error> {
        let mut state =
            self.state.lock().map_err(|error| cache_error("cache_service_lock", error))?;
        if state.sender.is_none() {
            return Err(cache_error("cache_service_closed", "graph cache service is shut down"));
        }
        if state.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            return Err(cache_error("cache_writer_stopped", "cache diagnostic writer stopped"));
        }
        let previous = state.memo.iter().find(|entry| entry.repository_id == repository_id);
        if let Some(entry) = previous {
            if entry.cache_key == cache_key {
                return Ok(entry.nodes.as_ref().clone());
            }
        }
        let previous_nodes = previous.map(|entry| Arc::clone(&entry.nodes));
        match store::get_commit_graph(&self.database, cache_key) {
            Ok(Some(nodes)) => {
                let nodes = Arc::new(nodes);
                self.memoize(&mut state, repository_id, cache_key, Arc::clone(&nodes))?;
                return Ok(nodes.as_ref().clone());
            }
            Ok(None) => {}
            Err(error) => (self.diagnostic)(&error)?,
        }
        let cached = match previous_nodes {
            Some(nodes) => nodes.as_ref().clone(),
            None => {
                match store::get_repository_cached_commit_nodes(&self.database, repository_id) {
                    Ok(nodes) => nodes,
                    Err(error) => {
                        (self.diagnostic)(&error)?;
                        Vec::new()
                    }
                }
            }
        };
        let build = compute(cached)?;
        let nodes = Arc::new(build.nodes);
        self.memoize(&mut state, repository_id, cache_key, Arc::clone(&nodes))?;
        let bytes = nodes_bytes(&nodes)
            + nodes_bytes(&build.new_nodes)
            + repository_id.len()
            + cache_key.len()
            + size_of::<WriteJob>();
        if bytes > WRITE_JOB_BYTE_LIMIT {
            (self.diagnostic)(&cache_error("cache_queue_oversized", bytes))?;
        } else {
            let job = WriteJob {
                repository_id: repository_id.to_string(),
                cache_key: cache_key.to_vec(),
                nodes: Arc::clone(&nodes),
                new_nodes: build.new_nodes,
            };
            let sender = state.sender.as_ref().ok_or_else(|| {
                cache_error("cache_service_closed", "graph cache service is shut down")
            })?;
            match sender.try_send(job) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    (self.diagnostic)(&cache_error("cache_queue_full", WRITE_QUEUE_CAPACITY))?;
                }
                Err(TrySendError::Disconnected(_)) => {
                    (self.diagnostic)(&cache_error(
                        "cache_writer_disconnected",
                        "writer unavailable",
                    ))?;
                }
            }
        }
        Ok(nodes.as_ref().clone())
    }

    pub fn shutdown(&self) -> Result<(), Error> {
        let mut state =
            self.state.lock().map_err(|error| cache_error("cache_service_lock", error))?;
        state.sender.take();
        if let Some(worker) = state.worker.take() {
            worker
                .join()
                .map_err(|_| cache_error("cache_writer_join", "graph cache writer panicked"))??;
        }
        state.memo.clear();
        state.memo_bytes = 0;
        Ok(())
    }

    fn memoize(
        &self,
        state: &mut CacheState,
        repository_id: &str,
        cache_key: &[u8],
        nodes: Arc<Vec<CommitNode>>,
    ) -> Result<(), Error> {
        if let Some(position) =
            state.memo.iter().position(|entry| entry.repository_id == repository_id)
        {
            let removed = state
                .memo
                .remove(position)
                .ok_or_else(|| cache_error("cache_memo_invariant", "memo entry disappeared"))?;
            state.memo_bytes -= removed.bytes;
        }
        let bytes =
            nodes_bytes(&nodes) + repository_id.len() + cache_key.len() + size_of::<MemoEntry>();
        if bytes > MEMO_REPOSITORY_BYTE_LIMIT {
            (self.diagnostic)(&cache_error("cache_memo_oversized", bytes))?;
            return Ok(());
        }
        while state.memo.len() >= MEMO_ENTRY_LIMIT || state.memo_bytes + bytes > MEMO_BYTE_LIMIT {
            let removed = state.memo.pop_front().ok_or_else(|| {
                cache_error("cache_memo_invariant", "memo byte accounting has no entry")
            })?;
            state.memo_bytes -= removed.bytes;
        }
        state.memo_bytes += bytes;
        state.memo.push_back(MemoEntry {
            repository_id: repository_id.to_string(),
            cache_key: cache_key.to_vec(),
            nodes,
            bytes,
        });
        Ok(())
    }
}

impl Drop for GraphCacheService {
    fn drop(&mut self) {
        let state = match self.state.get_mut() {
            Ok(state) => state,
            Err(error) => {
                eprintln!("graph cache shutdown recovered poisoned state: {error}");
                error.into_inner()
            }
        };
        state.sender.take();
        if let Some(worker) = state.worker.take() {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("graph cache shutdown failed: {error}"),
                Err(_) => eprintln!("graph cache writer panicked during shutdown"),
            }
        }
    }
}

fn write_jobs(
    database: Arc<store::StoreHandle>,
    receiver: Receiver<WriteJob>,
    diagnostic: DiagnosticSink,
) -> Result<(), Error> {
    for job in receiver {
        if let Err(error) = store::put_commit_graph(&database, &job.cache_key, &job.nodes) {
            diagnostic(&error)?;
        }
        if let Err(error) =
            store::put_cached_commit_nodes(&database, &job.repository_id, &job.new_nodes)
        {
            diagnostic(&error)?;
        }
    }
    Ok(())
}

fn nodes_bytes(nodes: &[CommitNode]) -> usize {
    size_of_val(nodes)
        + nodes
            .iter()
            .map(|node| {
                node.sha.len()
                    + node.parents.len() * size_of::<String>()
                    + node.parents.iter().map(String::len).sum::<usize>()
                    + node.author.name.len()
                    + node.author.email.len()
                    + node.committer.name.len()
                    + node.committer.email.len()
                    + node.summary.len()
                    + node.body.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
}

fn cache_error(operation: &'static str, detail: impl std::fmt::Display) -> Error {
    Error::Store { operation, table: "graph_cache_runtime".to_string(), detail: detail.to_string() }
}
