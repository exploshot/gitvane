use std::path::{Path, PathBuf};

use git2::Repository;
use shared_errors::Error;

pub(crate) fn open_repository(repo_path: &str) -> Result<Repository, Error> {
    Repository::open(Path::new(repo_path)).map_err(|err| Error::Repo {
        operation: "open",
        path: Some(PathBuf::from(repo_path)),
        detail: err.message().to_string(),
    })
}

pub(crate) fn git_err(operation: &'static str, err: git2::Error) -> Error {
    Error::Git { operation, detail: err.message().to_string() }
}
