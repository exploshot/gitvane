use std::path::Path;

use redb::{Database, ReadableDatabase, WriteTransaction};
use shared_errors::Result;

use crate::StoreHandle;
use crate::error::{store_err, store_failure};
use crate::schema::META_TABLE;

pub const CACHE_COMPACTION_FLOOR_BYTES: u64 = 8 * 1024 * 1024;
pub const CACHE_COMPACTION_LIVE_RATIO_PERCENT: u64 = 200;

const RATIO_SCALE_PERCENT: u64 = 100;
const COMPACTION_OPERATION: &str = "cache_compaction";
const COMPACTION_SUBJECT: &str = "cache_compaction";
const MEASURED_KEY: &str = "cache_measured_mebibytes";
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheCompaction {
    NotDue,
    Compacted,
    Interrupted,
}

pub(crate) fn seal(mut write: WriteTransaction) -> Result<()> {
    write.set_quick_repair(true);
    write.commit().map_err(store_err("commit", COMPACTION_SUBJECT))
}

pub(crate) fn compact(
    cache: &StoreHandle,
    path: &Path,
    compacted: &Path,
) -> Result<CacheCompaction> {
    let bytes = file_bytes(path)?;
    if cache.is_compacted()
        || bytes < CACHE_COMPACTION_FLOOR_BYTES
        || measured_mebibytes(cache)?.is_some_and(|measured| mebibytes(bytes) <= measured)
    {
        return Ok(CacheCompaction::NotDue);
    }
    let (write, sealed) =
        cache.begin_counted().map_err(store_err("begin_write", COMPACTION_SUBJECT))?;
    seal(write)?;
    let outcome = compact_copy(cache, sealed, path, compacted);
    if !matches!(outcome, Ok(CacheCompaction::Compacted)) {
        remove_compacted(compacted)?;
    }
    let outcome = outcome?;
    if outcome != CacheCompaction::Interrupted {
        record_measured(cache, mebibytes(file_bytes(path)?))?;
    }
    Ok(outcome)
}

fn compact_copy(
    cache: &StoreHandle,
    sealed: u64,
    path: &Path,
    compacted: &Path,
) -> Result<CacheCompaction> {
    std::fs::copy(path, compacted).map_err(store_err("copy_cache", COMPACTION_SUBJECT))?;
    if cache.writes_begun() != sealed {
        return Ok(CacheCompaction::Interrupted);
    }
    let mut copy = Database::open(compacted).map_err(store_err("open", COMPACTION_SUBJECT))?;
    if !is_fragmented(&copy, file_bytes(compacted)?)?
        || !copy.compact().map_err(store_err("compact", COMPACTION_SUBJECT))?
    {
        return Ok(CacheCompaction::NotDue);
    }
    let replaced = cache.replace_unless_written(sealed, || {
        std::fs::rename(compacted, path).map_err(store_err("replace_cache", COMPACTION_SUBJECT))?;
        Ok(copy)
    })?;
    Ok(if replaced { CacheCompaction::Compacted } else { CacheCompaction::Interrupted })
}

fn file_bytes(path: &Path) -> Result<u64> {
    Ok(std::fs::metadata(path).map_err(store_err("measure_cache", COMPACTION_SUBJECT))?.len())
}

fn mebibytes(bytes: u64) -> u64 {
    bytes / BYTES_PER_MEBIBYTE
}

fn measured_mebibytes(cache: &StoreHandle) -> Result<Option<u64>> {
    let read = cache.begin_read().map_err(store_err("begin_read", COMPACTION_SUBJECT))?;
    let table = read.open_table(META_TABLE).map_err(store_err("open_table", COMPACTION_SUBJECT))?;
    let measured = table.get(MEASURED_KEY).map_err(store_err("get", COMPACTION_SUBJECT))?;
    Ok(measured.map(|guard| u64::from(guard.value())))
}

fn record_measured(cache: &StoreHandle, measured: u64) -> Result<()> {
    let measured =
        u32::try_from(measured).map_err(store_err("measure_cache", COMPACTION_SUBJECT))?;
    let write = cache.begin_write().map_err(store_err("begin_write", COMPACTION_SUBJECT))?;
    write
        .open_table(META_TABLE)
        .map_err(store_err("open_table", COMPACTION_SUBJECT))?
        .insert(MEASURED_KEY, measured)
        .map_err(store_err("insert", COMPACTION_SUBJECT))?;
    write.commit().map_err(store_err("commit", COMPACTION_SUBJECT))
}

pub(crate) fn remove_compacted(compacted: &Path) -> Result<()> {
    match std::fs::remove_file(compacted) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(store_err("remove_compacted_cache", COMPACTION_SUBJECT)(error))
        }
        Ok(()) | Err(_) => Ok(()),
    }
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
    let write = database.begin_write().map_err(store_err("begin_write", COMPACTION_SUBJECT))?;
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
