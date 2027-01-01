use std::path::{Component, Path, PathBuf};

use git2::Repository;
use shared_errors::Error;

use crate::repository::{git_err, index_path, open_repository};

const OPERATION: &str = "repository_path";
const NO_WORKING_TREE: &str = "this repository has no working tree";
const NO_HOOKS_DIRECTORY: &str = "core.hooksPath is empty, so there is no hooks directory";
const NAME_NOT_INSIDE: &str = "git path name must be a relative path without '.' or '..'";
const INDEX_NAME: &str = "index";
const HOOKS_NAME: &str = "hooks";
const SHARED_ENTRIES: [&str; 13] = [
    "branches",
    "config",
    "info",
    "logs",
    "lost-found",
    "objects",
    "packed-refs",
    "refs",
    "remotes",
    "rr-cache",
    "shallow",
    "svn",
    "worktrees",
];
const PER_WORKTREE_ENTRIES: [&str; 8] = [
    "info/sparse-checkout",
    "logs/HEAD",
    "logs/refs/bisect",
    "logs/refs/rewritten",
    "logs/refs/worktree",
    "refs/bisect",
    "refs/rewritten",
    "refs/worktree",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryPathQuery {
    Toplevel,
    CommonDirectory,
    GitPath(String),
}

pub fn repository_path_of(repo_path: &str, query: &RepositoryPathQuery) -> Result<PathBuf, Error> {
    let repository = open_repository(repo_path)?;
    match query {
        RepositoryPathQuery::Toplevel => match repository.workdir() {
            Some(workdir) => canonical(workdir),
            None => Err(Error::Validation { reason: NO_WORKING_TREE.to_owned() }),
        },
        RepositoryPathQuery::CommonDirectory => canonical(repository.commondir()),
        RepositoryPathQuery::GitPath(name) => git_path(&repository, name),
    }
}

fn canonical(path: &Path) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })
}

fn git_path(repository: &Repository, name: &str) -> Result<PathBuf, Error> {
    let relative = Path::new(name);
    let inside =
        !name.is_empty() && relative.components().all(|part| matches!(part, Component::Normal(_)));
    if !inside {
        return Err(Error::Validation { reason: NAME_NOT_INSIDE.to_owned() });
    }
    if relative == Path::new(INDEX_NAME) {
        crate::own_head::require_own(repository)?;
        return Ok(index_path(repository));
    }
    if let Ok(hook) = relative.strip_prefix(HOOKS_NAME) {
        let config = repository.config().map_err(|error| git_err(OPERATION, error))?;
        return match crate::programs::hooks::hooks_directory(repository, &config)? {
            Some(directory) => Ok(directory.components().chain(hook.components()).collect()),
            None => Err(Error::Validation { reason: NO_HOOKS_DIRECTORY.to_owned() }),
        };
    }
    let shared = SHARED_ENTRIES.iter().any(|entry| relative.starts_with(entry))
        && !PER_WORKTREE_ENTRIES.iter().any(|entry| relative.starts_with(entry));
    if !shared {
        crate::own_head::require_own(repository)?;
    }
    let directory = if shared { repository.commondir() } else { repository.path() };
    Ok(canonical(directory)?.join(relative))
}
