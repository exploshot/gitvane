use std::path::PathBuf;

use shared_errors::Error;

use crate::{
    repository::open_repository,
    validation::{canonical_existing_repo_path, reject_executable_file},
};

pub fn resolve_workdir_file(repo_path: &str, path: &str) -> Result<PathBuf, Error> {
    let repo = open_repository(repo_path)?;
    canonical_existing_repo_path(&repo, path)
}

pub fn resolve_workdir_file_for_open(repo_path: &str, path: &str) -> Result<PathBuf, Error> {
    let target = resolve_workdir_file(repo_path, path)?;
    reject_executable_file(path, &target)?;
    Ok(target)
}
