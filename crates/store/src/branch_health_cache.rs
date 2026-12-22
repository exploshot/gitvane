use redb::ReadableDatabase;
use redb::{Database, TableHandle};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::BranchClassification;

use crate::error::store_err;
use crate::schema::BRANCH_HEALTH_CACHE_TABLE;

const MAX_CACHE_BYTES: usize = 16 * 1_048_576;
const MAX_CACHE_ROWS: usize = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchHealthSnapshot {
    pub divergences: Vec<(usize, usize)>,
    pub classifications: Vec<BranchClassification>,
}

#[derive(Serialize, Deserialize)]
struct CachedHealth {
    signature: String,
    snapshot: BranchHealthSnapshot,
}

fn cache_key(repository_id: &str) -> String {
    format!("{:x}", Sha256::digest(repository_id.as_bytes()))
}

pub fn get_branch_health_cache(
    database: &Database,
    repository_id: &str,
    signature: &str,
) -> Result<Option<BranchHealthSnapshot>, Error> {
    let table_name = BRANCH_HEALTH_CACHE_TABLE.name();
    let transaction = database.begin_read().map_err(store_err("begin_read", table_name))?;
    let table = transaction
        .open_table(BRANCH_HEALTH_CACHE_TABLE)
        .map_err(store_err("open_table", table_name))?;
    let key = cache_key(repository_id);
    let value = table.get(key.as_str()).map_err(store_err("get", table_name))?;
    let Some(value) = value else { return Ok(None) };
    if value.value().len() > MAX_CACHE_BYTES {
        return Ok(None);
    }
    let Ok(cached) = serde_json::from_slice::<CachedHealth>(value.value()) else { return Ok(None) };
    if cached.signature != signature || cached.snapshot.divergences.len() > MAX_CACHE_ROWS {
        return Ok(None);
    }
    Ok(Some(cached.snapshot))
}

pub fn put_branch_health_cache(
    database: &Database,
    repository_id: &str,
    signature: &str,
    snapshot: &BranchHealthSnapshot,
) -> Result<(), Error> {
    let table_name = BRANCH_HEALTH_CACHE_TABLE.name();
    if snapshot.divergences.len() > MAX_CACHE_ROWS {
        return Err(store_err("cache_oversized", table_name)(snapshot.divergences.len()));
    }
    let mut cached = CachedHealth { signature: signature.to_owned(), snapshot: snapshot.clone() };
    let mut value = serde_json::to_vec(&cached).map_err(store_err("encode", table_name))?;
    if value.len() > MAX_CACHE_BYTES {
        cached.snapshot.classifications.clear();
        value = serde_json::to_vec(&cached).map_err(store_err("encode", table_name))?;
    }
    if value.len() > MAX_CACHE_BYTES {
        return Err(store_err("cache_oversized", table_name)(value.len()));
    }
    let transaction = database.begin_write().map_err(store_err("begin_write", table_name))?;
    {
        let mut table = transaction
            .open_table(BRANCH_HEALTH_CACHE_TABLE)
            .map_err(store_err("open_table", table_name))?;
        table
            .insert(cache_key(repository_id).as_str(), value.as_slice())
            .map_err(store_err("insert", table_name))?;
    }
    transaction.commit().map_err(store_err("commit", table_name))
}
