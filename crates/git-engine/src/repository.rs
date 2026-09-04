use git2::Repository;
use shared_errors::Error;

use crate::validation::canonical_input_path;

pub(crate) fn open_repository(repo_path: &str) -> Result<Repository, Error> {
    let path = canonical_input_path(repo_path)?;
    let repository = Repository::open(&path).map_err(|err| Error::Repo {
        operation: "open",
        path: Some(path.clone()),
        detail: err.message().to_string(),
    })?;
    if let Some(workdir) = repository.workdir() {
        let workdir = workdir.canonicalize().map_err(|err| Error::Validation {
            reason: format!("repository root cannot be canonicalized: {err}"),
        })?;
        if workdir != path {
            return Err(Error::Validation {
                reason: "repository path must identify its working directory".to_string(),
            });
        }
    }
    Ok(repository)
}

pub(crate) fn git_err(operation: &'static str, err: git2::Error) -> Error {
    Error::Git { operation, detail: err.message().to_string() }
}
