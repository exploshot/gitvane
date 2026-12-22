use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};

use crate::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, EngineCompaction, EngineInspection, MetricsSnapshot,
    PeerDirectory, PeerMetrics, VerifyFinding, compact_exclusive,
};
use crate::error::{store_err, store_failure};
use crate::secure_fs::open_private_directory;

pub const CACHE_ENGINE_FILE_NAME: &str = "cache.engine.redb";
const CACHE_ENGINE_SUBJECT: &str = "cache_engine";

pub fn cache_engine_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(CACHE_ENGINE_FILE_NAME)
}

pub fn open_cache_engine(app_data_dir: &Path) -> Result<Engine> {
    open_rebuildable_engine(&cache_engine_path(&rebuildable_directory(app_data_dir)?))
}

pub(crate) fn rebuildable_directory(app_data_dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(app_data_dir)
        .map_err(store_err("create_directory", CACHE_ENGINE_SUBJECT))?;
    let directory = app_data_dir
        .canonicalize()
        .map_err(store_err("canonicalize_directory", CACHE_ENGINE_SUBJECT))?;
    open_private_directory(&directory)?;
    Ok(directory)
}

pub(crate) fn open_rebuildable_engine(path: &Path) -> Result<Engine> {
    match Engine::open_rebuildable(path, DEFAULT_COMMIT_LIMITS) {
        Err(Error::Store { .. } | Error::Migration { .. }) => rebuild(path),
        opened => opened,
    }
}

fn rebuild(path: &Path) -> Result<Engine> {
    std::fs::remove_file(path).map_err(store_err("remove_cache", CACHE_ENGINE_SUBJECT))?;
    Engine::open_rebuildable(path, DEFAULT_COMMIT_LIMITS)
}

pub fn inspect_cache_engine(
    app_data_dir: &Path,
    only: Option<&str>,
    sample_limit: usize,
) -> Result<EngineInspection> {
    with_existing_engine(app_data_dir, |engine| engine.inspect(only, sample_limit))
}

pub fn verify_cache_engine(app_data_dir: &Path) -> Result<Vec<VerifyFinding>> {
    with_existing_engine(app_data_dir, Engine::verify)
}

pub fn cache_engine_peer_metrics(app_data_dir: &Path) -> Result<Vec<PeerMetrics>> {
    existing_engine_path(app_data_dir).and_then(|path| PeerDirectory::beside(&path).read())
}

pub fn cache_engine_metrics(app_data_dir: &Path) -> Result<Option<MetricsSnapshot>> {
    if !cache_engine_path(app_data_dir).is_file() {
        return Ok(None);
    }
    Ok(MetricsSnapshot::aggregate(
        &cache_engine_peer_metrics(app_data_dir)?
            .iter()
            .map(|peer| peer.metrics)
            .collect::<Vec<_>>(),
    ))
}

pub fn compact_cache_engine(app_data_dir: &Path) -> Result<EngineCompaction> {
    compact_exclusive(&existing_engine_path(app_data_dir)?)
}

fn existing_engine_path(app_data_dir: &Path) -> Result<PathBuf> {
    let path = cache_engine_path(app_data_dir);
    if path.is_file() {
        Ok(path)
    } else {
        Err(store_failure("open_existing", CACHE_ENGINE_SUBJECT, "cache engine file missing"))
    }
}

fn with_existing_engine<T>(
    app_data_dir: &Path,
    read: impl FnOnce(&Engine) -> Result<T>,
) -> Result<T> {
    let engine =
        Engine::open_rebuildable(&existing_engine_path(app_data_dir)?, DEFAULT_COMMIT_LIMITS)?;
    let outcome = read(&engine);
    engine.close()?;
    outcome
}
