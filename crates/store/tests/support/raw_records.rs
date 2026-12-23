#![allow(dead_code)]

use shared_errors::Result;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, Keyspace, RecordKey, WriteSet};
use store::{DurableBlob, SqlStore};

pub fn write_blob(
    store: &SqlStore,
    keyspace: &Keyspace<DurableBlob>,
    record_key: &RecordKey,
    key: &str,
    payload: &[u8],
) -> Result<()> {
    write_blobs(store, keyspace, &[(record_key.clone(), key.to_owned(), payload.to_vec())])
}

pub fn read_blob(
    store: &SqlStore,
    keyspace: &Keyspace<DurableBlob>,
    record_key: &RecordKey,
) -> Result<Option<DurableBlob>> {
    let engine = Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS)?;
    let value = engine.snapshot()?.get(keyspace, record_key)?.map(|record| record.value);
    engine.close()?;
    Ok(value)
}

pub fn count_blobs(store: &SqlStore, keyspace: &Keyspace<DurableBlob>) -> Result<usize> {
    Ok(scan_blobs(store, keyspace, &RecordKey::new())?.len())
}

pub fn write_blobs(
    store: &SqlStore,
    keyspace: &Keyspace<DurableBlob>,
    entries: &[(RecordKey, String, Vec<u8>)],
) -> Result<()> {
    let engine = Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS)?;
    let mut writes = WriteSet::new();
    for (record_key, key, payload) in entries {
        writes.put(
            keyspace,
            record_key,
            &DurableBlob { key: key.clone(), payload: payload.clone() },
        )?;
    }
    engine.submit(writes)?.wait()?;
    engine.close()
}

pub fn scan_blobs(
    store: &SqlStore,
    keyspace: &Keyspace<DurableBlob>,
    prefix: &RecordKey,
) -> Result<Vec<DurableBlob>> {
    let engine = Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS)?;
    let values = engine
        .snapshot()?
        .scan_prefix(keyspace, prefix)?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    engine.close()?;
    Ok(values)
}
