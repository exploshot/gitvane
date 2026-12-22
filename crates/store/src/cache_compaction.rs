use std::io::Write;

use redb::{Database, WriteTransaction};
use shared_errors::Result;

use crate::error::{store_err, store_failure};
use crate::schema::META_TABLE;

pub const CACHE_COMPACTION_FLOOR_BYTES: u64 = 8 * 1024 * 1024;
pub const CACHE_COMPACTION_LIVE_RATIO_PERCENT: u64 = 200;

const RATIO_SCALE_PERCENT: u64 = 100;
const COMPACTION_DUE_KEY: &str = "cache_compaction_due";
const COMPACTION_DUE: u32 = 1;
const COMPACTION_OPERATION: &str = "cache_compaction";
const COMPACTION_SUBJECT: &str = "cache_compaction";
const DIAGNOSTIC_WRITE_OPERATION: &str = "cache_compaction_diagnostic";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CacheCompaction {
    #[default]
    NotDue,
    Reclaimed,
    Exhausted,
    Failed {
        detail: String,
    },
}

pub(crate) fn seal(database: &Database) -> Result<()> {
    commit_sealed(begin_write(database)?)
}

pub(crate) fn mark_if_fragmented(database: &Database, file_bytes: u64) -> Result<()> {
    if file_bytes < CACHE_COMPACTION_FLOOR_BYTES || !is_fragmented(database, file_bytes)? {
        return Ok(());
    }
    let write = begin_write(database)?;
    write
        .open_table(META_TABLE)
        .map_err(store_err("open_table", COMPACTION_SUBJECT))?
        .insert(COMPACTION_DUE_KEY, COMPACTION_DUE)
        .map_err(store_err("insert", COMPACTION_SUBJECT))?;
    commit_sealed(write)
}

pub(crate) fn compact_if_due(database: &mut Database) -> Result<CacheCompaction> {
    let write = begin_write(database)?;
    let due = write
        .open_table(META_TABLE)
        .map_err(store_err("open_table", COMPACTION_SUBJECT))?
        .remove(COMPACTION_DUE_KEY)
        .map_err(store_err("remove", COMPACTION_SUBJECT))?
        .is_some();
    if !due {
        write.abort().map_err(store_err("abort", COMPACTION_SUBJECT))?;
        return Ok(CacheCompaction::NotDue);
    }
    write.commit().map_err(store_err("commit", COMPACTION_SUBJECT))?;
    Ok(match database.compact() {
        Ok(true) => CacheCompaction::Reclaimed,
        Ok(false) => CacheCompaction::Exhausted,
        Err(error) => CacheCompaction::Failed { detail: error.to_string() },
    })
}

pub(crate) fn report(outcome: &CacheCompaction) -> Result<()> {
    let CacheCompaction::Failed { detail } = outcome else {
        return Ok(());
    };
    let diagnostic = store_failure(COMPACTION_OPERATION, COMPACTION_SUBJECT, detail);
    writeln!(std::io::stderr().lock(), "{diagnostic}")
        .map_err(store_err(DIAGNOSTIC_WRITE_OPERATION, COMPACTION_SUBJECT))
}

fn begin_write(database: &Database) -> Result<WriteTransaction> {
    database.begin_write().map_err(store_err("begin_write", COMPACTION_SUBJECT))
}

fn commit_sealed(mut write: WriteTransaction) -> Result<()> {
    write.set_quick_repair(true);
    write.commit().map_err(store_err("commit", COMPACTION_SUBJECT))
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
