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

    fn walk_prefix<V>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        from: &RecordKey,
        mut visit: impl FnMut(&[u8], &[u8]) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let start = keyspace.physical_key(from);
        for entry in self
            .records()?
            .range(start.as_slice()..)
            .map_err(store_err("range", keyspace.name()))?
        {
            let (key, value) = entry.map_err(store_err("range", keyspace.name()))?;
            match key.value().strip_prefix(keyspace.prefix().bytes) {
                Some(record_key) if record_key.starts_with(prefix.as_bytes()) => {
                    if !visit(record_key, value.value())? {
                        break;
                    }
                }
                Some(_) | None => break,
            }
        }
        Ok(())
    }

    pub fn scan_prefix<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<Vec<(RecordKey, Record<V>)>, Error> {
        self.scan_prefix_from(keyspace, prefix, prefix, usize::MAX)
    }

    pub fn scan_values<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<Vec<V>, Error> {
        Ok(self
            .scan_prefix(keyspace, prefix)?
            .into_iter()
            .map(|(_, record)| record.value)
            .collect())
    }

    pub fn keys_in_prefix<V>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<Vec<RecordKey>, Error> {
        let mut keys = Vec::new();
        self.walk_prefix(keyspace, prefix, prefix, |record_key, _| {
            keys.push(RecordKey::from_encoded(record_key));
            Ok(true)
        })?;
        Ok(keys)
    }

    pub fn any_in_prefix<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        mut predicate: impl FnMut(&V) -> bool,
    ) -> Result<bool, Error> {
        self.try_any_in_prefix(keyspace, prefix, |value| Ok(predicate(value)))
    }

    pub fn try_any_in_prefix<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        mut predicate: impl FnMut(&V) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let mut found = false;
        self.walk_prefix(keyspace, prefix, prefix, |_, value| {
            found = predicate(&keyspace.decode_record(value)?.value)?;
            Ok(!found)
        })?;
        Ok(found)
    }

    pub fn scan_prefix_from<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        from: &RecordKey,
        limit: usize,
    ) -> Result<Vec<(RecordKey, Record<V>)>, Error> {
        let mut records = Vec::new();
        if limit == 0 {
            return Ok(records);
        }
        self.walk_prefix(keyspace, prefix, from, |record_key, value| {
            records.push((RecordKey::from_encoded(record_key), keyspace.decode_record(value)?));
            Ok(records.len() < limit)
        })?;
        Ok(records)
    }

    pub fn commit_counter(&self) -> Result<RecordVersion, Error> {
        commit_counter(&self.records()?)
    }
}
