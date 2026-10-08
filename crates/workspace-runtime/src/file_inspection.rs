use shared_errors::{Error, Result};
use shared_types::{FileBlame, FileHistoryEntry};

use crate::graph_cache::GraphCacheService;

const HEAD_REVISION: &str = "HEAD";
const HISTORY_KIND: &str = "history";
const BLAME_KIND: &str = "blame";

pub fn history(
    repository: &str,
    path: &str,
    revision: Option<&str>,
    cache: Option<&GraphCacheService>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<FileHistoryEntry>> {
    let selected = match revision {
        Some(value) => value,
        None => HEAD_REVISION,
    };
    let oid = git_engine::resolve_revision(repository, selected)?;
    let key = store::file_inspection_cache_key(repository, &oid, path, HISTORY_KIND);
    if let Some(cache) = cache {
        checkpoint()?;
        if let Some(found) = store::get_file_inspection_cache(cache.database(), &key)? {
            return Ok(found);
        }
    }
    let entries = git_engine::file_history(repository, path, Some(&oid), checkpoint)?;
    if let Some(cache) = cache {
        checkpoint()?;
        store::put_file_inspection_cache(cache.database(), &key, &entries)?;
    }
    Ok(entries)
}

pub fn blame(
    repository: &str,
    path: &str,
    revision: Option<&str>,
    cache: Option<&GraphCacheService>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<FileBlame> {
    let selected = match revision {
        Some(value) => value,
        None => HEAD_REVISION,
    };
    let oid = git_engine::resolve_revision(repository, selected)?;
    let key = store::file_inspection_cache_key(repository, &oid, path, BLAME_KIND);
    if let Some(cache) = cache {
        checkpoint()?;
        if let Some(found) = store::get_file_inspection_cache(cache.database(), &key)? {
            return Ok(found);
        }
    }
    let lines = git_engine::file_blame(repository, path, Some(&oid), checkpoint)?;
    if let Some(cache) = cache {
        checkpoint()?;
        store::put_file_inspection_cache(cache.database(), &key, &lines)?;
    }
    Ok(lines)
}
