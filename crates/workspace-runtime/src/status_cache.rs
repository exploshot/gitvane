use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use shared_errors::{Error, PreviewSourceUnavailableReason, Result};
use shared_types::RepositoryStatus;

const STATUS_CACHE_OPERATION: &str = "status_cache";
const STATUS_CACHE_POISONED: &str = "status cache lock poisoned";
const READ_PAUSE_FACTOR: u32 = 2;
const MAX_READ_PAUSE: Duration = Duration::from_secs(120);
const RUNNING_READ_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StatusLookup {
    Use,
    Bypass,
}

struct Cached {
    generation: u64,
    token: String,
    status: RepositoryStatus,
}

#[derive(Default)]
struct Root {
    generation: u64,
    watchers: usize,
    cached: Option<Cached>,
}

static ROOTS: LazyLock<Mutex<HashMap<PathBuf, Root>>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct ReadState {
    running: bool,
    latest: Option<(Instant, RepositoryStatus)>,
    cost: Option<(Instant, Duration)>,
}

#[derive(Default)]
struct Reads {
    state: Mutex<ReadState>,
    finished: Condvar,
}

struct Turn<'a>(&'a Reads);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        match self.0.state.lock() {
            Ok(mut state) => state.running = false,
            Err(_) => eprintln!("{STATUS_CACHE_POISONED}"),
        }
        self.0.finished.notify_all();
    }
}

static READS: LazyLock<Mutex<HashMap<PathBuf, Arc<Reads>>>> = LazyLock::new(Mutex::default);

fn poisoned() -> Error {
    Error::Git { operation: STATUS_CACHE_OPERATION, detail: STATUS_CACHE_POISONED.to_owned() }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| poisoned())
}

fn roots() -> Result<MutexGuard<'static, HashMap<PathBuf, Root>>> {
    lock(&ROOTS)
}

pub fn read_pause(root: &Path) -> Result<Option<Duration>> {
    let Some(reads) = lock(&READS)?.get(root).cloned() else {
        return Ok(None);
    };
    let state = lock(&reads.state)?;
    if state.running {
        return Ok(Some(RUNNING_READ_POLL));
    }
    Ok(state.cost.and_then(|(ended, took)| {
        let pause = (took * READ_PAUSE_FACTOR).min(MAX_READ_PAUSE);
        pause.checked_sub(ended.elapsed()).filter(|left| !left.is_zero())
    }))
}

pub struct WatchPresence {
    roots: Vec<PathBuf>,
    released: AtomicBool,
}

impl WatchPresence {
    pub fn register(watched: &[PathBuf]) -> Result<Self> {
        let mut guard = roots()?;
        for path in watched {
            guard.entry(path.clone()).or_default().watchers += 1;
        }
        Ok(Self { roots: watched.to_vec(), released: AtomicBool::new(false) })
    }

    pub fn release(&self) -> Result<()> {
        if self.released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let mut guard = roots()?;
        for path in &self.roots {
            if let Some(root) = guard.get_mut(path) {
                root.watchers = root.watchers.saturating_sub(1);
                root.generation = root.generation.wrapping_add(1);
                root.cached = None;
                if root.watchers == 0 {
                    guard.remove(path);
                }
            }
        }
        Ok(())
    }
}

pub fn is_read_only_access(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode};
    matches!(kind, notify::EventKind::Access(access) if *access != AccessKind::Close(AccessMode::Write))
}

pub fn event_invalidates(result: &notify::Result<notify::Event>) -> bool {
    !matches!(result, Ok(event) if is_read_only_access(&event.kind))
}

pub fn invalidate(watched: &[PathBuf]) -> Result<()> {
    let mut guard = roots()?;
    for path in watched {
        if let Some(root) = guard.get_mut(path) {
            root.generation = root.generation.wrapping_add(1);
            root.cached = None;
        }
    }
    Ok(())
}

fn watched_generation(root: &Path) -> Result<Option<u64>> {
    Ok(roots()?.get(root).filter(|entry| entry.watchers > 0).map(|entry| entry.generation))
}

fn cache_key(path: &str) -> Result<Option<String>> {
    match engine_git::get_checkout_change_token(path) {
        Ok(token) => Ok(Some(token)),
        Err(error @ Error::RepositoryPathUnavailable { .. }) => Err(error),
        Err(error) => {
            eprintln!("status cache change token unavailable for {path}: {error}");
            Ok(None)
        }
    }
}

pub(crate) fn canonical_root(path: &str) -> Result<PathBuf> {
    Path::new(path).canonicalize().map_err(|error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => {
            Error::RepositoryPathUnavailable { path: PathBuf::from(path) }
        }
        ErrorKind::PermissionDenied => Error::PreviewSourceUnavailable {
            path: PathBuf::from(path),
            reason: PreviewSourceUnavailableReason::PermissionDenied,
        },
        _ => Error::Git { operation: STATUS_CACHE_OPERATION, detail: error.to_string() },
    })
}

pub fn current_status(path: &str) -> Result<RepositoryStatus> {
    read_status(path, StatusLookup::Bypass, || {
        crate::jujutsu::status(Path::new(path), &|| Ok(()), || {
            engine_git::get_repository_status(path)
        })
    })
}

pub fn read_status(
    path: &str,
    lookup: StatusLookup,
    read: impl FnOnce() -> Result<RepositoryStatus>,
) -> Result<RepositoryStatus> {
    let asked = Instant::now();
    let root = canonical_root(path)?;
    let reads = Arc::clone(lock(&READS)?.entry(root.clone()).or_default());
    {
        let mut state = reads
            .finished
            .wait_while(lock(&reads.state)?, |state| state.running)
            .map_err(|_| poisoned())?;
        if lookup == StatusLookup::Use
            && let Some((started, status)) = state.latest.as_ref()
            && *started > asked
        {
            return Ok(status.clone());
        }
        state.running = true;
    }
    let _turn = Turn(&reads);
    let watched = match watched_generation(&root)? {
        Some(generation) => cache_key(path)?.map(|token| (generation, token)),
        None => None,
    };
    if lookup == StatusLookup::Use
        && let Some((generation, token)) = &watched
        && let Some(entry) = roots()?.get(&root).and_then(|entry| entry.cached.as_ref())
        && entry.generation == *generation
        && entry.token == *token
    {
        return Ok(entry.status.clone());
    }
    let started = Instant::now();
    let outcome = read();
    let took = started.elapsed();
    {
        let mut state = lock(&reads.state)?;
        let kept = state.cost.filter(|_| outcome.is_err()).map(|(_, held)| held);
        state.cost = Some((Instant::now(), kept.into_iter().fold(took, Duration::max)));
    }
    let status = outcome?;
    lock(&reads.state)?.latest = Some((started, status.clone()));
    if let Some((generation, token)) = watched
        && let Some(entry) = roots()?.get_mut(&root)
        && entry.generation == generation
    {
        entry.cached = Some(Cached { generation, token, status: status.clone() });
    }
    Ok(status)
}
