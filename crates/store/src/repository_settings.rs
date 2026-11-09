use shared_errors::Result;
use shared_types::RepositorySettings;

use crate::SqlStore;
use crate::engine::{REPOSITORY_SETTINGS, RecordKey};

pub fn get_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositorySettings> {
    let key = RecordKey::new().text(repository_identity);
    match store.durable().get(&REPOSITORY_SETTINGS, &key)? {
        Some(record) => Ok(record.value),
        None => Ok(RepositorySettings::default()),
    }
}

pub fn put_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
    settings_value: RepositorySettings,
) -> Result<RepositorySettings> {
    let key = RecordKey::new().text(repository_identity);
    store.durable().put(&REPOSITORY_SETTINGS, &key, &settings_value)?;
    Ok(settings_value)
}
