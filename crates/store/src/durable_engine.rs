use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::{Error, Result};

use crate::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, Keyspace, Record, RecordKey, Snapshot, WriteSet,
};
use crate::error::store_failure;

pub const DURABLE_ENGINE_FILE_NAME: &str = "durable.engine.redb";
const DURABLE_ENGINE_SUBJECT: &str = "durable_engine";
const OPTIMISTIC_ATTEMPTS: usize = 32;

pub fn durable_engine_path(sql_database_path: &Path) -> PathBuf {
    sql_database_path.with_file_name(DURABLE_ENGINE_FILE_NAME)
}

pub(crate) struct DurableEngine {
    engine: Mutex<Option<Arc<Engine>>>,
}

impl DurableEngine {
    pub(crate) fn open(sql_database_path: &Path) -> Result<Self> {
        let engine = Engine::open(&durable_engine_path(sql_database_path), DEFAULT_COMMIT_LIMITS)?;
        Ok(Self { engine: Mutex::new(Some(Arc::new(engine))) })
    }

    pub(crate) fn close(&self) -> Result<()> {
        let engine = self
            .engine
            .lock()
            .map_err(|_| store_failure("close", DURABLE_ENGINE_SUBJECT, "engine lock poisoned"))?
            .take();
        match engine.and_then(Arc::into_inner) {
            Some(engine) => engine.close(),
            None => Ok(()),
        }
    }

    fn handle(&self) -> Result<Arc<Engine>> {
        self.engine
            .lock()
            .map_err(|_| store_failure("handle", DURABLE_ENGINE_SUBJECT, "engine lock poisoned"))?
            .clone()
            .ok_or_else(|| store_failure("handle", DURABLE_ENGINE_SUBJECT, "engine is closed"))
    }

    pub(crate) fn snapshot(&self) -> Result<Snapshot> {
        self.handle()?.snapshot()
    }

    pub(crate) fn get<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<Option<Record<V>>> {
        self.handle()?.snapshot()?.get(keyspace, key)
    }

    pub(crate) fn scan<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
    ) -> Result<Vec<(RecordKey, Record<V>)>> {
        self.handle()?.snapshot()?.scan_prefix(keyspace, &RecordKey::new())
    }

    pub(crate) fn put<V: Serialize>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        value: &V,
    ) -> Result<()> {
        let mut writes = WriteSet::new();
        writes.put(keyspace, key, value)?;
        self.commit(writes)
    }

    pub(crate) fn delete_if_present<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<bool> {
        let engine = self.handle()?;
        let Some(record) = engine.snapshot()?.get(keyspace, key)? else {
            return Ok(false);
        };
        let mut writes = WriteSet::new();
        writes.delete_if(keyspace, key, record.version);
        engine.submit(writes)?.wait()?;
        Ok(true)
    }

    pub(crate) fn commit(&self, writes: WriteSet) -> Result<()> {
        self.handle()?.submit(writes)?.wait().map(drop)
    }

    pub(crate) fn commit_optimistic<T>(
        &self,
        mut stage: impl FnMut(&Snapshot) -> Result<(WriteSet, T)>,
    ) -> Result<T> {
        let engine = self.handle()?;
        let mut remaining = OPTIMISTIC_ATTEMPTS;
        loop {
            let (writes, staged) = stage(&engine.snapshot()?)?;
            if writes.is_empty() {
                return Ok(staged);
            }
            match engine.submit(writes)?.wait() {
                Ok(_) => return Ok(staged),
                Err(Error::StoreWriteConflict { .. }) if remaining > 1 => remaining -= 1,
                Err(error) => return Err(error),
            }
        }
    }
}
