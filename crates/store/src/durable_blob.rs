use serde::{Deserialize, Serialize};
use shared_errors::Result;

use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::engine::{Keyspace, RecordKey, RecordVersion, Snapshot, WriteSet};
use crate::error::store_failure;
use crate::sql::DURABLE_RECORD_LIST_LIMIT;

pub(crate) const MAX_KEY_BYTES: usize = 1024;
pub(crate) const OVERSIZED_OPERATION: &str = "durable_oversized";
const OVER_BUDGET_READ_BYTES: usize = DURABLE_RECORD_BUDGET_BYTES + 1;
const LIST_OPERATION: &str = "durable_list";
const LIST_LIMIT_OVERFLOW: &str = "durable list exceeds its row limit";
const LIST_LIMIT_CONVERSION: &str = "durable list limit does not fit usize";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableBlob {
    pub key: String,
    pub payload: Vec<u8>,
}

pub(crate) type BlobKeyspace = Keyspace<DurableBlob>;

pub(crate) fn plain_key(key: &str) -> RecordKey {
    RecordKey::new().text(key)
}

pub(crate) fn grantee_key(grantee: &str, key: &str) -> RecordKey {
    RecordKey::new().text(grantee).text(key)
}

pub(crate) fn grantee_prefix(grantee: &str) -> RecordKey {
    RecordKey::new().text(grantee)
}

fn oversized(keyspace: &BlobKeyspace, what: &str, budget: usize) -> shared_errors::Error {
    store_failure(
        OVERSIZED_OPERATION,
        keyspace.name(),
        &format!("durable {what} exceeds budget {budget} bytes"),
    )
}

fn check_payload(keyspace: &BlobKeyspace, payload: &[u8], budget: usize) -> Result<()> {
    if payload.len() > budget {
        return Err(oversized(keyspace, "payload", budget));
    }
    Ok(())
}

fn check_key(keyspace: &BlobKeyspace, key: &str, budget: usize) -> Result<()> {
    if key.len() > budget {
        return Err(oversized(keyspace, "record key", budget));
    }
    Ok(())
}

pub(crate) fn get(
    snapshot: &Snapshot,
    keyspace: &BlobKeyspace,
    key: &RecordKey,
    payload_budget: usize,
) -> Result<Option<Vec<u8>>> {
    snapshot
        .get(keyspace, key)?
        .map(|record| {
            check_payload(keyspace, &record.value.payload, payload_budget)?;
            Ok(record.value.payload)
        })
        .transpose()
}

pub(crate) fn get_truncated(
    snapshot: &Snapshot,
    keyspace: &BlobKeyspace,
    key: &RecordKey,
) -> Result<Option<Vec<u8>>> {
    Ok(snapshot.get(keyspace, key)?.map(|record| truncated(record.value.payload)))
}

pub(crate) fn list_truncated(
    snapshot: &Snapshot,
    keyspace: &BlobKeyspace,
    prefix: &RecordKey,
) -> Result<Vec<DurableBlob>> {
    let limit = usize::try_from(DURABLE_RECORD_LIST_LIMIT)
        .map_err(|_| store_failure(LIST_OPERATION, keyspace.name(), LIST_LIMIT_CONVERSION))?;
    let records = snapshot.scan_prefix(keyspace, prefix)?;
    if records.len() > limit {
        return Err(store_failure(LIST_OPERATION, keyspace.name(), LIST_LIMIT_OVERFLOW));
    }
    records
        .into_iter()
        .map(|(_, record)| {
            check_key(keyspace, &record.value.key, DURABLE_RECORD_BUDGET_BYTES)?;
            Ok(DurableBlob { key: record.value.key, payload: truncated(record.value.payload) })
        })
        .collect()
}

fn truncated(mut payload: Vec<u8>) -> Vec<u8> {
    payload.truncate(OVER_BUDGET_READ_BYTES);
    payload
}

pub(crate) fn list(
    snapshot: &Snapshot,
    keyspace: &BlobKeyspace,
    prefix: &RecordKey,
    row_limit: i64,
    key_budget: usize,
    payload_budget: usize,
) -> Result<Vec<DurableBlob>> {
    let limit = usize::try_from(row_limit)
        .map_err(|_| store_failure(LIST_OPERATION, keyspace.name(), LIST_LIMIT_CONVERSION))?;
    let records = snapshot.scan_prefix(keyspace, prefix)?;
    if records.len() > limit {
        return Err(store_failure(LIST_OPERATION, keyspace.name(), LIST_LIMIT_OVERFLOW));
    }
    records
        .into_iter()
        .map(|(_, record)| {
            check_key(keyspace, &record.value.key, key_budget)?;
            check_payload(keyspace, &record.value.payload, payload_budget)?;
            Ok(record.value)
        })
        .collect()
}

