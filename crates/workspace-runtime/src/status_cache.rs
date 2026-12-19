use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

use shared_errors::{Error, Result};
use shared_types::RepositoryStatus;

const STATUS_CACHE_OPERATION: &str = "status_cache";
const STATUS_CACHE_POISONED: &str = "status cache lock poisoned";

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

#[cfg(feature = "test-support")]
static MISSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "test-support")]
pub fn status_cache_misses_for_test() -> usize {
    MISSES.load(std::sync::atomic::Ordering::Acquire)
}

fn roots() -> Result<MutexGuard<'static, HashMap<PathBuf, Root>>> {
    ROOTS.lock().map_err(|_| Error::Git {
        operation: STATUS_CACHE_OPERATION,
        detail: STATUS_CACHE_POISONED.to_owned(),
    })
}

pub struct WatchPresence {
    roots: Vec<PathBuf>,
}

impl WatchPresence {
    pub fn register(watched: &[PathBuf]) -> Result<Self> {
        let mut guard = roots()?;
        for path in watched {
            guard.entry(path.clone()).or_default().watchers += 1;
        }
        Ok(Self { roots: watched.to_vec() })
    }
}

impl Drop for WatchPresence {
    fn drop(&mut self) {
        let Ok(mut guard) = roots() else {
            return;
        };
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
    }
}

pub fn invalidate(watched: &[PathBuf]) {
    let Ok(mut guard) = roots() else {
        return;
    };
    for path in watched {
        if let Some(root) = guard.get_mut(path) {
            root.generation = root.generation.wrapping_add(1);
            root.cached = None;
        }
    }
}

fn watched_generation(root: &Path) -> Result<Option<u64>> {
    Ok(roots()?.get(root).filter(|entry| entry.watchers > 0).map(|entry| entry.generation))
}

pub fn read_status(
    path: &str,
    lookup: StatusLookup,
    read: impl FnOnce() -> Result<RepositoryStatus>,
) -> Result<RepositoryStatus> {
    let Ok(root) = Path::new(path).canonicalize() else {
        return read();
    };
    let Some(generation) = watched_generation(&root)? else {
        return read();
    };
    let Ok(token) = git_engine::get_repository_change_token(path) else {
        return read();
    };
    if lookup == StatusLookup::Use
        && let Some(entry) = roots()?.get(&root).and_then(|entry| entry.cached.as_ref())
        && entry.generation == generation
        && entry.token == token
    {
        return Ok(entry.status.clone());
    }
    #[cfg(feature = "test-support")]
    MISSES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let status = read()?;
    if let Some(entry) = roots()?.get_mut(&root)
        && entry.generation == generation
    {
        entry.cached = Some(Cached { generation, token, status: status.clone() });
    }
    Ok(status)
}
