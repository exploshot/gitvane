use std::sync::Mutex;

use redb::{Database, ReadOnlyTable, ReadTransaction, ReadableDatabase};
use serde::de::DeserializeOwned;
use shared_errors::Error;

use super::{
    keyspace::{Keyspace, Record, RecordKey, RecordVersion},
    read_set::{RangeRead, ReadExtent, ReadSet},
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, commit_counter, stored_version},
};
use crate::error::store_err;

type DecodedRecord<V> = (RecordKey, Result<Record<V>, Error>);

pub struct Snapshot {
    transaction: ReadTransaction,
    reads: Mutex<Vec<RangeRead>>,
}

impl Snapshot {
    pub(super) fn begin(database: &Database) -> Result<Self, Error> {
        let transaction = database.begin_read().map_err(store_err("begin_read", ENGINE_SUBJECT))?;
        Ok(Self { transaction, reads: Mutex::default() })
    }

    fn observe<V>(
        &self,
        keyspace: &Keyspace<V>,
        start: Vec<u8>,
        extent: ReadExtent,
        records: usize,
    ) -> Result<(), Error> {
        self.reads.lock().map_err(store_err("observe", keyspace.name()))?.push(RangeRead {
            keyspace: keyspace.name(),
            start,
            extent,
            records,
        });
        Ok(())
    }

    pub(super) fn into_reads(self) -> Result<ReadSet, Error> {
        let baseline = self.commit_counter()?;
        let reads = self.reads.into_inner().map_err(store_err("observe", ENGINE_SUBJECT))?;
        Ok(ReadSet { baseline, reads })
    }

    pub(super) fn records(&self) -> Result<ReadOnlyTable<&'static [u8], &'static [u8]>, Error> {
        self.transaction.open_table(ENGINE_RECORDS).map_err(store_err("open_table", ENGINE_SUBJECT))
    }

    pub fn get<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<Option<Record<V>>, Error> {
        self.get_projected(keyspace, key)
    }

    pub fn get_projected<V, P: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<Option<Record<P>>, Error> {
        let physical_key = keyspace.physical_key(key);
        let records = self.records()?;
        let stored =
            records.get(physical_key.as_slice()).map_err(store_err("get", keyspace.name()))?;
        self.observe(keyspace, physical_key, ReadExtent::Record, usize::from(stored.is_some()))?;
        stored.map(|stored| keyspace.decode_projection(stored.value())).transpose()
    }

    pub fn version<V>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<RecordVersion, Error> {
        let physical_key = keyspace.physical_key(key);
        let version = stored_version(&self.records()?, &physical_key)?;
        let present = version != RecordVersion::ABSENT;
        self.observe(keyspace, physical_key, ReadExtent::Record, usize::from(present))?;
        Ok(version)
    }

    fn walk_prefix<V>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
        from: &RecordKey,
        mut visit: impl FnMut(&[u8], &[u8]) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let start = keyspace.physical_key(from);
        let mut records = 0;
        for entry in self
            .records()?
            .range(start.as_slice()..)
            .map_err(store_err("range", keyspace.name()))?
        {
            let (key, value) = entry.map_err(store_err("range", keyspace.name()))?;
            match key.value().strip_prefix(keyspace.prefix().bytes) {
                Some(record_key) if record_key.starts_with(prefix.as_bytes()) => {
                    records += 1;
                    let visited = visit(record_key, value.value());
                    if !matches!(visited, Ok(true)) {
                        let last = ReadExtent::Through(key.value().to_vec());
                        self.observe(keyspace, start.clone(), last, records)?;
                        return visited.map(drop);
                    }
                }
                Some(_) | None => break,
            }
        }
        let whole = ReadExtent::Prefix(keyspace.physical_key(prefix));
        self.observe(keyspace, start, whole, records)
    }

    pub fn scan_prefix<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<Vec<(RecordKey, Record<V>)>, Error> {
        self.scan_prefix_from(keyspace, prefix, prefix, usize::MAX)
    }

    pub fn scan_each<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<Vec<DecodedRecord<V>>, Error> {
        let mut records = Vec::new();
        self.walk_prefix(keyspace, prefix, prefix, |record_key, value| {
            records.push((RecordKey::from_encoded(record_key), keyspace.decode_record(value)));
            Ok(true)
        })?;
        Ok(records)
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
