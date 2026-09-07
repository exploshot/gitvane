use std::path::PathBuf;

use shared_errors::Error;

use crate::{repository::open_repository, validation::canonical_existing_repo_path};

pub fn resolve_workdir_file(repo_path: &str, path: &str) -> Result<PathBuf, Error> {
    let repo = open_repository(repo_path)?;
    canonical_existing_repo_path(&repo, path)
}
