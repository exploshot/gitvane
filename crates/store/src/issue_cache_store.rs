use std::collections::BTreeMap;

use redb::{ReadableDatabase, TableHandle, WriteTransaction};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Result;

use crate::cache_retention::{self, ISSUE_CACHE_KIND, digest_key};
use crate::error::store_err;
use crate::issue_tracker::list_tracker_connections;
use crate::schema::{ISSUE_CACHE_TABLE, ISSUE_FENCE_TABLE};
use crate::tracker_preview_version::tracker_preview_version;
use crate::{SqlStore, StoreHandle};

const CACHE_FORMAT_VERSION: u32 = 1;
const OPERATION: &str = "issue_cache_store";
const SCOPE_SEPARATOR: &str = "\0";
const ENCODE_SUBJECT: &str = "encode";
const DECODE_SUBJECT: &str = "decode";
pub(crate) const JIRA_SCOPE: &str = "jira";
pub(crate) const TRACKER_SCOPE: &str = "tracker";
const PURGED_SCOPES: [&str; 2] = [JIRA_SCOPE, TRACKER_SCOPE];

pub(crate) fn cache_key(parts: &[&[u8]]) -> Vec<u8> {
    digest_key(CACHE_FORMAT_VERSION, parts)
}

pub(crate) fn scope(parts: &[&str]) -> Vec<u8> {
    parts.join(SCOPE_SEPARATOR).into_bytes()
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

#[derive(PartialEq, Eq)]
pub(crate) struct Fence {
    pub(crate) connection_id: String,
    pub(crate) stamp: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconciliation {
    Reconciled,
    Deferred,
}

fn write_fence(transaction: &WriteTransaction, fence: Option<&Fence>) -> Result<()> {
    let Some(fence) = fence else {
        return Ok(());
    };
    let table_name = ISSUE_FENCE_TABLE.name();
    transaction
        .open_table(ISSUE_FENCE_TABLE)
        .map_err(store_err("open_table", table_name))?
        .insert(fence.connection_id.as_str(), fence.stamp.as_slice())
        .map_err(store_err("insert_fence", table_name))?;
    Ok(())
}

pub(crate) fn put(
    cache: &StoreHandle,
    scope: &[u8],
    fence: Option<&Fence>,
    key: &[u8],
    value: &[u8],
) -> Result<()> {
    write(cache, |transaction| {
        cache_retention::put(transaction, ISSUE_CACHE_KIND, scope, key, value)?;
        write_fence(transaction, fence)
    })
}

pub(crate) fn replace(
    cache: &StoreHandle,
    scope: &[u8],
    fence: Option<&Fence>,
    prefix: &[u8],
    entries: &[(Vec<u8>, Vec<u8>)],
) -> Result<bool> {
    write(cache, |transaction| {
        let stored =
            cache_retention::replace_prefix(transaction, ISSUE_CACHE_KIND, scope, prefix, entries)?;
        if stored {
            write_fence(transaction, fence)?;
        }
        Ok(stored)
    })
}

pub(crate) fn remove(cache: &StoreHandle, scope: &[u8], prefix: &[u8]) -> Result<()> {
    write(cache, |transaction| {
        cache_retention::remove_prefix(transaction, ISSUE_CACHE_KIND, scope, prefix)
    })
}

pub(crate) fn tracker_scopes(connection_id: &str) -> [Vec<u8>; 2] {
    PURGED_SCOPES.map(|kind| scope(&[kind, connection_id]))
}

pub(crate) fn purge_connection(cache: &StoreHandle, connection_id: &str) -> Result<()> {
    tracker_scopes(connection_id).iter().try_for_each(|scope| remove(cache, scope, &[]))
}

pub(crate) fn retain(cache: &StoreHandle, scopes: &[Vec<u8>]) -> Result<()> {
    write(cache, |transaction| {
        cache_retention::retain_scopes(transaction, ISSUE_CACHE_KIND, scopes)
    })
}

fn fences(cache: &StoreHandle) -> Result<Vec<Fence>> {
    let table_name = ISSUE_FENCE_TABLE.name();
    let transaction = cache.begin_read().map_err(store_err("begin_read", table_name))?;
    let table =
        transaction.open_table(ISSUE_FENCE_TABLE).map_err(store_err("open_table", table_name))?;
    table
        .range::<&str>(..)
        .map_err(store_err("range", table_name))?
        .map(|row| {
            let (id, stamp) = row.map_err(store_err("row", table_name))?;
            Ok(Fence { connection_id: id.value().to_owned(), stamp: stamp.value().to_vec() })
        })
        .collect()
}

fn forget_fence(cache: &StoreHandle, connection_id: &str) -> Result<()> {
    let table_name = ISSUE_FENCE_TABLE.name();
    write(cache, |transaction| {
        transaction
            .open_table(ISSUE_FENCE_TABLE)
            .map_err(store_err("open_table", table_name))?
            .remove(connection_id)
            .map_err(store_err("remove_fence", table_name))?;
        Ok(())
    })
}

pub(crate) fn reconcile(store: &SqlStore, cache: &StoreHandle) -> Result<Reconciliation> {
    let mut current = BTreeMap::new();
    for connection in list_tracker_connections(store)? {
        match tracker_preview_version(store, &connection.connection_id)? {
            Some(version) => {
                current.insert(connection.connection_id, version.key_bytes().to_vec());
            }
            None => return Ok(Reconciliation::Deferred),
        }
    }
    let known = fences(cache)?;
    for gone in known.iter().filter(|fence| !current.contains_key(&fence.connection_id)) {
        purge_connection(cache, &gone.connection_id)?;
        forget_fence(cache, &gone.connection_id)?;
    }
    for (connection_id, stamp) in current {
        let fence = Fence { connection_id, stamp };
        if known.contains(&fence) {
            continue;
        }
        purge_connection(cache, &fence.connection_id)?;
        write(cache, |transaction| write_fence(transaction, Some(&fence)))?;
    }
    Ok(Reconciliation::Reconciled)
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
    keys.iter().map(|key| get(cache, key)).collect()
}
