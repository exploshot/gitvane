use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::RepositorySettings;
use shared_types::settings_schema::SettingScope;

use crate::SqlStore;
use crate::settings_file::{read, repository_path, write};

pub fn get_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositorySettings> {
    let path = repository_path(store, repository_identity)?;
    match read(&path, SettingScope::Repository)? {
        Some(settings) => Ok(settings),
        None => Ok(RepositorySettings::default()),
    }
}

pub fn put_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
    settings_value: RepositorySettings,
) -> Result<RepositorySettings> {
    let path = repository_path(store, repository_identity)?;
    if !Path::new(repository_identity).is_dir() {
        return Err(Error::RepositoryNotFound { path: repository_identity.into() });
    }
    write(&path, &settings_value)?;
    Ok(settings_value)
}
