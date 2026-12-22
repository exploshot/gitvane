use std::path::Path;

use redb::{Database, WriteTransaction};
use shared_errors::Result;

use crate::StoreHandle;
use crate::error::{store_err, store_failure};

pub const CACHE_COMPACTION_FLOOR_BYTES: u64 = 8 * 1024 * 1024;
pub const CACHE_COMPACTION_LIVE_RATIO_PERCENT: u64 = 200;

const RATIO_SCALE_PERCENT: u64 = 100;
const COMPACTION_OPERATION: &str = "cache_compaction";
const COMPACTION_SUBJECT: &str = "cache_compaction";

pub(crate) fn seal(mut write: WriteTransaction) -> Result<()> {
    write.set_quick_repair(true);
    write.commit().map_err(store_err("commit", COMPACTION_SUBJECT))
}

pub(crate) fn compact(cache: &StoreHandle, path: &Path, compacted: &Path) -> Result<bool> {
    let file_bytes =
        std::fs::metadata(path).map_err(store_err("measure_cache", COMPACTION_SUBJECT))?.len();
    if file_bytes < CACHE_COMPACTION_FLOOR_BYTES {
        return Ok(false);
    }
    cache.replace_once(|opened| {
        if !is_fragmented(opened, file_bytes)? {
            return Ok(None);
        }
        seal(begin_write(opened)?)?;
        let outcome = compacted_copy(path, compacted);
        if !matches!(outcome, Ok(Some(_))) {
            remove_compacted(compacted)?;
        }
        outcome
    })
}

fn compacted_copy(path: &Path, compacted: &Path) -> Result<Option<Database>> {
    std::fs::copy(path, compacted).map_err(store_err("copy_cache", COMPACTION_SUBJECT))?;
    let mut copy = Database::open(compacted).map_err(store_err("open", COMPACTION_SUBJECT))?;
    if !copy.compact().map_err(store_err("compact", COMPACTION_SUBJECT))? {
        return Ok(None);
    }
    std::fs::rename(compacted, path).map_err(store_err("replace_cache", COMPACTION_SUBJECT))?;
    Ok(Some(copy))
}

pub(crate) fn remove_compacted(compacted: &Path) -> Result<()> {
    match std::fs::remove_file(compacted) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(store_err("remove_compacted_cache", COMPACTION_SUBJECT)(error))
        }
        Ok(()) | Err(_) => Ok(()),
    }
}

fn begin_write(database: &Database) -> Result<WriteTransaction> {
    database.begin_write().map_err(store_err("begin_write", COMPACTION_SUBJECT))
}

fn is_fragmented(database: &Database, file_bytes: u64) -> Result<bool> {
    let ceiling = live_bytes(database)?
        .checked_mul(CACHE_COMPACTION_LIVE_RATIO_PERCENT)
        .map(|scaled| scaled / RATIO_SCALE_PERCENT)
        .ok_or_else(|| {
            store_failure(
                COMPACTION_OPERATION,
                COMPACTION_SUBJECT,
                "cache live ratio ceiling overflows u64",
            )
        })?;
    Ok(file_bytes > ceiling)
}

fn live_bytes(database: &Database) -> Result<u64> {
    let write = begin_write(database)?;
    let stats = write.stats().map_err(store_err("stats", COMPACTION_SUBJECT))?;
    let allocated_pages = stats.allocated_pages();
    let page_bytes =
        u64::try_from(stats.page_size()).map_err(store_err("page_size", COMPACTION_SUBJECT))?;
    write.abort().map_err(store_err("abort", COMPACTION_SUBJECT))?;
    allocated_pages.checked_mul(page_bytes).ok_or_else(|| {
        store_failure(
            COMPACTION_OPERATION,
            COMPACTION_SUBJECT,
            "cache live byte total overflows u64",
        )
    })
}
