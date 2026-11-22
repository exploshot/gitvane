use redb::ReadableDatabase;
use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::dependency_insights::RegistryReleases;

use crate::error::store_err;
use crate::schema::REGISTRY_RELEASE_CACHE_TABLE;

const MAX_CACHE_BYTES: usize = 4 * 1_048_576;
const MAX_CACHE_ROWS: u64 = 5_000;

#[derive(Serialize, Deserialize)]
struct CachedReleases {
    fetched_at_unix: u64,
    releases: RegistryReleases,
}

pub fn registry_release_cache_key(
    ecosystem: &str,
    name: &str,
    constraint: &str,
    installed: &str,
) -> String {
    let mut digest = Sha256::new();
    for part in [ecosystem, name, constraint, installed] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

pub fn get_registry_release_cache(
    database: &Database,
    key: &str,
    now_unix: u64,
    max_age_seconds: u64,
) -> Result<Option<RegistryReleases>, Error> {
    let table_name = REGISTRY_RELEASE_CACHE_TABLE.name();
    let transaction = database.begin_read().map_err(store_err("begin_read", table_name))?;
    let table = transaction
        .open_table(REGISTRY_RELEASE_CACHE_TABLE)
        .map_err(store_err("open_table", table_name))?;
    let value = table.get(key).map_err(store_err("get", table_name))?;
    let Some(value) = value else { return Ok(None) };
    if value.value().len() > MAX_CACHE_BYTES {
        return Ok(None);
    }
    let Ok(cached) = serde_json::from_slice::<CachedReleases>(value.value()) else {
        return Ok(None);
    };
    if now_unix.saturating_sub(cached.fetched_at_unix) > max_age_seconds {
        return Ok(None);
    }
    Ok(Some(cached.releases))
}

pub fn put_registry_release_cache(
    database: &Database,
    key: &str,
    now_unix: u64,
    releases: &RegistryReleases,
) -> Result<(), Error> {
    let table_name = REGISTRY_RELEASE_CACHE_TABLE.name();
    let value = serde_json::to_vec(&CachedReleases {
        fetched_at_unix: now_unix,
        releases: releases.clone(),
    })
    .map_err(store_err("encode", table_name))?;
    if value.len() > MAX_CACHE_BYTES {
        return Err(store_err("cache_oversized", table_name)(value.len()));
    }
    let transaction = database.begin_write().map_err(store_err("begin_write", table_name))?;
    {
        let mut table = transaction
            .open_table(REGISTRY_RELEASE_CACHE_TABLE)
            .map_err(store_err("open_table", table_name))?;
        if table.len().map_err(store_err("len", table_name))? >= MAX_CACHE_ROWS {
            table.retain(|_, _| false).map_err(store_err("evict", table_name))?;
        }
        table.insert(key, value.as_slice()).map_err(store_err("insert", table_name))?;
    }
    transaction.commit().map_err(store_err("commit", table_name))
}
