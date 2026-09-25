use crate::validation::canonical_input_path;
use git2::{ErrorCode, Repository};
use shared_errors::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const DISCOVER_OPERATION: &str = "discover";
const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const GIT_CEILING_DIRECTORIES_ENV: &str = "GIT_CEILING_DIRECTORIES";
const GIT_DISCOVERY_ACROSS_FILESYSTEM_ENV: &str = "GIT_DISCOVERY_ACROSS_FILESYSTEM";
const ENABLED_ENV_VALUES: [&str; 4] = ["1", "true", "yes", "on"];

pub fn discover_repository_root(
    start: &Path,
    honor_repository_environment: bool,
) -> Result<PathBuf, Error> {
    let repository =
        discover_repository(start, honor_repository_environment).map_err(|error| Error::Repo {
            operation: DISCOVER_OPERATION,
            path: Some(start.to_path_buf()),
            detail: error.message().to_string(),
        })?;
    let root = match repository.workdir() {
        Some(workdir) => workdir,
        None => repository.path(),
    };
    root.canonicalize().map_err(|error| Error::Repo {
        operation: DISCOVER_OPERATION,
        path: Some(root.to_path_buf()),
        detail: error.to_string(),
    })
}

fn discover_repository(
    start: &Path,
    honor_repository_environment: bool,
) -> Result<Repository, git2::Error> {
    if honor_repository_environment && std::env::var_os(GIT_DIR_ENV).is_some() {
        let repository = Repository::open_from_env()?;
        if std::env::var_os(GIT_WORK_TREE_ENV).is_none() && !repository.is_bare() {
            repository.set_workdir(start, false)?;
        }
        return Ok(repository);
    }
    let ceilings = match std::env::var_os(GIT_CEILING_DIRECTORIES_ENV) {
        Some(paths) => std::env::split_paths(&paths).collect::<Vec<_>>(),
        None => Vec::new(),
    };
    let ceilings = ceilings.iter().map(PathBuf::as_os_str).collect::<Vec<&OsStr>>();
    let flags = if std::env::var(GIT_DISCOVERY_ACROSS_FILESYSTEM_ENV)
        .ok()
        .is_some_and(|value| across_filesystem_enabled(&value))
    {
        git2::RepositoryOpenFlags::CROSS_FS
    } else {
        git2::RepositoryOpenFlags::empty()
    };
    Repository::open_ext(start, flags, ceilings)
}

fn across_filesystem_enabled(value: &str) -> bool {
    ENABLED_ENV_VALUES.iter().any(|enabled| value.eq_ignore_ascii_case(enabled))
}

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

pub(crate) fn observed_ref_target(
    repository: &Repository,
    name: &str,
    operation: &'static str,
) -> Result<Option<String>, Error> {
    match repository.find_reference(name) {
        Ok(reference) => Ok(reference.target().map(|oid| oid.to_string())),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(operation, error)),
    }
}

#[cfg(test)]
#[path = "../tests/unit/repository.rs"]
mod tests;

pub fn repository_identity(repo_path: &str) -> Result<std::path::PathBuf, Error> {
    const OPERATION: &str = "repository_identity";
    let repository = open_repository(repo_path)?;
    let directory = repository.path().canonicalize().map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(repository.path().to_path_buf()),
        detail: error.to_string(),
    })?;
    if !repository.is_worktree() {
        return Ok(directory);
    }
    let common =
        std::fs::read_to_string(directory.join("commondir")).map_err(|error| Error::Repo {
            operation: OPERATION,
            path: Some(directory.clone()),
            detail: error.to_string(),
        })?;
    let common = common.trim_end_matches(['\r', '\n']);
    if common.is_empty() {
        return Err(Error::Validation { reason: "worktree common directory is empty".to_string() });
    }
    let common = directory.join(common).canonicalize().map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(directory),
        detail: error.to_string(),
    })?;
    Repository::open(&common).map_err(|error| git_err(OPERATION, error))?;
    Ok(common)
}
