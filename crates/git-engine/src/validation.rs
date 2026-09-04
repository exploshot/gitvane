use std::path::{Component, Path, PathBuf};

use git2::{Oid, Repository};
use shared_errors::Error;

pub(crate) fn validated_path(path: &str) -> Result<PathBuf, Error> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(Error::Validation {
            reason: "path must not be empty or contain NUL".to_string(),
        });
    }
    if path.chars().any(char::is_control) {
        return Err(Error::Validation {
            reason: "path must not contain control characters".to_string(),
        });
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return Err(Error::Validation {
            reason: format!("path '{path}' must be relative to the repository root"),
        });
    }
    for component in candidate.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(Error::Validation {
                reason: format!("path '{path}' contains a disallowed path component"),
            });
        }
    }
    Ok(candidate.to_path_buf())
}

pub(crate) fn validated_repo_path(repo: &Repository, path: &str) -> Result<PathBuf, Error> {
    let relative_path = validated_path(path)?;
    let root = canonical_repository_workdir(repo)?;
    let target = root.join(relative_path);
    let existing_ancestor = nearest_existing_ancestor(&target)?;
    let canonical_ancestor = existing_ancestor.canonicalize().map_err(|err| Error::Validation {
        reason: format!("path '{path}' ancestor cannot be canonicalized: {err}"),
    })?;
    if !canonical_ancestor.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("path '{path}' resolves outside the repository root"),
        });
    }
    Ok(target)
}

pub(crate) fn canonical_existing_repo_path(
    repo: &Repository,
    path: &str,
) -> Result<PathBuf, Error> {
    let target = validated_repo_path(repo, path)?;
    let canonical_target = target.canonicalize().map_err(|err| Error::Validation {
        reason: format!("path '{path}' cannot be canonicalized: {err}"),
    })?;
    let root = canonical_repository_workdir(repo)?;
    if !canonical_target.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("path '{path}' resolves outside the repository root"),
        });
    }
    Ok(canonical_target)
}

pub(crate) fn canonical_input_path(path: &str) -> Result<PathBuf, Error> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(Error::Validation {
            reason: "repository path must not be empty or contain NUL".to_string(),
        });
    }
    Path::new(path).canonicalize().map_err(|err| Error::Validation {
        reason: format!("repository path '{path}' cannot be canonicalized: {err}"),
    })
}

pub(crate) fn validated_oid(value: &str) -> Result<Oid, Error> {
    if value.is_empty() || value.as_bytes().contains(&0) {
        return Err(Error::Validation {
            reason: "commit OID must not be empty or contain NUL".to_string(),
        });
    }
    Oid::from_str(value).map_err(|err| Error::Validation {
        reason: format!("commit OID '{value}' is malformed: {err}"),
    })
}

pub(crate) fn nearest_existing_ancestor(path: &Path) -> Result<PathBuf, Error> {
    let mut candidate = path.to_path_buf();
    loop {
        if candidate.exists() {
            return Ok(candidate);
        }
        let parent = candidate.parent().ok_or_else(|| Error::Validation {
            reason: "path has no existing repository ancestor".to_string(),
        })?;
        candidate = parent.to_path_buf();
    }
}

fn canonical_repository_workdir(repo: &Repository) -> Result<PathBuf, Error> {
    let workdir = repo.workdir().ok_or_else(|| Error::Validation {
        reason: "repository has no working directory".to_string(),
    })?;
    workdir.canonicalize().map_err(|err| Error::Validation {
        reason: format!("repository root cannot be canonicalized: {err}"),
    })
}
