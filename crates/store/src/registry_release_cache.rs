use redb::TableHandle;
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::ReleaseAvailability;

use crate::StoreHandle;
use crate::cache_retention::{REGISTRY_RELEASE_CACHE_KIND, commit_entry, digest_key, read_entry};
use crate::error::store_err;
use crate::schema::REGISTRY_RELEASE_CACHE_TABLE;

const CACHE_SCOPE: &[u8] = b"registry_release_cache";
const CACHE_FORMAT_VERSION: u32 = 3;

#[derive(Serialize, Deserialize)]
struct CachedReleases {
    fetched_at_unix: u64,
    releases: ReleaseAvailability,
}

fn cache_key(parts: &[&str]) -> Vec<u8> {
    digest_key(CACHE_FORMAT_VERSION, parts)
}

pub fn get_registry_release_cache(
    database: &StoreHandle,
    key_parts: &[&str],
    now_unix: u64,
    max_age_seconds: u64,
) -> Result<Option<ReleaseAvailability>, Error> {
    let table_name = REGISTRY_RELEASE_CACHE_TABLE.name();
    let cached =
        read_entry(database, REGISTRY_RELEASE_CACHE_TABLE, &cache_key(key_parts), |value| {
            serde_json::from_slice::<CachedReleases>(value).map_err(store_err("decode", table_name))
        })?;
    Ok(cached
        .filter(|cached| now_unix.saturating_sub(cached.fetched_at_unix) <= max_age_seconds)
        .map(|cached| cached.releases))
}

pub fn put_registry_release_cache(
    database: &StoreHandle,
    key_parts: &[&str],
    now_unix: u64,
    releases: &ReleaseAvailability,
) -> Result<(), Error> {
    let value = serde_json::to_vec(&CachedReleases {
        fetched_at_unix: now_unix,
        releases: releases.clone(),
    })
    .map_err(store_err("encode", REGISTRY_RELEASE_CACHE_TABLE.name()))?;
    commit_entry(
        database,
        REGISTRY_RELEASE_CACHE_TABLE,
        REGISTRY_RELEASE_CACHE_KIND,
        CACHE_SCOPE,
        &cache_key(key_parts),
        &value,
    )
}
