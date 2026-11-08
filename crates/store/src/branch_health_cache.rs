use redb::ReadableDatabase;
use redb::{Database, TableHandle};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::error::store_err;
use crate::schema::BRANCH_HEALTH_CACHE_TABLE;

const MAX_CACHE_BYTES: usize = 1_048_576;
const MAX_CACHE_ROWS: usize = 5_000;

#[derive(Serialize, Deserialize)]
struct CachedHealth {
    signature: String,
    divergences: Vec<(usize, usize)>,
}

fn cache_key(repository_id: &str) -> String {
    format!("{:x}", Sha256::digest(repository_id.as_bytes()))
}

pub fn get_branch_health_cache(
    database: &Database,
    repository_id: &str,
    signature: &str,
) -> Result<Option<Vec<(usize, usize)>>, Error> {
    let transaction =
        database.begin_read().map_err(store_err("begin_read", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    let table = transaction
        .open_table(BRANCH_HEALTH_CACHE_TABLE)
        .map_err(store_err("open_table", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    let key = cache_key(repository_id);
    let value =
        table.get(key.as_str()).map_err(store_err("get", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    let Some(value) = value else { return Ok(None) };
    if value.value().len() > MAX_CACHE_BYTES {
        return Ok(None);
    }
    let Ok(cached) = serde_json::from_slice::<CachedHealth>(value.value()) else { return Ok(None) };
    if cached.signature != signature {
        return Ok(None);
    }
    if cached.divergences.len() > MAX_CACHE_ROWS {
        return Ok(None);
    }
    Ok(Some(cached.divergences))
}

pub fn put_branch_health_cache(
    database: &Database,
    repository_id: &str,
    signature: &str,
    divergences: &[(usize, usize)],
) -> Result<(), Error> {
    if divergences.len() > MAX_CACHE_ROWS {
        return Err(store_err("cache_oversized", BRANCH_HEALTH_CACHE_TABLE.name())(
            divergences.len(),
        ));
    }
    let value = serde_json::to_vec(&CachedHealth {
        signature: signature.to_owned(),
        divergences: divergences.to_vec(),
    })
    .map_err(store_err("encode", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    if value.len() > MAX_CACHE_BYTES {
        return Err(store_err("cache_oversized", BRANCH_HEALTH_CACHE_TABLE.name())(value.len()));
    }
    let transaction = database
        .begin_write()
        .map_err(store_err("begin_write", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    {
        let mut table = transaction
            .open_table(BRANCH_HEALTH_CACHE_TABLE)
            .map_err(store_err("open_table", BRANCH_HEALTH_CACHE_TABLE.name()))?;
        table
            .insert(cache_key(repository_id).as_str(), value.as_slice())
            .map_err(store_err("insert", BRANCH_HEALTH_CACHE_TABLE.name()))?;
    }
    transaction.commit().map_err(store_err("commit", BRANCH_HEALTH_CACHE_TABLE.name()))
}
