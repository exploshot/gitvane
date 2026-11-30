use redb::{Database, ReadOnlyTable, ReadTransaction, ReadableDatabase};
use serde::de::DeserializeOwned;
use shared_errors::Error;

use super::{
    keyspace::{Keyspace, Record, RecordKey, RecordVersion},
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, commit_counter, stored_version, typed_record},
};
use crate::error::store_err;

pub struct Snapshot {
    transaction: ReadTransaction,
}

impl Snapshot {
    pub(super) fn begin(database: &Database) -> Result<Self, Error> {
        let transaction = database.begin_read().map_err(store_err("begin_read", ENGINE_SUBJECT))?;
        Ok(Self { transaction })
    }

    pub(super) fn records(&self) -> Result<ReadOnlyTable<&'static [u8], &'static [u8]>, Error> {
        self.transaction.open_table(ENGINE_RECORDS).map_err(store_err("open_table", ENGINE_SUBJECT))
    }

    pub fn get<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<Option<Record<V>>, Error> {
        typed_record(&self.records()?, keyspace, key)
    }

    pub fn get_projected<V, P: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<Option<Record<P>>, Error> {
        self.records()?
            .get(keyspace.physical_key(key).as_slice())
            .map_err(store_err("get", keyspace.name()))?
            .map(|stored| keyspace.decode_projection(stored.value()))
            .transpose()
    }

    pub fn version<V>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<RecordVersion, Error> {
        stored_version(&self.records()?, &keyspace.physical_key(key))
    }

    pub fn scan_prefix<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<Vec<(RecordKey, Record<V>)>, Error> {
        let start = keyspace.physical_key(prefix);
        let mut records = Vec::new();
        for entry in self
            .records()?
            .range(start.as_slice()..)
            .map_err(store_err("range", keyspace.name()))?
        {
            let (key, value) = entry.map_err(store_err("range", keyspace.name()))?;
            match key.value().strip_prefix(keyspace.prefix().bytes) {
                Some(record_key) if record_key.starts_with(prefix.as_bytes()) => records.push((
                    RecordKey::from_encoded(record_key),
                    keyspace.decode_record(value.value())?,
                )),
                Some(_) | None => break,
            }
        }
        Ok(records)
    }

    pub fn visit_prefix_projected<V, P: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        mut visit: impl FnMut(Record<P>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let start = keyspace.physical_key(prefix);
        for entry in self
            .records()?
            .range(start.as_slice()..)
            .map_err(store_err("range", keyspace.name()))?
        {
            let (key, value) = entry.map_err(store_err("range", keyspace.name()))?;
            match key.value().strip_prefix(keyspace.prefix().bytes) {
                Some(record_key) if record_key.starts_with(prefix.as_bytes()) => {
                    visit(keyspace.decode_projection(value.value())?)?;
                }
                Some(_) | None => break,
            }
        }
        Ok(())
    }

    pub fn any_in_prefix<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        mut predicate: impl FnMut(&V) -> bool,
    ) -> Result<bool, Error> {
        let start = keyspace.physical_key(prefix);
        for entry in self
            .records()?
            .range(start.as_slice()..)
            .map_err(store_err("range", keyspace.name()))?
        {
            let (key, value) = entry.map_err(store_err("range", keyspace.name()))?;
            match key.value().strip_prefix(keyspace.prefix().bytes) {
                Some(record_key) if record_key.starts_with(prefix.as_bytes()) => {
                    if predicate(&keyspace.decode_record(value.value())?.value) {
                        return Ok(true);
                    }
                }
                Some(_) | None => break,
            }
        }
        Ok(false)
    }

    pub fn scan_prefix_from<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        from: &RecordKey,
        limit: usize,
    ) -> Result<Vec<(RecordKey, Record<V>)>, Error> {
        let start = keyspace.physical_key(from);
        let mut records = Vec::new();
        for entry in self
            .records()?
            .range(start.as_slice()..)
            .map_err(store_err("range", keyspace.name()))?
        {
            if records.len() >= limit {
                break;
            }
            let (key, value) = entry.map_err(store_err("range", keyspace.name()))?;
            match key.value().strip_prefix(keyspace.prefix().bytes) {
                Some(record_key) if record_key.starts_with(prefix.as_bytes()) => records.push((
                    RecordKey::from_encoded(record_key),
                    keyspace.decode_record(value.value())?,
                )),
                Some(_) | None => break,
            }
        }
        Ok(records)
    }

    pub fn commit_counter(&self) -> Result<RecordVersion, Error> {
        commit_counter(&self.records()?)
    }
}
