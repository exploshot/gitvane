use std::{fs::OpenOptions, io::ErrorKind, path::Path};

use shared_errors::Result;

use crate::error::store_err;

pub const LEGACY_STATE_FILE_NAME: &str = "state.sqlite3";
pub const LEGACY_STATE_MARKER_FILE_NAME: &str = "state.sqlite3.discarded";
const PROBE_OPERATION: &str = "probe_legacy_state";
const ACKNOWLEDGE_OPERATION: &str = "acknowledge_legacy_state";
const LEGACY_STATE_SUBJECT: &str = "legacy_state";
const LEGACY_STATE_DISCARDED_SUMMARY: &str = "This profile still holds state.sqlite3 from before the storage engine. None of its records were imported: stacks, reviews, settings, accounts and every other durable record start empty.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyStateDiscarded;

impl LegacyStateDiscarded {
    pub fn summary(&self) -> String {
        LEGACY_STATE_DISCARDED_SUMMARY.to_owned()
    }
}

pub fn legacy_state_present(profile_directory: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(profile_directory.join(LEGACY_STATE_FILE_NAME)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(store_err(PROBE_OPERATION, LEGACY_STATE_SUBJECT)(error)),
    }
}

pub fn take_legacy_state_notice(profile_directory: &Path) -> Result<Option<LegacyStateDiscarded>> {
    if !legacy_state_present(profile_directory)? {
        return Ok(None);
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(profile_directory.join(LEGACY_STATE_MARKER_FILE_NAME))
    {
        Ok(_) => Ok(Some(LegacyStateDiscarded)),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(store_err(ACKNOWLEDGE_OPERATION, LEGACY_STATE_SUBJECT)(error)),
    }
}
