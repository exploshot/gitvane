use redb::ReadableTable;
use serde::Serialize;
use shared_errors::Error;

use super::{
    keyspace::{
        DurabilityClass, Keyspace, MAX_RECORD_BYTES, RECORD_VERSION_BYTES, RecordKey,
        RecordVersion, stored_record,
    },
    read_set::ReadSet,
    registry::ENGINE_RESERVED,
    table::{EngineTable, stored_version},
};
use crate::error::{store_err, store_failure};

enum Mutation {
    Put(Vec<u8>),
    Delete,
    DeletePrefix,
}

struct StagedWrite {
    keyspace: &'static str,
    physical_key: Vec<u8>,
    expected: Option<RecordVersion>,
    mutation: Mutation,
}

#[derive(Default)]
pub struct WriteSet {
    writes: Vec<StagedWrite>,
    durability: DurabilityClass,
    reads: ReadSet,
}

impl WriteSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put<V: Serialize>(
        &mut self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        value: &V,
    ) -> Result<(), Error> {
        let encoded = keyspace.encode_value(value)?;
        self.stage(keyspace, key, None, Mutation::Put(encoded))
    }

    pub fn put_if<V: Serialize>(
        &mut self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        expected: RecordVersion,
        value: &V,
    ) -> Result<(), Error> {
        let encoded = keyspace.encode_value(value)?;
        self.stage(keyspace, key, Some(expected), Mutation::Put(encoded))
    }

    pub fn delete<V>(&mut self, keyspace: &Keyspace<V>, key: &RecordKey) -> Result<(), Error> {
        self.stage(keyspace, key, None, Mutation::Delete)
    }

    pub fn delete_if<V>(
        &mut self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        expected: RecordVersion,
    ) -> Result<(), Error> {
        self.stage(keyspace, key, Some(expected), Mutation::Delete)
    }

    pub fn delete_prefix<V>(
        &mut self,
        keyspace: &Keyspace<V>,
        prefix: &RecordKey,
    ) -> Result<(), Error> {
        self.stage(keyspace, prefix, None, Mutation::DeletePrefix)
    }

    pub fn stages_put<V>(&self, keyspace: &Keyspace<V>, key: &RecordKey) -> bool {
        matches!(self.last_mutation(keyspace, key), Some(Mutation::Put(_)))
    }

    pub fn stages_delete<V>(&self, keyspace: &Keyspace<V>, key: &RecordKey) -> bool {
        matches!(self.last_mutation(keyspace, key), Some(Mutation::Delete | Mutation::DeletePrefix))
    }

    fn last_mutation<V>(&self, keyspace: &Keyspace<V>, key: &RecordKey) -> Option<&Mutation> {
        let physical_key = keyspace.physical_key(key);
        self.writes
            .iter()
            .rev()
            .find(|write| match write.mutation {
                Mutation::DeletePrefix => physical_key.starts_with(&write.physical_key),
                Mutation::Put(_) | Mutation::Delete => write.physical_key == physical_key,
            })
            .map(|write| &write.mutation)
    }

    pub(super) fn depending_on(mut self, reads: ReadSet) -> Self {
        self.reads = reads;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }

    pub fn staged_bytes(&self) -> u64 {
        self.writes
            .iter()
            .map(|write| match &write.mutation {
                Mutation::Put(value) => (write.physical_key.len() + value.len()) as u64,
                Mutation::Delete | Mutation::DeletePrefix => 0,
            })
            .sum()
    }

    pub fn durability(&self) -> DurabilityClass {
        self.durability
    }

    fn stage<V>(
        &mut self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        expected: Option<RecordVersion>,
        mutation: Mutation,
    ) -> Result<(), Error> {
        if ENGINE_RESERVED.contains(&keyspace.prefix()) {
            return Err(Error::StoreReservedKeyspace { keyspace: keyspace.name() });
        }
        let physical_key = keyspace.physical_key(key);
        let stored_bytes = match &mutation {
            Mutation::Put(value) => value.len() + RECORD_VERSION_BYTES,
            Mutation::Delete | Mutation::DeletePrefix => 0,
        };
        if physical_key.len().max(stored_bytes) > MAX_RECORD_BYTES {
            return Err(store_failure("stage", keyspace.name(), "record exceeds size limit"));
        }
        self.durability = self.durability.max(keyspace.durability());
        self.writes.push(StagedWrite {
            keyspace: keyspace.name(),
            physical_key,
            expected,
            mutation,
        });
        Ok(())
    }

    pub(super) fn apply(
        &self,
        table: &mut EngineTable<'_>,
        latest: RecordVersion,
        version: RecordVersion,
    ) -> Result<Result<(), Error>, Error> {
        if let Err(conflict) = self.reads.check(table, latest)? {
            return Ok(Err(conflict));
        }
        for write in &self.writes {
            if let Some(expected) = write.expected {
                let found = stored_version(&*table, &write.physical_key)?;
                if found != expected {
                    return Ok(Err(Error::StoreWriteConflict {
                        keyspace: write.keyspace,
                        expected: expected.get(),
                        found: found.get(),
                    }));
                }
            }
        }
        for write in &self.writes {
            match &write.mutation {
                Mutation::Put(value) => {
                    table
                        .insert(
                            write.physical_key.as_slice(),
                            stored_record(version, value).as_slice(),
                        )
                        .map_err(store_err("insert", write.keyspace))?;
                }
                Mutation::Delete => {
                    table
                        .remove(write.physical_key.as_slice())
                        .map_err(store_err("remove", write.keyspace))?;
                }
                Mutation::DeletePrefix => {
                    for physical_key in prefixed_keys(table, write)? {
                        table
                            .remove(physical_key.as_slice())
                            .map_err(store_err("remove", write.keyspace))?;
                    }
                }
            }
        }
        Ok(Ok(()))
    }
}

fn prefixed_keys(table: &EngineTable<'_>, write: &StagedWrite) -> Result<Vec<Vec<u8>>, Error> {
    let mut keys = Vec::new();
    for entry in
        table.range(write.physical_key.as_slice()..).map_err(store_err("range", write.keyspace))?
    {
        let (key, _) = entry.map_err(store_err("range", write.keyspace))?;
        if !key.value().starts_with(&write.physical_key) {
            break;
        }
        keys.push(key.value().to_vec());
    }
    Ok(keys)
}
