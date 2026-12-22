use shared_errors::Error;
use shared_types::RepositorySettings;
use shared_types::repository_settings::{GitOverrides, PullRequestOverrides};

use super::{
    keyspace::{RecordVersion, split_record, stored_record},
    registry::REPOSITORY_SETTINGS,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::{store_err, store_failure};

const LEGACY_VALUE_FORMAT: u8 = 1;
const SANDBOX_VALUE_FORMAT: u8 = 2;

type SandboxRecord = (Option<bool>, Option<bool>, PullRequestOverrides, GitOverrides);

pub(super) fn migrate_repository_settings(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &REPOSITORY_SETTINGS, upgraded_record)
}

pub(super) fn drop_sandbox_setting(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &REPOSITORY_SETTINGS, without_sandbox)
}

fn parts(stored: &[u8]) -> Result<(RecordVersion, u8, &[u8]), Error> {
    let (version, value) = split_record(stored, REPOSITORY_SETTINGS.name())?;
    let (format, payload) = value.split_first().ok_or_else(|| {
        store_failure("migrate", REPOSITORY_SETTINGS.name(), "value format byte missing")
    })?;
    Ok((version, *format, payload))
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, format, payload) = parts(stored)?;
    if format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let (structural_merge, _): (bool, bool) =
        postcard::from_bytes(payload).map_err(store_err("decode", REPOSITORY_SETTINGS.name()))?;
    let settings = RepositorySettings {
        structural_merge_enabled: Some(structural_merge),
        ..RepositorySettings::default()
    };
    Ok(stored_record(version, &REPOSITORY_SETTINGS.encode_value(&settings)?))
}

fn without_sandbox(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, format, payload) = parts(stored)?;
    if format != SANDBOX_VALUE_FORMAT {
        return Ok(stored.to_vec());
    }
    let (structural_merge_enabled, _, pull_requests, git): SandboxRecord =
        postcard::from_bytes(payload).map_err(store_err("decode", REPOSITORY_SETTINGS.name()))?;
    let settings = RepositorySettings {
        structural_merge_enabled,
        pull_requests,
        git,
        ..RepositorySettings::default()
    };
    Ok(stored_record(version, &REPOSITORY_SETTINGS.encode_value(&settings)?))
}
