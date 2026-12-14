use redb::{ReadableDatabase, TableHandle};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use shared_errors::Result;

use crate::StoreHandle;
use crate::cache_retention::{self, ISSUE_CACHE_KIND};
use crate::error::store_err;
use crate::schema::ISSUE_CACHE_TABLE;

const CACHE_FORMAT_VERSION: u32 = 1;
const OPERATION: &str = "issue_cache_store";

pub(crate) struct Entry {
    pub(crate) key: Vec<u8>,
    pub(crate) value: Vec<u8>,
}

pub(crate) fn cache_key(parts: &[&[u8]]) -> Vec<u8> {
    let mut digest = Sha256::new();
    digest.update(CACHE_FORMAT_VERSION.to_le_bytes());
    for part in parts {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest.finalize().to_vec()
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let json = serde_json::to_string(value).map_err(store_err(OPERATION, "encode_json"))?;
    postcard::to_allocvec(&json).map_err(store_err(OPERATION, "encode_postcard"))
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let json: String =
        postcard::from_bytes(bytes).map_err(store_err(OPERATION, "decode_postcard"))?;
    serde_json::from_str(&json).map_err(store_err(OPERATION, "decode_json"))
}

pub(crate) fn put_all(cache: &StoreHandle, scope: &[u8], entries: &[Entry]) -> Result<()> {
    let table_name = ISSUE_CACHE_TABLE.name();
    let transaction = cache.begin_write().map_err(store_err("begin_write", table_name))?;
    for entry in entries {
        cache_retention::put(&transaction, ISSUE_CACHE_KIND, scope, &entry.key, &entry.value)?;
    }
    transaction.commit().map_err(store_err("commit", table_name))
}

pub(crate) fn remove_all(cache: &StoreHandle, scope: &[u8], keys: &[Vec<u8>]) -> Result<()> {
    let table_name = ISSUE_CACHE_TABLE.name();
    let transaction = cache.begin_write().map_err(store_err("begin_write", table_name))?;
    for key in keys {
        cache_retention::remove(&transaction, ISSUE_CACHE_KIND, scope, key)?;
    }
    transaction.commit().map_err(store_err("commit", table_name))
}

pub(crate) fn get(cache: &StoreHandle, key: &[u8]) -> Result<Option<Vec<u8>>> {
    let table_name = ISSUE_CACHE_TABLE.name();
    let transaction = cache.begin_read().map_err(store_err("begin_read", table_name))?;
    let table =
        transaction.open_table(ISSUE_CACHE_TABLE).map_err(store_err("open_table", table_name))?;
    let value = table.get(key).map_err(store_err("get", table_name))?;
    Ok(value.map(|value| value.value().to_vec()))
}

pub(crate) fn get_many(cache: &StoreHandle, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>> {
    let table_name = ISSUE_CACHE_TABLE.name();
    let transaction = cache.begin_read().map_err(store_err("begin_read", table_name))?;
    let table =
        transaction.open_table(ISSUE_CACHE_TABLE).map_err(store_err("open_table", table_name))?;
    keys.iter()
        .map(|key| {
            let value = table.get(key.as_slice()).map_err(store_err("get", table_name))?;
            Ok(value.map(|value| value.value().to_vec()))
        })
        .collect()
}
