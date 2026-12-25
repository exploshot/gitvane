use redb::{ReadableTable, Table, TableDefinition};
use serde::de::DeserializeOwned;
use shared_errors::Error;

use super::{
    keyspace::{Keyspace, Record, RecordKey, RecordVersion, split_record, stored_record},
    registry::{COMMIT_COUNTER, FORMAT_VERSION},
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

pub(super) fn rewrite_keyspace<V>(
    table: &mut EngineTable<'_>,
    keyspace: &Keyspace<V>,
    rewrite: impl Fn(&[u8]) -> Result<Vec<u8>, Error>,
) -> Result<(), Error> {
    let prefix = keyspace.prefix().bytes;
    let mut upgraded = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", keyspace.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", keyspace.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        upgraded.push((key.value().to_vec(), rewrite(stored.value())?));
    }
    for (key, record) in upgraded {
        table
            .insert(key.as_slice(), record.as_slice())
            .map_err(store_err("insert", keyspace.name()))?;
    }
    Ok(())
}

const LEGACY_VALUE_FORMAT: u8 = 1;

pub(super) fn value_parts<'a>(
    stored: &'a [u8],
    keyspace: &str,
) -> Result<(RecordVersion, u8, &'a [u8]), Error> {
    let (version, value) = split_record(stored, keyspace)?;
    let (format, payload) = value
        .split_first()
        .ok_or_else(|| store_failure("migrate", keyspace, "value format byte missing"))?;
    Ok((version, *format, payload))
}

pub(super) fn legacy_payload<'a>(
    stored: &'a [u8],
    keyspace: &str,
) -> Result<(RecordVersion, &'a [u8]), Error> {
    let (version, format, payload) = value_parts(stored, keyspace)?;
    if format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    Ok((version, payload))
}

pub(super) fn append_to_values<V: DeserializeOwned>(
    table: &mut EngineTable<'_>,
    keyspace: &Keyspace<V>,
    suffix: &[u8],
) -> Result<(), Error> {
    rewrite_keyspace(table, keyspace, |stored| {
        legacy_payload(stored, keyspace.name())?;
        let upgraded = [stored, suffix].concat();
        keyspace.decode_record(&upgraded)?;
        Ok(upgraded)
    })
}

pub(super) fn clear_prefix(
    table: &mut EngineTable<'_>,
    prefix: &[u8],
    subject: &str,
) -> Result<(), Error> {
    let mut stale = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", subject))? {
        let (key, _) = entry.map_err(store_err("iter", subject))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        stale.push(key.value().to_vec());
    }
    for key in stale {
        table.remove(key.as_slice()).map_err(store_err("remove", subject))?;
    }
    Ok(())
}

pub(super) fn backfill_index<S, P, I>(
    table: &mut EngineTable<'_>,
    source: &Keyspace<S>,
    index: &Keyspace<I>,
    derive: impl Fn(&P) -> (RecordKey, I),
) -> Result<(), Error>
where
    P: DeserializeOwned,
    I: serde::Serialize,
{
    let prefix = source.prefix().bytes;
    let mut derived = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", source.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", source.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        let record = source.decode_projection::<P>(stored.value())?;
        let (index_key, index_value) = derive(&record.value);
        derived.push((
            index.physical_key(&index_key),
            stored_record(record.version, &index.encode_value(&index_value)?),
        ));
    }
    for (key, record) in derived {
        table
            .insert(key.as_slice(), record.as_slice())
            .map_err(store_err("insert", index.name()))?;
    }
    Ok(())
}
