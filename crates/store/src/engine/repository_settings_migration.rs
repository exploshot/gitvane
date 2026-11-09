use redb::ReadableTable;
use serde::Deserialize;
use shared_errors::Error;
use shared_types::RepositorySettings;

use super::{
    keyspace::{split_record, stored_record},
    registry::REPOSITORY_SETTINGS,
    table::EngineTable,
};
use crate::error::{store_err, store_failure};

const LEGACY_VALUE_FORMAT: u8 = 1;

#[derive(Deserialize)]
struct LegacyRepositorySettings {
    structural_merge_enabled: bool,
    os_sandbox_agents_enabled: bool,
}

pub(super) fn migrate_repository_settings(table: &mut EngineTable<'_>) -> Result<(), Error> {
    let prefix = REPOSITORY_SETTINGS.prefix().bytes;
    let mut upgraded = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", REPOSITORY_SETTINGS.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", REPOSITORY_SETTINGS.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        upgraded.push((key.value().to_vec(), upgraded_record(stored.value())?));
    }
    for (key, record) in upgraded {
        table
            .insert(key.as_slice(), record.as_slice())
            .map_err(store_err("insert", REPOSITORY_SETTINGS.name()))?;
    }
    Ok(())
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, value) = split_record(stored, REPOSITORY_SETTINGS.name())?;
    let (format, payload) = value.split_first().ok_or_else(|| {
        store_failure("migrate", REPOSITORY_SETTINGS.name(), "value format byte missing")
    })?;
    if *format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(*format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let legacy: LegacyRepositorySettings =
        postcard::from_bytes(payload).map_err(store_err("decode", REPOSITORY_SETTINGS.name()))?;
    let settings = RepositorySettings {
        structural_merge_enabled: Some(legacy.structural_merge_enabled),
        os_sandbox_agents_enabled: Some(legacy.os_sandbox_agents_enabled),
        ..RepositorySettings::default()
    };
    Ok(stored_record(version, &REPOSITORY_SETTINGS.encode_value(&settings)?))
}
