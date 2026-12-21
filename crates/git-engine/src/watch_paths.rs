use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, Index, Repository};
use shared_errors::Error;

use crate::change_token::{COMMON_ENTRIES, WORKTREE_ENTRIES};
use crate::repository::{git_err, open_repository};

const LOCK_SUFFIX: &str = ".lock";
const INDEX_LOCK_FILE_NAME: &str = "index.lock";
const WORKTREE_METADATA_DIRECTORY: &str = "worktrees";
const STATUS_REFRESH_FILE_NAME: &str = "gitvane-status-refresh";
const LEASE_FILE_PREFIX: &str = "gitvane-lease";
const LEASE_TEMP_PREFIX: &str = ".gitvane-lease-";
const BULK_GIT_STORES: [&str; 5] = ["objects", "logs", "lfs", "modules", "rr-cache"];
const INDEX_PATH_SEPARATOR: u8 = b'/';
const OPERATION: &str = "repository_watch_paths";

pub fn repository_watch_paths(repo_path: &str) -> Result<Vec<PathBuf>, Error> {
    let mut roots = BTreeSet::new();
    roots.insert(crate::repository_identity(repo_path)?);
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            continue;
        }
        roots.insert(Path::new(&worktree.path).canonicalize().map_err(io_error)?);
    }
    Ok(roots.into_iter().collect())
}

struct WatchedWorktree {
    root: PathBuf,
    repository: Repository,
}

impl WatchedWorktree {
    fn affects_repository(&self, path: &Path) -> Result<bool, Error> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| invalid("watch event escaped its worktree"))?;
        match self.is_unignored_or_indexed(relative) {
            Err(Error::Git { .. }) => Ok(true),
            outcome => outcome,
        }
    }

    fn is_unignored_or_indexed(&self, relative: &Path) -> Result<bool, Error> {
        if relative.as_os_str().is_empty()
            || !self
                .repository
                .status_should_ignore(relative)
                .map_err(|error| git_err(OPERATION, error))?
        {
            return Ok(true);
        }
        let mut index = self.repository.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(false).map_err(|error| git_err(OPERATION, error))?;
        indexes_at_or_under(&index, relative)
    }
}

fn indexes_at_or_under(index: &Index, relative: &Path) -> Result<bool, Error> {
    let prefix = relative.as_os_str().as_encoded_bytes();
    let start = match index.find_prefix(prefix) {
        Ok(position) => position,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    Ok((start..index.len())
        .map_while(|position| index.get(position))
        .take_while(|entry| entry.path.starts_with(prefix))
        .any(|entry| matches!(entry.path.get(prefix.len()), None | Some(&INDEX_PATH_SEPARATOR))))
}

pub struct RepositoryWatchRelevance {
    git_dirs: Vec<PathBuf>,
    worktrees: Vec<WatchedWorktree>,
    unknown_metadata_relevant: bool,
}

impl RepositoryWatchRelevance {
    pub fn with_unknown_metadata_relevant(mut self) -> Self {
        self.unknown_metadata_relevant = true;
        self
    }

    pub fn affects_repository(&self, paths: &[PathBuf]) -> Result<bool, Error> {
        if paths.is_empty() {
            return Ok(true);
        }
        for path in paths {
            if self.path_affects_repository(path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn path_affects_repository(&self, path: &Path) -> Result<bool, Error> {
        let git_dir = self
            .git_dirs
            .iter()
            .filter(|directory| path.starts_with(directory))
            .max_by_key(|directory| directory.components().count());
        let worktree = self
            .worktrees
            .iter()
            .filter(|worktree| path.starts_with(&worktree.root))
            .max_by_key(|worktree| worktree.root.components().count());
        match (git_dir, worktree) {
            (Some(directory), Some(worktree))
                if worktree.root.components().count() > directory.components().count() =>
            {
                worktree.affects_repository(path)
            }
            (Some(directory), _) => path
                .strip_prefix(directory)
                .map(|relative| {
                    !is_read_artifact(relative)
                        && (is_git_state_path(relative)
                            || (self.unknown_metadata_relevant && !is_bulk_git_store(relative)))
                })
                .map_err(|_| invalid("watch event escaped its git directory")),
            (None, Some(worktree)) => worktree.affects_repository(path),
            (None, None) => Ok(true),
        }
    }
}

fn is_read_artifact(relative: &Path) -> bool {
    let metadata = if relative.starts_with(WORKTREE_METADATA_DIRECTORY) {
        let mut components = relative.components();
        if components.nth(1).is_none() {
            return false;
        }
        components.as_path()
    } else {
        relative
    };
    metadata.to_str().is_some_and(|name| {
        name == INDEX_LOCK_FILE_NAME
            || name == STATUS_REFRESH_FILE_NAME
            || name.starts_with(LEASE_FILE_PREFIX)
            || name.starts_with(LEASE_TEMP_PREFIX)
    })
}

fn is_bulk_git_store(relative: &Path) -> bool {
    BULK_GIT_STORES.iter().any(|store| relative.starts_with(store) && relative != Path::new(store))
}

fn is_git_state_path(relative: &Path) -> bool {
    relative.file_name() != Some(std::ffi::OsStr::new(INDEX_LOCK_FILE_NAME))
        && (relative.as_os_str().is_empty()
            || WORKTREE_ENTRIES.iter().chain(COMMON_ENTRIES.iter()).any(|entry| {
                relative.starts_with(entry)
                    || relative == Path::new(&format!("{entry}{LOCK_SUFFIX}"))
            }))
}

// NGG-954: a write to a gitignored file or a non-state git-dir file (e.g.
// the gate's streamed gate.raw.log) must not invalidate the repository.
pub fn repository_watch_relevance(repo_path: &str) -> Result<RepositoryWatchRelevance, Error> {
    let mut git_dirs = vec![crate::repository_identity(repo_path)?];
    let mut worktrees = Vec::new();
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            continue;
        }
        let repository = open_repository(&worktree.path)?;
        let root = Path::new(&worktree.path).canonicalize().map_err(io_error)?;
        git_dirs.push(repository.path().canonicalize().map_err(io_error)?);
        worktrees.push(WatchedWorktree { root, repository });
    }
    Ok(RepositoryWatchRelevance { git_dirs, worktrees, unknown_metadata_relevant: false })
}

// NGG-302: canonical rebase recovery/sequencer roots for every registered
// main and non-prunable linked worktree, for the remote watcher's content_roots.
pub fn repository_recovery_watch_roots(repo_path: &str) -> Result<Vec<PathBuf>, Error> {
    let mut roots = BTreeSet::new();
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            continue;
        }
        let repo = open_repository(&worktree.path)?;
        let (recovery, sequencer) = crate::rebase::rebase_recovery_metadata_roots(&repo)?;
        roots.insert(recovery);
        roots.insert(sequencer);
    }
    Ok(roots.into_iter().collect())
}

// NGG-302: canonical recovery ref root under the common dir, for watchers.
pub fn repository_recovery_ref_watch_root(repo_path: &str) -> Result<PathBuf, Error> {
    let common = crate::repository_identity(repo_path)?;
    Ok(common.join(crate::rebase::RECOVERY_REF_PREFIX))
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}
fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
