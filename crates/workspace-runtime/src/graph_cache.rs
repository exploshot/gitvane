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
const INITIAL_WINDOW_CACHE_DISCRIMINATOR: &str = "\0initial-window-node-limit";
const SHALLOW_CACHE_DISCRIMINATOR: &str = "shallow";
const CACHE_DECODE_OPERATION: &str = "decode";

type DiagnosticSink = Arc<dyn Fn(&Error) -> Result<(), Error> + Send + Sync>;

struct MemoEntry {
    sequence: u64,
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
    sequence: u64,
    memo: VecDeque<MemoEntry>,
    memo_bytes: usize,
    sender: Option<SyncSender<WriteJob>>,
    worker: Option<JoinHandle<Result<(), Error>>>,
}

pub struct GraphCacheService {
    database: Arc<store::StoreHandle>,
    cache_engine: Option<Arc<store::engine::Engine>>,
    state: Mutex<CacheState>,
    shutdown_lock: Mutex<()>,
    diagnostic: DiagnosticSink,
}

impl GraphCacheService {
    pub fn database(&self) -> &store::StoreHandle {
        &self.database
    }

    pub fn with_cache_engine(mut self, engine: Arc<store::engine::Engine>) -> Self {
        self.cache_engine = Some(engine);
        self
    }

    pub fn cache_engine(&self) -> Option<&store::engine::Engine> {
        self.cache_engine.as_deref()
    }

