use std::{fs, path::Path};

use redb::ConcurrencyMode;
use serde::Serialize;
use shared_errors::Error;

use super::{
    format::{ENGINE_FORMAT, guard_format, open_database},
    table::ENGINE_SUBJECT,
};
use crate::error::store_err;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCompaction {
    pub file_bytes_before: u64,
    pub file_bytes_after: u64,
    pub reclaimed: bool,
}

pub fn compact_exclusive(path: &Path) -> Result<EngineCompaction, Error> {
    let file_bytes_before = file_len(path)?;
    let mut database = open_database(path, ConcurrencyMode::ExclusiveWriter)?;
    guard_format(&database, ENGINE_FORMAT)?;
    let reclaimed = database.compact().map_err(store_err("compact", ENGINE_SUBJECT))?;
    drop(database);
    Ok(EngineCompaction { file_bytes_before, file_bytes_after: file_len(path)?, reclaimed })
}

fn file_len(path: &Path) -> Result<u64, Error> {
    fs::metadata(path).map(|metadata| metadata.len()).map_err(store_err("stat", ENGINE_SUBJECT))
}
