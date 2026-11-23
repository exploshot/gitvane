use redb::ReadableDatabase;
use redb::{Database, TableHandle};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::ReleaseAvailability;

use crate::cache_retention::REGISTRY_RELEASE_CACHE_KIND;
use crate::error::store_err;
use crate::schema::REGISTRY_RELEASE_CACHE_TABLE;

const CACHE_SCOPE: &[u8] = b"registry_release_cache";
const CACHE_FORMAT_VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct CachedReleases {
    fetched_at_unix: u64,
    releases: ReleaseAvailability,
}

fn cache_key(parts: &[&str]) -> Vec<u8> {
    let mut digest = Sha256::new();
    digest.update(CACHE_FORMAT_VERSION.to_le_bytes());
    for part in parts {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part.as_bytes());
    }
    digest.finalize().to_vec()
}

pub fn get_registry_release_cache(
    database: &Database,
    key_parts: &[&str],
    now_unix: u64,
    max_age_seconds: u64,
) -> Result<Option<ReleaseAvailability>, Error> {
    let table_name = REGISTRY_RELEASE_CACHE_TABLE.name();
    let transaction = database.begin_read().map_err(store_err("begin_read", table_name))?;
    let table = transaction
        .open_table(REGISTRY_RELEASE_CACHE_TABLE)
        .map_err(store_err("open_table", table_name))?;
    let value = table.get(cache_key(key_parts).as_slice()).map_err(store_err("get", table_name))?;
    let Some(value) = value else { return Ok(None) };
    let cached: CachedReleases =
        serde_json::from_slice(value.value()).map_err(store_err("decode", table_name))?;
    if now_unix.saturating_sub(cached.fetched_at_unix) > max_age_seconds {
        return Ok(None);
    }
    Ok(Some(cached.releases))
}

pub fn put_registry_release_cache(
    database: &Database,
    key_parts: &[&str],
    now_unix: u64,
    releases: &ReleaseAvailability,
) -> Result<(), Error> {
    let table_name = REGISTRY_RELEASE_CACHE_TABLE.name();
    let value = serde_json::to_vec(&CachedReleases {
        fetched_at_unix: now_unix,
        releases: releases.clone(),
    })
    .map_err(store_err("encode", table_name))?;
    let transaction = database.begin_write().map_err(store_err("begin_write", table_name))?;
    crate::cache_retention::put(
        &transaction,
        REGISTRY_RELEASE_CACHE_KIND,
        CACHE_SCOPE,
        &cache_key(key_parts),
        &value,
    )?;
    transaction.commit().map_err(store_err("commit", table_name))
}
