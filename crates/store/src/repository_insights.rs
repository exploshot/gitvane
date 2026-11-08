use redb::ReadableDatabase;
use redb::{ReadableTable, ReadableTableMetadata, TableHandle};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::repository_insights::CouplingSnapshot;

use crate::StoreHandle;
use crate::error::store_err;
use crate::schema::COUPLING_CACHE_TABLE;

const CACHE_VERSION: u8 = 2;
const CACHE_KEY_BYTES: usize = 32;
pub const COUPLING_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_CACHE_ENTRIES: u64 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CouplingSnapshotCacheWrite {
    Cached,
    SkippedOversize,
}

fn key(repository: &str) -> [u8; CACHE_KEY_BYTES] {
    let digest = Sha256::digest(repository.as_bytes());
    let mut key = [0; CACHE_KEY_BYTES];
    key.copy_from_slice(&digest);
    key
}

pub fn get_coupling_snapshot(
    database: &StoreHandle,
    repository: &str,
) -> Result<Option<CouplingSnapshot>, Error> {
    let transaction =
        database.begin_read().map_err(store_err("begin_read", COUPLING_CACHE_TABLE.name()))?;
    let table = transaction
        .open_table(COUPLING_CACHE_TABLE)
        .map_err(store_err("open_table", COUPLING_CACHE_TABLE.name()))?;
    let cache_key = key(repository);
    let Some(value) =
        table.get(cache_key.as_slice()).map_err(store_err("get", COUPLING_CACHE_TABLE.name()))?
    else {
        return Ok(None);
    };
    let bytes = value.value();
    if bytes.len() > COUPLING_CACHE_MAX_BYTES || bytes.first() != Some(&CACHE_VERSION) {
        return Ok(None);
    }
    match serde_json::from_slice(&bytes[1..]) {
        Ok(snapshot) => Ok(Some(snapshot)),
        Err(_) => Ok(None),
    }
}

pub fn put_coupling_snapshot(
    database: &StoreHandle,
    repository: &str,
    snapshot: &CouplingSnapshot,
) -> Result<CouplingSnapshotCacheWrite, Error> {
    let mut bytes = vec![CACHE_VERSION];
    bytes.extend(
        serde_json::to_vec(snapshot).map_err(store_err("encode", COUPLING_CACHE_TABLE.name()))?,
    );
    if bytes.len() > COUPLING_CACHE_MAX_BYTES {
        return Ok(CouplingSnapshotCacheWrite::SkippedOversize);
    }
    let transaction =
        database.begin_write().map_err(store_err("begin_write", COUPLING_CACHE_TABLE.name()))?;
    {
        let mut table = transaction
            .open_table(COUPLING_CACHE_TABLE)
            .map_err(store_err("open_table", COUPLING_CACHE_TABLE.name()))?;
        let cache_key = key(repository);
        table
            .insert(cache_key.as_slice(), bytes.as_slice())
            .map_err(store_err("insert", COUPLING_CACHE_TABLE.name()))?;
        if table.len().map_err(store_err("length", COUPLING_CACHE_TABLE.name()))?
            > MAX_CACHE_ENTRIES
        {
            let mut victim = None;
            for entry in table.iter().map_err(store_err("iterate", COUPLING_CACHE_TABLE.name()))? {
                let (key, _) = entry.map_err(store_err("entry", COUPLING_CACHE_TABLE.name()))?;
                if key.value() != cache_key.as_slice() {
                    victim = Some(key.value().to_vec());
                    break;
                }
            }
            let victim = victim.ok_or_else(|| Error::Store {
                operation: "evict",
                table: COUPLING_CACHE_TABLE.name().to_owned(),
                detail: "coupling cache entry limit has no eviction candidate".to_owned(),
            })?;
            table
                .remove(victim.as_slice())
                .map_err(store_err("evict", COUPLING_CACHE_TABLE.name()))?;
        }
    }
    transaction.commit().map_err(store_err("commit", COUPLING_CACHE_TABLE.name()))?;
    Ok(CouplingSnapshotCacheWrite::Cached)
}
