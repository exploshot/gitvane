use std::collections::BTreeMap;

use redb::{ReadableDatabase, ReadableTable, TableHandle, WriteTransaction};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::Result;

use crate::cache_retention::{self, ISSUE_CACHE_KIND, digest_key};
use crate::error::store_err;
use crate::issue_tracker::list_tracker_connections;
use crate::schema::ISSUE_CACHE_TABLE;
use crate::tracker_preview_version::tracker_preview_version;
use crate::{SqlStore, StoreHandle};

const CACHE_FORMAT_VERSION: u32 = 1;
const OPERATION: &str = "issue_cache_store";
const SCOPE_SEPARATOR: &str = "\0";
const FENCE_SCOPE: &[u8] = b"fence";
const ENCODE_SUBJECT: &str = "encode";
const DECODE_SUBJECT: &str = "decode";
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

pub(crate) fn connection_scope(kind: &str, connection_id: &str) -> Vec<u8> {
    scope(&[kind, connection_id])
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(store_err(OPERATION, ENCODE_SUBJECT))
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(store_err(OPERATION, DECODE_SUBJECT))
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

pub(crate) fn purge_connection(cache: &StoreHandle, connection_id: &str) -> Result<()> {
    PURGED_SCOPES
        .iter()
        .try_for_each(|&kind| remove(cache, &connection_scope(kind, connection_id), &[]))?;
    remove(cache, FENCE_SCOPE, &fence_key(connection_id))
}

#[derive(Serialize, Deserialize)]
struct Fence {
    connection_id: String,
    stamp: Vec<u8>,
}

fn fence_prefix() -> Vec<u8> {
    cache_key(&[FENCE_SCOPE])
}

fn fence_key(connection_id: &str) -> Vec<u8> {
    [fence_prefix(), cache_key(&[connection_id.as_bytes()])].concat()
}

fn fences(cache: &StoreHandle) -> Result<Vec<Fence>> {
    let table_name = ISSUE_CACHE_TABLE.name();
    let prefix = fence_prefix();
    let transaction = cache.begin_read().map_err(store_err("begin_read", table_name))?;
    let table =
        transaction.open_table(ISSUE_CACHE_TABLE).map_err(store_err("open_table", table_name))?;
    let mut found = Vec::new();
    for row in table.range(prefix.as_slice()..).map_err(store_err("range", table_name))? {
        let (key, value) = row.map_err(store_err("row", table_name))?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        found.push(decode(value.value())?);
    }
    Ok(found)
}

pub(crate) fn reconcile(store: &SqlStore, cache: &StoreHandle) -> Result<()> {
    let mut current = BTreeMap::new();
    for connection in list_tracker_connections(store)? {
        if let Some(version) = tracker_preview_version(store, &connection.connection_id)? {
            current.insert(connection.connection_id, version.key_bytes().to_vec());
        }
    }
    let fences = fences(cache)?;
    fences
        .iter()
        .filter(|fence| !current.contains_key(&fence.connection_id))
        .try_for_each(|fence| purge_connection(cache, &fence.connection_id))?;
    for (connection_id, stamp) in current {
        let fence = Fence { connection_id, stamp };
        let matches = |known: &Fence| {
            known.connection_id == fence.connection_id && known.stamp == fence.stamp
        };
        if fences.iter().any(matches) {
            continue;
        }
        purge_connection(cache, &fence.connection_id)?;
        let key = fence_key(&fence.connection_id);
        put(cache, FENCE_SCOPE, &Entry { key, value: encode(&fence)? })?;
    }
    Ok(())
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
