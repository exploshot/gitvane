use redb::ReadableDatabase;
use redb::{Database, TableHandle};
use shared_errors::Result;
use shared_types::repository_insights::HistorySizeReport;

use crate::error::{store_err, store_failure};
use crate::schema::HISTORY_SIZE_CACHE_TABLE;

const VALUE_LIMIT_BYTES: usize = 1024 * 1024;
const ENCODING_VERSION: u8 = 2;
const PREVIOUS_ENCODING_VERSION: u8 = 1;

pub fn get_history_size_report(
    database: &Database,
    repository_id: &str,
    snapshot: &str,
) -> Result<Option<HistorySizeReport>> {
    let read =
        database.begin_read().map_err(store_err("begin_read", HISTORY_SIZE_CACHE_TABLE.name()))?;
    let table = read
        .open_table(HISTORY_SIZE_CACHE_TABLE)
        .map_err(store_err("open_table", HISTORY_SIZE_CACHE_TABLE.name()))?;
    let Some(value) =
        table.get(repository_id).map_err(store_err("get", HISTORY_SIZE_CACHE_TABLE.name()))?
    else {
        return Ok(None);
    };
    let bytes = value.value();
    if bytes.len() > VALUE_LIMIT_BYTES {
        return Err(store_failure(
            "decode",
            HISTORY_SIZE_CACHE_TABLE.name(),
            "history size cache encoding is invalid",
        ));
    }
    if bytes.first().copied() == Some(PREVIOUS_ENCODING_VERSION) {
        return Ok(None);
    }
    if bytes.first().copied() != Some(ENCODING_VERSION) {
        return Err(store_failure(
            "decode",
            HISTORY_SIZE_CACHE_TABLE.name(),
            "history size cache encoding is invalid",
        ));
    }
    let report: HistorySizeReport = serde_json::from_slice(&bytes[1..])
        .map_err(store_err("decode", HISTORY_SIZE_CACHE_TABLE.name()))?;
    if report.schema_version != shared_types::repository_insights::SIZE_INSIGHT_SCHEMA_VERSION {
        return Ok(None);
    }
    if report.snapshot != snapshot {
        return Ok(None);
    }
    Ok(Some(report))
}

pub fn put_history_size_report(
    database: &Database,
    repository_id: &str,
    report: &HistorySizeReport,
) -> Result<()> {
    let body =
        serde_json::to_vec(report).map_err(store_err("encode", HISTORY_SIZE_CACHE_TABLE.name()))?;
    if body.len() >= VALUE_LIMIT_BYTES {
        return Err(store_failure(
            "encode",
            HISTORY_SIZE_CACHE_TABLE.name(),
            "history size cache value exceeds its budget",
        ));
    }
    let mut value = Vec::with_capacity(body.len() + 1);
    value.push(ENCODING_VERSION);
    value.extend(body);
    let write = database
        .begin_write()
        .map_err(store_err("begin_write", HISTORY_SIZE_CACHE_TABLE.name()))?;
    {
        let mut table = write
            .open_table(HISTORY_SIZE_CACHE_TABLE)
            .map_err(store_err("open_table", HISTORY_SIZE_CACHE_TABLE.name()))?;
        table
            .insert(repository_id, value.as_slice())
            .map_err(store_err("insert", HISTORY_SIZE_CACHE_TABLE.name()))?;
    }
    write.commit().map_err(store_err("commit", HISTORY_SIZE_CACHE_TABLE.name()))?;
    Ok(())
}
