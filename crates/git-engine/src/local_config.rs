use git2::{Config, ErrorCode};
use shared_errors::Error;

use crate::git_environment::{LOCAL_CONFIG_FILE, config_values};
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "local_config";

fn local_config(repo_path: &str) -> Result<Config, Error> {
    let repository = open_repository(repo_path)?;
    Config::open(&repository.commondir().join(LOCAL_CONFIG_FILE))
        .map_err(|error| git_err(OPERATION, error))
}

pub fn local_config_value(repo_path: &str, key: &str) -> Result<Option<String>, Error> {
    Ok(config_values(&local_config(repo_path)?, key)?.pop())
}

pub fn set_local_config_value(repo_path: &str, key: &str, value: &str) -> Result<(), Error> {
    local_config(repo_path)?.set_str(key, value).map_err(|error| git_err(OPERATION, error))
}

pub fn unset_local_config_value(repo_path: &str, key: &str) -> Result<bool, Error> {
    match local_config(repo_path)?.remove(key) {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}
