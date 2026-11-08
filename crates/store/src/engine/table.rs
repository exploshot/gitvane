use redb::{ReadableTable, Table, TableDefinition};
use serde::de::DeserializeOwned;
use shared_errors::Error;

use super::{
    keyspace::{Keyspace, Record, RecordKey, RecordVersion, split_record, stored_record},
    metrics::MetricsSnapshot,
    registry::{COMMIT_COUNTER, ENGINE_METRICS, FORMAT_VERSION},
};
use crate::error::{store_err, store_failure};

pub(super) const ENGINE_SUBJECT: &str = "engine_records";
pub(super) const ENGINE_RECORDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new(ENGINE_SUBJECT);

pub(super) type EngineTable<'txn> = Table<'txn, &'static [u8], &'static [u8]>;

pub(super) fn stored_version<T>(table: &T, physical_key: &[u8]) -> Result<RecordVersion, Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    match table.get(physical_key).map_err(store_err("get", ENGINE_SUBJECT))? {
        Some(stored) => Ok(split_record(stored.value(), ENGINE_SUBJECT)?.0),
        None => Ok(RecordVersion::ABSENT),
    }
}

pub(super) fn typed_record<T, V>(
    table: &T,
    keyspace: &Keyspace<V>,
    key: &RecordKey,
) -> Result<Option<Record<V>>, Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
    V: DeserializeOwned,
{
    table
        .get(keyspace.physical_key(key).as_slice())
        .map_err(store_err("get", keyspace.name()))?
        .map(|stored| keyspace.decode_record(stored.value()))
        .transpose()
}

pub(super) fn commit_counter<T>(table: &T) -> Result<RecordVersion, Error>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    typed_record(table, &COMMIT_COUNTER, &RecordKey::new())?
        .map(|record| record.version)
        .ok_or_else(|| store_failure("commit_counter", ENGINE_SUBJECT, "commit counter missing"))
}

pub(super) fn write_commit_counter(
    table: &mut EngineTable<'_>,
    sequence: RecordVersion,
) -> Result<(), Error> {
    let value = COMMIT_COUNTER.encode_value(&())?;
    table
        .insert(
            COMMIT_COUNTER.physical_key(&RecordKey::new()).as_slice(),
            stored_record(sequence, &value).as_slice(),
        )
        .map_err(store_err("insert", COMMIT_COUNTER.name()))?;
    Ok(())
}

pub(super) fn write_format_version(table: &mut EngineTable<'_>, format: u32) -> Result<(), Error> {
    let value = FORMAT_VERSION.encode_value(&format)?;
    table
        .insert(
            FORMAT_VERSION.physical_key(&RecordKey::new()).as_slice(),
            stored_record(RecordVersion::ABSENT, &value).as_slice(),
        )
        .map_err(store_err("insert", FORMAT_VERSION.name()))?;
    Ok(())
}

pub(super) fn metrics_key() -> RecordKey {
    RecordKey::new().u32(std::process::id())
}

pub(super) fn write_metrics(
    table: &mut EngineTable<'_>,
    snapshot: &MetricsSnapshot,
    version: RecordVersion,
) -> Result<(), Error> {
    let value = ENGINE_METRICS.encode_value(snapshot)?;
    table
        .insert(
            ENGINE_METRICS.physical_key(&metrics_key()).as_slice(),
            stored_record(version, &value).as_slice(),
        )
        .map_err(store_err("insert", ENGINE_METRICS.name()))?;
    Ok(())
}

pub(super) fn remove_metrics(table: &mut EngineTable<'_>) -> Result<(), Error> {
    table
        .remove(ENGINE_METRICS.physical_key(&metrics_key()).as_slice())
        .map_err(store_err("remove", ENGINE_METRICS.name()))?;
    Ok(())
}
