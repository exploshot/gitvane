use shared_errors::Error;
use shared_types::RepositorySettings;
use shared_types::repository_settings::{GitOverrides, PullRequestOverrides};

use super::{
    keyspace::stored_record,
    registry::REPOSITORY_SETTINGS,
    table::{EngineTable, legacy_payload, rewrite_keyspace, value_parts},
};
use crate::error::store_err;

const SANDBOX_VALUE_FORMAT: u8 = 2;

type SandboxRecord = (Option<bool>, Option<bool>, PullRequestOverrides, GitOverrides);

pub(super) fn migrate_repository_settings(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &REPOSITORY_SETTINGS, upgraded_record)
}

pub(super) fn drop_sandbox_setting(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &REPOSITORY_SETTINGS, without_sandbox)
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, payload) = legacy_payload(stored, REPOSITORY_SETTINGS.name())?;
    let (structural_merge, _): (bool, bool) =
        postcard::from_bytes(payload).map_err(store_err("decode", REPOSITORY_SETTINGS.name()))?;
    let settings = RepositorySettings {
        structural_merge_enabled: Some(structural_merge),
        ..RepositorySettings::default()
    };
    Ok(stored_record(version, &REPOSITORY_SETTINGS.encode_value(&settings)?))
}

fn without_sandbox(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, format, payload) = value_parts(stored, REPOSITORY_SETTINGS.name())?;
    if format != SANDBOX_VALUE_FORMAT {
        return Ok(stored.to_vec());
    }
    let (structural_merge_enabled, _, pull_requests, git): SandboxRecord =
        postcard::from_bytes(payload).map_err(store_err("decode", REPOSITORY_SETTINGS.name()))?;
    let settings = RepositorySettings { structural_merge_enabled, pull_requests, git };
    Ok(stored_record(version, &REPOSITORY_SETTINGS.encode_value(&settings)?))
}
