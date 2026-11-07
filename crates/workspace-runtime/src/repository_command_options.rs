use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::RepositoryCommandOptions;

const REPOSITORY_IDENTITY_NOT_UTF8: &str = "repository identity is not UTF-8";

fn identity(common_directory: &Path) -> Result<&str> {
    common_directory
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_IDENTITY_NOT_UTF8.to_owned() })
}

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
