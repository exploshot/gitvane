use redb::{ReadableDatabase, TableHandle, WriteTransaction};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Result;

use crate::cache_retention::{self, ISSUE_CACHE_KIND, digest_key};
use crate::error::store_err;
use crate::schema::ISSUE_CACHE_TABLE;
use crate::{SqlStore, StoreHandle};

const CACHE_FORMAT_VERSION: u32 = 1;
const OPERATION: &str = "issue_cache_store";
const SCOPE_SEPARATOR: &str = "\0";
pub(crate) const JIRA_SCOPE: &str = "jira";
pub(crate) const TRACKER_SCOPE: &str = "tracker";
const PURGED_SCOPES: [&str; 2] = [JIRA_SCOPE, TRACKER_SCOPE];

pub(crate) struct Entry {
    pub(crate) key: Vec<u8>,
    pub(crate) value: Vec<u8>,
}

pub(crate) fn cache_key(parts: &[&[u8]]) -> Vec<u8> {
    digest_key(CACHE_FORMAT_VERSION, parts)
}

pub(crate) fn scope(parts: &[&str]) -> Vec<u8> {
    parts.join(SCOPE_SEPARATOR).into_bytes()
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(store_err(OPERATION, "encode"))
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(store_err(OPERATION, "decode"))
}

fn write<T>(cache: &StoreHandle, work: impl FnOnce(&WriteTransaction) -> Result<T>) -> Result<T> {
    let table_name = ISSUE_CACHE_TABLE.name();
    let transaction = cache.begin_write().map_err(store_err("begin_write", table_name))?;
    let output = work(&transaction)?;
    transaction.commit().map_err(store_err("commit", table_name))?;
    Ok(output)
}

pub(crate) fn put(cache: &StoreHandle, scope: &[u8], entry: &Entry) -> Result<()> {
    write(cache, |transaction| {
        cache_retention::put(transaction, ISSUE_CACHE_KIND, scope, &entry.key, &entry.value)
    })
}

pub(crate) fn replace(
    cache: &StoreHandle,
    scope: &[u8],
    prefix: &[u8],
    entries: Vec<Entry>,
) -> Result<bool> {
    let pairs: Vec<_> = entries.into_iter().map(|entry| (entry.key, entry.value)).collect();
    write(cache, |transaction| {
        cache_retention::replace_prefix(transaction, ISSUE_CACHE_KIND, scope, prefix, &pairs)
    })
}

pub(crate) fn remove(cache: &StoreHandle, scope: &[u8], prefix: &[u8]) -> Result<()> {
    write(cache, |transaction| {
        cache_retention::remove_prefix(transaction, ISSUE_CACHE_KIND, scope, prefix)
    })
}

pub(crate) fn purge_connection(store: &SqlStore, connection_id: &str) -> Result<()> {
    let Some(cache) = store.attached_issue_cache() else {
        return Ok(());
    };
    PURGED_SCOPES.iter().try_for_each(|&kind| remove(&cache, &scope(&[kind, connection_id]), &[]))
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

pub(crate) fn get(cache: &StoreHandle, key: Vec<u8>) -> Result<Option<Vec<u8>>> {
    Ok(get_many(cache, &[key])?.into_iter().flatten().next())
}
