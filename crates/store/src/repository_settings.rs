use shared_errors::Result;
use shared_types::RepositorySettings;
use shared_types::settings_schema::SettingScope;

use crate::SqlStore;
use crate::settings_file::{SavedSettings, read, repository_path, require_available, update};

pub fn get_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositorySettings> {
    let path = repository_path(store, repository_identity)?;
    match read(&path, SettingScope::Repository)? {
        Some(settings) => Ok(settings),
        None => require_available(store, &path).map(|()| RepositorySettings::default()),
    }
}

pub fn update_repository_settings(
    store: &SqlStore,
    repository_identity: &str,
    change: impl FnOnce(SavedSettings<RepositorySettings>) -> Result<RepositorySettings>,
) -> Result<RepositorySettings> {
    let path = repository_path(store, repository_identity)?;
    require_available(store, &path)?;
    update(&path, SettingScope::Repository, change)
}
