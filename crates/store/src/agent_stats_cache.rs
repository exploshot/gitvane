use redb::ReadableDatabase;
use redb::TableHandle;
use shared_errors::{Error, Result};
use shared_types::agent_runtime::validate_repository_id;
use shared_types::repository_insights::RepositoryAgentRunStats;

use crate::StoreHandle;
use crate::error::{store_err, store_failure};
use crate::schema::AGENT_RUN_STATS_CACHE_TABLE;

const ENCODE_OPERATION: &str = "encode_agent_run_stats";
const DECODE_OPERATION: &str = "decode_agent_run_stats";
const CACHE_MISMATCH: &str = "cached repository identity does not match its key";

fn cache_error(operation: &'static str, detail: String) -> Error {
    store_failure(operation, AGENT_RUN_STATS_CACHE_TABLE.name(), &detail)
}

pub fn put_agent_run_stats_cache(
    database: &StoreHandle,
    stats: &RepositoryAgentRunStats,
) -> Result<()> {
    validate_repository_id(&stats.repository_id)?;
    let bytes = serde_json::to_vec(stats)
        .map_err(|error| cache_error(ENCODE_OPERATION, error.to_string()))?;
    let write = database
        .begin_write()
        .map_err(store_err("begin_write", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    {
        let mut table = write
            .open_table(AGENT_RUN_STATS_CACHE_TABLE)
            .map_err(store_err("open_table", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
        table
            .insert(stats.repository_id.as_str(), bytes.as_slice())
            .map_err(store_err("insert", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    }
    write.commit().map_err(store_err("commit", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    Ok(())
}

pub fn get_agent_run_stats_cache(
    database: &StoreHandle,
    repository_id: &str,
) -> Result<Option<RepositoryAgentRunStats>> {
    validate_repository_id(repository_id)?;
    let read = database
        .begin_read()
        .map_err(store_err("begin_read", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    let table = read
        .open_table(AGENT_RUN_STATS_CACHE_TABLE)
        .map_err(store_err("open_table", AGENT_RUN_STATS_CACHE_TABLE.name()))?;
    let Some(value) =
        table.get(repository_id).map_err(store_err("get", AGENT_RUN_STATS_CACHE_TABLE.name()))?
    else {
        return Ok(None);
    };
    let stats: RepositoryAgentRunStats = serde_json::from_slice(value.value())
        .map_err(|error| cache_error(DECODE_OPERATION, error.to_string()))?;
    if stats.repository_id != repository_id {
        return Err(cache_error(DECODE_OPERATION, CACHE_MISMATCH.to_owned()));
    }
    Ok(Some(stats))
}
