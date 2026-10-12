use std::path::Path;

use git_engine::StructuralPolicy;
use shared_errors::{Error, Result};
use shared_types::RepositorySettings;
use shared_types::repository_settings::RepositorySettingsOperation;

const REPOSITORY_IDENTITY_NOT_UTF8: &str = "repository identity is not UTF-8";

fn identity(common_directory: &Path) -> Result<&str> {
    common_directory
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_IDENTITY_NOT_UTF8.to_owned() })
}

pub fn read(store: &store::SqlStore, common_directory: &Path) -> Result<RepositorySettings> {
    store::get_repository_settings(store, identity(common_directory)?)
}

pub fn set(
    store: &store::SqlStore,
    common_directory: &Path,
    structural_merge_enabled: bool,
) -> Result<RepositorySettings> {
    let mut settings = read(store, common_directory)?;
    settings.structural_merge_enabled = structural_merge_enabled;
    store::put_repository_settings(store, identity(common_directory)?, settings)
}

pub fn set_os_sandbox_agents(
    store: &store::SqlStore,
    common_directory: &Path,
    enabled: bool,
) -> Result<RepositorySettings> {
    let mut settings = read(store, common_directory)?;
    settings.os_sandbox_agents_enabled = enabled;
    store::put_repository_settings(store, identity(common_directory)?, settings)
}

pub fn execute(
    store: &store::SqlStore,
    common_directory: &Path,
    operation: RepositorySettingsOperation,
) -> Result<RepositorySettings> {
    match operation {
        RepositorySettingsOperation::Show => read(store, common_directory),
        RepositorySettingsOperation::SetStructuralMergeEnabled(enabled) => {
            set(store, common_directory, enabled)
        }
        RepositorySettingsOperation::SetOsSandboxAgentsEnabled(enabled) => {
            set_os_sandbox_agents(store, common_directory, enabled)
        }
    }
}

pub fn policy(store: &store::SqlStore, common_directory: &Path) -> Result<StructuralPolicy> {
    let settings = read(store, common_directory)?;
    Ok(StructuralPolicy::from_enabled(settings.structural_merge_enabled))
}

pub fn policy_at(repository_path: &str) -> Result<StructuralPolicy> {
    let metadata = git_engine::repository_metadata(repository_path)?;
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    policy(&store, metadata.common())
}
