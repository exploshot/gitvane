use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git2::Oid;
use shared_errors::Error;

use super::STATUSES_OPERATION;
use super::index_file::Stat;

const MAX_REPOSITORIES: usize = 64;
const SETTLED_AFTER: Duration = Duration::from_secs(2);
const POISONED: &str = "the refreshed file times are unavailable";

pub(super) type RefreshedStats = HashMap<Vec<u8>, (Oid, Stat)>;

// Reads never write the index: see NGG-3276, NGG-3278, NGG-4263
static REFRESHED: LazyLock<Mutex<HashMap<PathBuf, Arc<RefreshedStats>>>> =
    LazyLock::new(Mutex::default);

fn refreshed() -> Result<MutexGuard<'static, HashMap<PathBuf, Arc<RefreshedStats>>>, Error> {
    REFRESHED
        .lock()
        .map_err(|_| Error::Git { operation: STATUSES_OPERATION, detail: POISONED.to_owned() })
}

pub(super) fn known(git_dir: &Path) -> Result<Option<Arc<RefreshedStats>>, Error> {
    Ok(refreshed()?.get(git_dir).cloned())
}

pub(super) fn replace(git_dir: &Path, stats: RefreshedStats) -> Result<(), Error> {
    let mut repositories = refreshed()?;
    if stats.is_empty() {
        repositories.remove(git_dir);
        return Ok(());
    }
    if repositories.len() >= MAX_REPOSITORIES && !repositories.contains_key(git_dir) {
        repositories.clear();
    }
    repositories.insert(git_dir.to_path_buf(), Arc::new(stats));
    Ok(())
}

pub(super) fn settled_seconds() -> Result<u32, Error> {
    let settled = SystemTime::now()
        .checked_sub(SETTLED_AFTER)
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .ok_or_else(|| Error::Git { operation: STATUSES_OPERATION, detail: POISONED.to_owned() })?;
    Ok(settled.as_secs() as u32)
}

pub(super) fn is_settled(stat: &Stat, settled: u32) -> bool {
    stat.mtime.0 < settled && stat.ctime.0 < settled
}
