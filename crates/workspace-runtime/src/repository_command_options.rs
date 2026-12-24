use std::path::Path;

use shared_errors::Result;
use shared_types::RepositoryCommandOptions;

use crate::repository_settings::identity;

pub fn read(store: &store::SqlStore, common_directory: &Path) -> Result<RepositoryCommandOptions> {
    store::get_repository_command_options(store, identity(common_directory)?)
}

pub fn set(
    store: &store::SqlStore,
    common_directory: &Path,
    options: RepositoryCommandOptions,
) -> Result<RepositoryCommandOptions> {
    store::put_repository_command_options(store, identity(common_directory)?, options)
}
