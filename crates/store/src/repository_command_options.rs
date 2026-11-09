use shared_errors::Result;
use shared_types::RepositoryCommandOptions;

use crate::SqlStore;
use crate::engine::{REPOSITORY_COMMAND_OPTIONS, RecordKey};

pub fn get_repository_command_options(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<RepositoryCommandOptions> {
    let key = RecordKey::new().text(repository_identity);
    match store.durable().get(&REPOSITORY_COMMAND_OPTIONS, &key)? {
        Some(record) => Ok(record.value),
        None => Ok(RepositoryCommandOptions::default()),
    }
}

pub fn put_repository_command_options(
    store: &SqlStore,
    repository_identity: &str,
    options_value: RepositoryCommandOptions,
) -> Result<RepositoryCommandOptions> {
    let key = RecordKey::new().text(repository_identity);
    store.durable().put(&REPOSITORY_COMMAND_OPTIONS, &key, &options_value)?;
    Ok(options_value)
}
