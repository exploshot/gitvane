use std::fmt::Display;
use std::io::Write;

use redb::Database;
use shared_errors::{Error, Result};

pub const CACHE_COMPACTION_FLOOR_BYTES: u64 = 8 * 1024 * 1024;
pub const CACHE_COMPACTION_LIVE_RATIO_PERCENT: u64 = 200;

const RATIO_SCALE_PERCENT: u64 = 100;
const COMPACTION_OPERATION: &str = "cache_compaction";
const COMPACTION_SUBJECT: &str = "cache_compaction";
const DIAGNOSTIC_WRITE_OPERATION: &str = "cache_compaction_diagnostic";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CacheCompaction {
    #[default]
    NotAttempted,
    BelowFloor {
        file_bytes: u64,
    },
    WithinRatio {
        file_bytes: u64,
        live_bytes: u64,
    },
    Reclaimed {
        file_bytes: u64,
        live_bytes: u64,
    },
    Exhausted {
        file_bytes: u64,
        live_bytes: u64,
    },
    Failed {
        file_bytes: u64,
        live_bytes: u64,
        detail: String,
    },
}

pub(crate) fn compact_if_fragmented(
    database: &mut Database,
    file_bytes: u64,
) -> Result<CacheCompaction> {
    if file_bytes < CACHE_COMPACTION_FLOOR_BYTES {
        return Ok(CacheCompaction::BelowFloor { file_bytes });
    }
    let live_bytes = live_bytes(database)?;
    let ceiling = live_bytes
        .checked_mul(CACHE_COMPACTION_LIVE_RATIO_PERCENT)
        .map(|scaled| scaled / RATIO_SCALE_PERCENT)
        .ok_or_else(|| compaction_error("cache live ratio ceiling overflows u64"))?;
    if file_bytes <= ceiling {
        return Ok(CacheCompaction::WithinRatio { file_bytes, live_bytes });
    }
    match database.compact() {
        Ok(true) => Ok(CacheCompaction::Reclaimed { file_bytes, live_bytes }),
        Ok(false) => Ok(CacheCompaction::Exhausted { file_bytes, live_bytes }),
        Err(error) => {
            Ok(CacheCompaction::Failed { file_bytes, live_bytes, detail: error.to_string() })
        }
    }
}

pub(crate) fn report(outcome: &CacheCompaction) -> Result<()> {
    let CacheCompaction::Failed { file_bytes, live_bytes, detail } = outcome else {
        return Ok(());
    };
    let diagnostic =
        compaction_error(&format!("{detail} (file {file_bytes} bytes, live {live_bytes} bytes)"));
    writeln!(std::io::stderr().lock(), "{diagnostic}")
        .map_err(|error| store_failure(DIAGNOSTIC_WRITE_OPERATION, error))
}

fn live_bytes(database: &Database) -> Result<u64> {
    let write = database.begin_write().map_err(|error| store_failure("begin_write", error))?;
    let stats = write.stats().map_err(|error| store_failure("stats", error))?;
    let allocated_pages = stats.allocated_pages();
    let page_bytes =
        u64::try_from(stats.page_size()).map_err(|error| store_failure("page_size", error))?;
    write.abort().map_err(|error| store_failure("abort", error))?;
    allocated_pages
        .checked_mul(page_bytes)
        .ok_or_else(|| compaction_error("cache live byte total overflows u64"))
}

fn compaction_error(detail: &str) -> Error {
    Error::Store {
        operation: COMPACTION_OPERATION,
        table: COMPACTION_SUBJECT.to_owned(),
        detail: detail.to_owned(),
    }
}

fn store_failure(operation: &'static str, error: impl Display) -> Error {
    Error::Store { operation, table: COMPACTION_SUBJECT.to_owned(), detail: error.to_string() }
}
