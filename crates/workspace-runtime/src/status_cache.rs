use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use shared_errors::{Error, Result};
use shared_types::RepositoryStatus;

const STATUS_CACHE_OPERATION: &str = "status_cache";
const STATUS_CACHE_POISONED: &str = "status cache lock poisoned";
const GIT_ENTRY: &str = ".git";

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

fn roots() -> Result<MutexGuard<'static, HashMap<PathBuf, Root>>> {
    ROOTS.lock().map_err(|_| Error::Git {
        operation: STATUS_CACHE_OPERATION,
        detail: STATUS_CACHE_POISONED.to_owned(),
    })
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

// see NGG-4248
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

pub fn invalidate_event(
    watched: &[PathBuf],
    result: &notify::Result<notify::Event>,
    relevant: &Result<bool>,
) -> Result<()> {
    if !event_invalidates(result) || matches!(relevant, Ok(false)) {
        return Ok(());
    }
    match (result, relevant) {
        (Ok(event), Ok(true)) if !event.need_rescan() => {
            invalidate(&touched_roots(watched, &event.paths))
        }
        _ => invalidate(watched),
    }
}

fn touched_roots(watched: &[PathBuf], paths: &[PathBuf]) -> Vec<PathBuf> {
    let content_roots = |path: &PathBuf| {
        watched
            .iter()
            .filter(|root| path.starts_with(root) && !path.starts_with(root.join(GIT_ENTRY)))
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut touched = Vec::new();
    for path in paths {
        let roots = content_roots(path);
        if roots.is_empty() {
            return watched.to_vec();
        }
        touched.extend(roots);
    }
    touched
}

fn watched_generation(root: &Path) -> Result<Option<u64>> {
    Ok(roots()?.get(root).filter(|entry| entry.watchers > 0).map(|entry| entry.generation))
}

fn cache_key(path: &str) -> Result<Option<String>> {
    match git_engine::get_repository_change_token(path) {
        Ok(token) => Ok(Some(token)),
        Err(error @ Error::RepositoryPathUnavailable { .. }) => Err(error),
        Err(error) => {
            eprintln!("status cache change token unavailable for {path}: {error}");
            Ok(None)
        }
    }
}

fn canonical_root(path: &str) -> Result<PathBuf> {
    Path::new(path).canonicalize().map_err(|error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::NotADirectory => {
            Error::RepositoryPathUnavailable { path: PathBuf::from(path) }
        }
        _ => Error::Git { operation: STATUS_CACHE_OPERATION, detail: error.to_string() },
    })
}

pub fn read_status(
    path: &str,
    lookup: StatusLookup,
    read: impl FnOnce() -> Result<RepositoryStatus>,
) -> Result<RepositoryStatus> {
    if roots()?.is_empty() {
        return read();
    }
    let root = canonical_root(path)?;
    let Some(generation) = watched_generation(&root)? else {
        return read();
    };
    let Some(token) = cache_key(path)? else {
        return read();
    };
    if lookup == StatusLookup::Use
        && let Some(entry) = roots()?.get(&root).and_then(|entry| entry.cached.as_ref())
        && entry.generation == generation
        && entry.token == token
    {
        return Ok(entry.status.clone());
    }
    let status = read()?;
    if let Some(entry) = roots()?.get_mut(&root)
        && entry.generation == generation
    {
        entry.cached = Some(Cached { generation, token, status: status.clone() });
    }
    Ok(status)
}
