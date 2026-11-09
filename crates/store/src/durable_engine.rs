use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak},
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

type EngineRegistry = HashMap<PathBuf, Weak<Engine>>;

static ENGINE_REGISTRY: OnceLock<Mutex<EngineRegistry>> = OnceLock::new();

fn lock_registry(operation: &'static str) -> Result<MutexGuard<'static, EngineRegistry>> {
    ENGINE_REGISTRY
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| store_failure(operation, DURABLE_ENGINE_SUBJECT, "engine registry poisoned"))
}

pub(crate) struct DurableEngine {
    path: PathBuf,
    engine: Mutex<Option<Arc<Engine>>>,
}

impl DurableEngine {
    pub(crate) fn open(sql_database_path: &Path) -> Result<Self> {
        let path = durable_engine_path(sql_database_path);
        let mut registry = lock_registry("open")?;
        let engine = match registry.get(&path).and_then(Weak::upgrade) {
            Some(shared) => shared,
            None => {
                let opened = Arc::new(Engine::open(&path, DEFAULT_COMMIT_LIMITS)?);
                registry.insert(path.clone(), Arc::downgrade(&opened));
                opened
            }
        };
        Ok(Self { path, engine: Mutex::new(Some(engine)) })
    }

    pub(crate) fn close(&self) -> Result<()> {
        let mut registry = lock_registry("close")?;
        let engine = self
            .engine
            .lock()
            .map_err(|_| store_failure("close", DURABLE_ENGINE_SUBJECT, "engine lock poisoned"))?
            .take();
        match engine.and_then(Arc::into_inner) {
            Some(engine) => {
                registry.remove(&self.path);
                engine.close()
            }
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
        writes.delete_if(keyspace, key, record.version)?;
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
