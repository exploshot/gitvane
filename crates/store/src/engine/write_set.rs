use redb::ReadableTable;
use serde::Serialize;
use shared_errors::Error;

use super::{
    keyspace::{DurabilityClass, Keyspace, RecordKey, RecordVersion, stored_record},
    table::{EngineTable, stored_version},
};
use crate::error::store_err;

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
        self.stage(keyspace, key, None, Mutation::Put(encoded));
        Ok(())
    }

    pub fn put_if<V: Serialize>(
        &mut self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        expected: RecordVersion,
        value: &V,
    ) -> Result<(), Error> {
        let encoded = keyspace.encode_value(value)?;
        self.stage(keyspace, key, Some(expected), Mutation::Put(encoded));
        Ok(())
    }

    pub fn delete<V>(&mut self, keyspace: &Keyspace<V>, key: &RecordKey) {
        self.stage(keyspace, key, None, Mutation::Delete);
    }

    pub fn delete_if<V>(
        &mut self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        expected: RecordVersion,
    ) {
        self.stage(keyspace, key, Some(expected), Mutation::Delete);
    }

    pub fn delete_prefix<V>(&mut self, keyspace: &Keyspace<V>, prefix: &RecordKey) {
        self.stage(keyspace, prefix, None, Mutation::DeletePrefix);
    }

    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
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
    ) {
        self.durability = self.durability.max(keyspace.durability());
        self.writes.push(StagedWrite {
            keyspace: keyspace.name(),
            physical_key: keyspace.physical_key(key),
            expected,
            mutation,
        });
    }

    pub(super) fn apply(
        &self,
        table: &mut EngineTable<'_>,
        version: RecordVersion,
    ) -> Result<Result<(), Error>, Error> {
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
