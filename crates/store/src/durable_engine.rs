use std::{
    collections::HashMap,
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak},
};

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::Result;

use crate::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, Keyspace, PeerDirectory, Record, RecordKey, RecordVersion,
    ResilientEngine, Snapshot, WriteSet, format_marker_path,
};
use crate::error::store_failure;
use crate::sql::subjects::STORE_SUBJECT;

pub const DURABLE_ENGINE_FILE_NAME: &str = "durable.engine.redb";
const RESTORING_SUFFIX: &str = ".restoring";
const NOT_RESTORED: &str = "store copy not restored";
const LATER_BACKUP: &str = "later";

fn durable_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(DURABLE_ENGINE_FILE_NAME)
}

pub fn copy_durable_store(app_data_dir: &Path, destination: &Path) -> Result<()> {
    registry_open(&durable_path(app_data_dir))?.copy_to(destination)
}

pub fn durable_store_holders(app_data_dir: &Path) -> Result<Vec<u32>> {
    let peers = PeerDirectory::beside(&durable_path(app_data_dir)).read()?;
    Ok(peers.into_iter().map(|peer| peer.process_id).collect())
}

pub fn restore_durable_store(app_data_dir: &Path, copy: &Path, backup: &Path) -> Result<()> {
    let failed = |_| store_failure("restore", STORE_SUBJECT, NOT_RESTORED);
    let current = durable_path(app_data_dir);
    let marker = format_marker_path(&current);
    let mut staging = current.clone().into_os_string();
    staging.push(RESTORING_SUFFIX);
    fs::copy(copy, &staging).map_err(failed)?;
    File::open(&staging).and_then(|file| file.sync_all()).map_err(failed)?;
    let mut folder = backup.to_path_buf();
    while holds_another_store(&durable_path(&folder), &current).map_err(failed)? {
        folder.push(LATER_BACKUP);
    }
    fs::create_dir_all(&folder).map_err(failed)?;
    let kept = durable_path(&folder);
    if !kept.try_exists().map_err(failed)? {
        fs::hard_link(&current, &kept).map_err(failed)?;
    }
    if marker.try_exists().map_err(failed)? {
        fs::rename(&marker, format_marker_path(&kept)).map_err(failed)?;
    }
    fs::rename(&staging, &current).map_err(failed)?;
    File::open(app_data_dir).and_then(|folder| folder.sync_all()).map_err(failed)
}

fn holds_another_store(kept: &Path, current: &Path) -> std::io::Result<bool> {
    if !kept.try_exists()? {
        return Ok(false);
    }
    let (kept, current) = (fs::metadata(kept)?, fs::metadata(current)?);
    Ok((kept.dev(), kept.ino()) != (current.dev(), current.ino()))
}

type EngineRegistry = HashMap<PathBuf, Weak<Engine>>;

static ENGINE_REGISTRY: OnceLock<Mutex<EngineRegistry>> = OnceLock::new();

fn lock_registry(operation: &'static str) -> Result<MutexGuard<'static, EngineRegistry>> {
    ENGINE_REGISTRY
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| store_failure(operation, STORE_SUBJECT, "engine registry poisoned"))
}

fn registry_open(path: &Path) -> Result<Arc<Engine>> {
    let mut registry = lock_registry("open")?;
    match registry.get(path).and_then(Weak::upgrade) {
        Some(shared) => Ok(shared),
        None => {
            let opened = Arc::new(Engine::open(path, DEFAULT_COMMIT_LIMITS)?);
            registry.insert(path.to_path_buf(), Arc::downgrade(&opened));
            Ok(opened)
        }
    }
}

fn evict_registry(path: &Path, failed: &Arc<Engine>) -> Result<()> {
    let mut registry = lock_registry("discard")?;
    if registry
        .get(path)
        .and_then(Weak::upgrade)
        .is_some_and(|current| Arc::ptr_eq(&current, failed))
    {
        registry.remove(path);
    }
    Ok(())
}

pub(crate) struct DurableEngine {
    path: PathBuf,
    engine: ResilientEngine,
}

impl DurableEngine {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let path = path.to_path_buf();
        let engine = registry_open(&path)?;
        Ok(Self { path, engine: ResilientEngine::new(engine) })
    }

    pub(crate) fn close(&self) -> Result<()> {
        let Some(taken) = self.engine.close()? else { return Ok(()) };
        let mut registry = lock_registry("close")?;
        let still_registered = registry
            .get(&self.path)
            .and_then(Weak::upgrade)
            .is_some_and(|current| Arc::ptr_eq(&current, &taken));
        match Arc::into_inner(taken) {
            Some(engine) => {
                if still_registered {
                    registry.remove(&self.path);
                }
                engine.close()
            }
            None => Ok(()),
        }
    }

    pub(crate) fn handle(&self) -> Result<Arc<Engine>> {
        self.engine.get(|| registry_open(&self.path))
    }

    pub(crate) fn with_engine<T>(&self, work: impl FnOnce(&Engine) -> Result<T>) -> Result<T> {
        self.engine.run_with(
            || registry_open(&self.path),
            work,
            |failed| evict_registry(&self.path, failed),
        )
    }

    pub(crate) fn snapshot(&self) -> Result<Snapshot> {
        self.with_engine(Engine::snapshot)
    }

    pub(crate) fn get<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<Option<Record<V>>> {
        self.with_engine(|engine| engine.snapshot()?.get(keyspace, key))
    }

    pub(crate) fn scan<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
    ) -> Result<Vec<(RecordKey, Record<V>)>> {
        self.with_engine(|engine| engine.snapshot()?.scan_prefix(keyspace, &RecordKey::new()))
    }

    pub(crate) fn scan_values<V: DeserializeOwned>(
        &self,
        keyspace: &Keyspace<V>,
    ) -> Result<Vec<V>> {
        self.with_engine(|engine| engine.snapshot()?.scan_values(keyspace, &RecordKey::new()))
    }

    pub(crate) fn put<V: Serialize>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
        value: &V,
    ) -> Result<()> {
        self.commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            writes.put(keyspace, key, value)?;
            Ok((writes, ()))
        })
    }

    pub(crate) fn delete_if_present<V>(
        &self,
        keyspace: &Keyspace<V>,
        key: &RecordKey,
    ) -> Result<bool> {
        self.commit_optimistic(|snapshot| {
            let present = snapshot.version(keyspace, key)? != RecordVersion::ABSENT;
            let mut writes = WriteSet::new();
            if present {
                writes.delete(keyspace, key)?;
            }
            Ok((writes, present))
        })
    }

    pub(crate) fn update<T>(
        &self,
        stage: impl FnMut(&Snapshot, &mut WriteSet) -> Result<T>,
    ) -> Result<T> {
        self.with_engine(move |engine| engine.update(stage))
    }

    pub(crate) fn commit_optimistic<T>(
        &self,
        stage: impl FnMut(&Snapshot) -> Result<(WriteSet, T)>,
    ) -> Result<T> {
        self.with_engine(move |engine| engine.commit_optimistic(stage))
    }
}
