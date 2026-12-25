use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git2::{Config, ErrorCode, IndexTime, Oid, Repository};
use shared_errors::Error;

use super::index_file::{Stat, is_plain_index};
use super::{STATUS_CONFIG_OPERATION, STATUS_INDEX_OPERATION, STATUSES_OPERATION};
use crate::GitEnvironmentPolicy;
use crate::discard::index_entry;
use crate::external_filter::commit_index;
use crate::repository::{git_err, index_path};

const MAX_REPOSITORIES: usize = 64;
const SETTLED_AFTER: Duration = Duration::from_secs(2);
const OPTIONAL_LOCKS: &str = "GIT_OPTIONAL_LOCKS";
const POISONED: &str = "the refreshed file times are unavailable";

pub(super) type RefreshedStats = HashMap<Vec<u8>, Refreshed>;

#[derive(Clone, Copy)]
pub(super) struct Refreshed {
    pub(super) id: Oid,
    pub(super) mode: u32,
    pub(super) stat: Stat,
}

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

pub(super) fn write_to_index(repo: &Repository) -> Result<(), Error> {
    if let Some(setting) = std::env::var_os(OPTIONAL_LOCKS) {
        let allowed =
            Config::parse_bool(setting).map_err(|error| git_err(STATUS_CONFIG_OPERATION, error))?;
        if !allowed {
            return Ok(());
        }
    }
    let Some(refreshed) = known(repo.path())? else {
        return Ok(());
    };
    let failed = |error| git_err(STATUS_INDEX_OPERATION, error);
    let mut index = repo.index().map_err(failed)?;
    let lock = match index.transaction() {
        Ok(lock) => lock,
        Err(error) if error.code() == ErrorCode::Locked => return Ok(()),
        Err(error) => return Err(failed(error)),
    };
    if !is_plain_index(&index_path(repo), repo.object_format())? {
        return Ok(());
    }
    index.read(true).map_err(failed)?;
    for (path, Refreshed { id, mode, stat }) in refreshed.iter() {
        let mut entry = index_entry(path.clone(), *id, *mode);
        entry.mtime = IndexTime::new(stat.mtime.0 as i32, stat.mtime.1);
        entry.ctime = IndexTime::new(stat.ctime.0 as i32, stat.ctime.1);
        entry.dev = stat.dev;
        entry.ino = stat.ino;
        entry.uid = stat.uid;
        entry.gid = stat.gid;
        entry.file_size = stat.size;
        index.refresh_stat(&entry).map_err(failed)?;
    }
    commit_index(repo, GitEnvironmentPolicy::ScrubInherited, lock)
}
