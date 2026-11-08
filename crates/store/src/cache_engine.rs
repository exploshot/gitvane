use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};

use crate::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use crate::error::store_err;
use crate::secure_fs::open_private_directory;

pub const CACHE_ENGINE_FILE_NAME: &str = "cache.engine.redb";
const CACHE_ENGINE_SUBJECT: &str = "cache_engine";

pub fn cache_engine_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(CACHE_ENGINE_FILE_NAME)
}

pub fn open_cache_engine(app_data_dir: &Path) -> Result<Engine> {
    std::fs::create_dir_all(app_data_dir)
        .map_err(store_err("create_directory", CACHE_ENGINE_SUBJECT))?;
    let directory = app_data_dir
        .canonicalize()
        .map_err(store_err("canonicalize_directory", CACHE_ENGINE_SUBJECT))?;
    open_private_directory(&directory)?;
    let path = cache_engine_path(&directory);
    match Engine::open(&path, DEFAULT_COMMIT_LIMITS) {
        Err(Error::Store { .. } | Error::Migration { .. }) => rebuild(&path),
        opened => opened,
    }
}

fn rebuild(path: &Path) -> Result<Engine> {
    std::fs::remove_file(path).map_err(store_err("remove_cache", CACHE_ENGINE_SUBJECT))?;
    Engine::open(path, DEFAULT_COMMIT_LIMITS)
}
