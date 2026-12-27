use std::path::Path;

use shared_errors::Result;
use shared_types::RepositoryCommandOptions;

use crate::repository_settings::identity;

pub fn read(store: &store::SqlStore, common_directory: &Path) -> Result<RepositoryCommandOptions> {
    let identity = identity(common_directory)?;
    let mut options = store::get_repository_command_options(store, identity)?;
    let fetch = crate::repository_settings::read(store, common_directory)?.git.fetch;
    if let Some(prune) = fetch.prune {
        options.fetch_prune = prune;
    }
    if let Some(tags) = fetch.tags {
        options.fetch_tags = tags;
    }
    Ok(options)
}

pub fn set(
    store: &store::SqlStore,
    common_directory: &Path,
    options: RepositoryCommandOptions,
) -> Result<RepositoryCommandOptions> {
    store::put_repository_command_options(store, identity(common_directory)?, options)
}