pub(crate) fn list_plain(
    snapshot: &Snapshot,
    keyspace: &BlobKeyspace,
    prefix: &RecordKey,
) -> Result<Vec<DurableBlob>> {
    list(
        snapshot,
        keyspace,
        prefix,
        DURABLE_RECORD_LIST_LIMIT,
        DURABLE_RECORD_BUDGET_BYTES,
        DURABLE_RECORD_BUDGET_BYTES,
    )
}

pub(crate) fn count(
    snapshot: &Snapshot,
    keyspace: &BlobKeyspace,
    prefix: &RecordKey,
) -> Result<u64> {
    Ok(snapshot.scan_prefix(keyspace, prefix)?.len() as u64)
}

pub(crate) fn put(
    writes: &mut WriteSet,
    keyspace: &BlobKeyspace,
    record_key: &RecordKey,
    key: &str,
    payload: &[u8],
    payload_budget: usize,
) -> Result<()> {
    check_key(keyspace, key, DURABLE_RECORD_BUDGET_BYTES)?;
    check_payload(keyspace, payload, payload_budget)?;
    writes.put(
        keyspace,
        record_key,
        &DurableBlob { key: key.to_owned(), payload: payload.to_vec() },
    )
}

pub(crate) fn put_plain(
    writes: &mut WriteSet,
    keyspace: &BlobKeyspace,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    put(writes, keyspace, &plain_key(key), key, payload, DURABLE_RECORD_BUDGET_BYTES)
}

pub(crate) fn put_versioned(
    writes: &mut WriteSet,
    keyspace: &BlobKeyspace,
    record_key: &RecordKey,
    key: &str,
    payload: &[u8],
    payload_budget: usize,
    expected: RecordVersion,
) -> Result<()> {
    check_key(keyspace, key, DURABLE_RECORD_BUDGET_BYTES)?;
    check_payload(keyspace, payload, payload_budget)?;
    writes.put_if(
        keyspace,
        record_key,
        expected,
        &DurableBlob { key: key.to_owned(), payload: payload.to_vec() },
    )
}

#[cfg(feature = "test-fixtures")]
pub fn put_raw_durable_blob_for_test(
    store: &crate::SqlStore,
    keyspace: &BlobKeyspace,
    record_key: &RecordKey,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    let mut writes = WriteSet::new();
    writes.put(
        keyspace,
        record_key,
        &DurableBlob { key: key.to_owned(), payload: payload.to_vec() },
    )?;
    store.durable_handle().commit(writes)
}

#[cfg(feature = "test-fixtures")]
pub fn delete_raw_durable_blob_for_test(
    store: &crate::SqlStore,
    keyspace: &BlobKeyspace,
    record_key: &RecordKey,
) -> Result<()> {
    let mut writes = WriteSet::new();
    writes.delete(keyspace, record_key)?;
    store.durable_handle().commit(writes)
}

#[cfg(feature = "test-fixtures")]
pub fn get_raw_durable_blob_for_test(
    store: &crate::SqlStore,
    keyspace: &BlobKeyspace,
    record_key: &RecordKey,
) -> Result<Option<DurableBlob>> {
    Ok(store.durable_handle().snapshot()?.get(keyspace, record_key)?.map(|record| record.value))
}

#[cfg(feature = "test-fixtures")]
pub fn count_raw_durable_blobs_for_test(
    store: &crate::SqlStore,
    keyspace: &BlobKeyspace,
) -> Result<usize> {
    Ok(store.durable_handle().snapshot()?.scan_prefix(keyspace, &RecordKey::new())?.len())
}

#[cfg(feature = "test-fixtures")]
pub fn put_raw_durable_blobs_for_test(
    store: &crate::SqlStore,
    keyspace: &BlobKeyspace,
    entries: &[(RecordKey, String, Vec<u8>)],
) -> Result<()> {
    let mut writes = WriteSet::new();
    for (record_key, key, payload) in entries {
        writes.put(
            keyspace,
            record_key,
            &DurableBlob { key: key.clone(), payload: payload.clone() },
        )?;
    }
    store.durable_handle().commit(writes)
}

#[cfg(feature = "test-fixtures")]
pub fn list_raw_durable_blobs_for_test(
    store: &crate::SqlStore,
    keyspace: &BlobKeyspace,
    prefix: &RecordKey,
) -> Result<Vec<DurableBlob>> {
    list_plain(&store.durable_handle().snapshot()?, keyspace, prefix)
}