    pub fn cache_engine_handle(&self) -> Option<Arc<store::engine::Engine>> {
        self.cache_engine.clone()
    }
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
            cache_engine: None,
            shutdown_lock: Mutex::new(()),
            state: Mutex::new(CacheState {
                sequence: 0,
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
    ) -> Result<Arc<Vec<CommitNode>>, Error> {
        let mut tips: Vec<_> =
            snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
        tips.extend(snapshot.shallow_boundaries().map(|oid| (SHALLOW_CACHE_DISCRIMINATOR, oid)));
        let limit = git_engine::INITIAL_COMMIT_GRAPH_NODES.to_string();
        tips.push((INITIAL_WINDOW_CACHE_DISCRIMINATOR, &limit));
        let key = store::commit_graph_cache_key(snapshot.repository_id(), &tips);
        self.load_with(snapshot.repository_id(), &key, |cached| {
            git_engine::get_initial_commit_graph_from_snapshot_with_cache(snapshot, cached)
        })
    }

    pub fn load_with(
        &self,
        repository_id: &str,
        cache_key: &[u8],
        compute: impl FnOnce(Vec<CommitNode>) -> Result<git_engine::CommitGraphBuild, Error>,
    ) -> Result<Arc<Vec<CommitNode>>, Error> {
        let (sequence, previous_nodes, memo_hit) = {
            let mut state =
                self.state.lock().map_err(|error| cache_error("cache_service_lock", error))?;
            ensure_open(&state)?;
            state.sequence = state.sequence.checked_add(1).ok_or_else(|| {
                cache_error("cache_sequence_exhausted", "graph cache request sequence exhausted")
            })?;
            let sequence = state.sequence;
            let mut previous =
                state.memo.iter_mut().find(|entry| entry.repository_id == repository_id);
            if let Some(entry) = previous.as_deref_mut()
                && entry.cache_key == cache_key
            {
                entry.sequence = sequence;
            }
            (
                sequence,
                previous.as_ref().map(|entry| Arc::clone(&entry.nodes)),
                previous.is_some_and(|entry| entry.cache_key == cache_key),
            )
        };
        if memo_hit {
            if let Some(nodes) = previous_nodes {
                return Ok(nodes);
            }
            return Err(cache_error("cache_memo_invariant", "memo hit has no nodes"));
        }
        match store::get_commit_graph(&self.database, cache_key) {
            Ok(Some(nodes)) => {
                let nodes = Arc::new(nodes);
                self.publish(repository_id, cache_key, sequence, Arc::clone(&nodes), None)?;
                return Ok(nodes);
            }
            Ok(None) => {}
            Err(error @ Error::Store { operation: CACHE_DECODE_OPERATION, .. }) => {
                (self.diagnostic)(&error)?;
            }
            Err(error) => return Err(error),
        }
        let cached = match previous_nodes {
            Some(nodes) => nodes.as_ref().clone(),
            None => store::get_repository_cached_commit_nodes(&self.database, repository_id)?,
        };
        let build = compute(cached)?;
        let nodes = Arc::new(build.nodes);
        self.publish(
            repository_id,
            cache_key,
            sequence,
            Arc::clone(&nodes),
            Some(build.new_nodes),
        )?;
        Ok(nodes)
    }

    pub fn shutdown(&self) -> Result<(), Error> {
        let _shutdown =
            self.shutdown_lock.lock().map_err(|error| cache_error("cache_shutdown_lock", error))?;
        let worker = {
            let mut state =
                self.state.lock().map_err(|error| cache_error("cache_service_lock", error))?;
            state.sender.take();
            state.memo.clear();
            state.memo_bytes = 0;
            state.worker.take()
        };
        if let Some(worker) = worker {
            worker
                .join()
                .map_err(|_| cache_error("cache_writer_join", "graph cache writer panicked"))??;
        }
        Ok(())
    }

    fn publish(
        &self,
        repository_id: &str,
        cache_key: &[u8],
        sequence: u64,
        nodes: Arc<Vec<CommitNode>>,
        new_nodes: Option<Vec<CommitNode>>,
    ) -> Result<(), Error> {
        let bytes =
            nodes_bytes(&nodes) + repository_id.len() + cache_key.len() + size_of::<MemoEntry>();
        if bytes > MEMO_REPOSITORY_BYTE_LIMIT {
            (self.diagnostic)(&cache_error("cache_memo_oversized", bytes))?;
        }
        let job = match new_nodes {
            Some(new_nodes) => {
                let job_bytes = nodes_bytes(&nodes)
                    + nodes_bytes(&new_nodes)
                    + repository_id.len()
                    + cache_key.len()
                    + size_of::<WriteJob>();
                if job_bytes > WRITE_JOB_BYTE_LIMIT {
                    (self.diagnostic)(&cache_error("cache_queue_oversized", job_bytes))?;
                    None
                } else {
                    Some(WriteJob {
                        repository_id: repository_id.to_string(),
                        cache_key: cache_key.to_vec(),
                        nodes: Arc::clone(&nodes),
                        new_nodes,
                    })
                }
            }
            None => None,
        };
        let diagnostic = {
            let mut state =
                self.state.lock().map_err(|error| cache_error("cache_service_lock", error))?;
            ensure_open(&state)?;
            let newer = state
                .memo
                .iter()
                .any(|entry| entry.repository_id == repository_id && entry.sequence > sequence);
            if !newer && bytes <= MEMO_REPOSITORY_BYTE_LIMIT {
                if let Some(position) =
                    state.memo.iter().position(|entry| entry.repository_id == repository_id)
                {
                    let removed = state.memo.remove(position).ok_or_else(|| {
                        cache_error("cache_memo_invariant", "memo entry disappeared")
                    })?;
                    state.memo_bytes -= removed.bytes;
                }
                while state.memo.len() >= MEMO_ENTRY_LIMIT
                    || state.memo_bytes + bytes > MEMO_BYTE_LIMIT
                {
                    let removed = state.memo.pop_front().ok_or_else(|| {
                        cache_error("cache_memo_invariant", "memo byte accounting has no entry")
                    })?;
                    state.memo_bytes -= removed.bytes;
                }
                state.memo_bytes += bytes;
                state.memo.push_back(MemoEntry {
                    sequence,
                    repository_id: repository_id.to_string(),
                    cache_key: cache_key.to_vec(),
                    nodes,
                    bytes,
                });
            }
            match job {
                None => None,
                Some(job) => {
                    let sender = state.sender.as_ref().ok_or_else(|| {
                        cache_error("cache_service_closed", "graph cache service is shut down")
                    })?;
                    match sender.try_send(job) {
                        Ok(()) => None,
                        Err(TrySendError::Full(_)) => {
                            Some(cache_error("cache_queue_full", WRITE_QUEUE_CAPACITY))
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            Some(cache_error("cache_writer_disconnected", "writer unavailable"))
                        }
                    }
                }
            }
        };
        if let Some(error) = diagnostic {
            (self.diagnostic)(&error)?;
        }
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

fn ensure_open(state: &CacheState) -> Result<(), Error> {
    if state.sender.is_none() {
        return Err(cache_error("cache_service_closed", "graph cache service is shut down"));
    }
    if state.worker.as_ref().is_some_and(JoinHandle::is_finished) {
        return Err(cache_error("cache_writer_stopped", "cache diagnostic writer stopped"));
    }
    Ok(())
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
