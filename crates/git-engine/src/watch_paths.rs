use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use shared_errors::Error;

use crate::repository::{git_err, open_repository};

const MAX_DIRECTORIES: usize = 2048;
const MAX_ENTRIES: usize = 100_000;
const OPERATION: &str = "repository_watch_paths";

pub fn repository_watch_paths(repo_path: &str) -> Result<Vec<PathBuf>, Error> {
    let common = crate::repository_identity(repo_path)?;
    let mut directories = BTreeSet::new();
    insert(&mut directories, common.clone())?;
    let mut entries = 0;
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable {
            continue;
        }
        let repo = open_repository(&worktree.path)?;
        let root = Path::new(&worktree.path).canonicalize().map_err(io_error)?;
        insert(&mut directories, repo.path().canonicalize().map_err(io_error)?)?;
        let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        for entry in index.iter() {
            entries += 1;
            check_entries(entries)?;
            let path = std::str::from_utf8(&entry.path)
                .map_err(|_| invalid("tracked path is not valid UTF-8"))?;
            let mut parent = Path::new(path).parent();
            while let Some(relative) = parent {
                let full = root.join(relative);
                match full.symlink_metadata() {
                    Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                        let canonical = full.canonicalize().map_err(io_error)?;
                        if canonical.starts_with(&root) {
                            insert(&mut directories, canonical)?;
                        }
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_error(error)),
                }
                parent = relative.parent();
            }
        }
        let mut pending = vec![root.clone()];
        while let Some(directory) = pending.pop() {
            insert(&mut directories, directory.clone())?;
            for entry in std::fs::read_dir(&directory).map_err(io_error)? {
                entries += 1;
                check_entries(entries)?;
                let entry = entry.map_err(io_error)?;
                let file_type = entry.file_type().map_err(io_error)?;
                if !file_type.is_dir() || file_type.is_symlink() || entry.file_name() == ".git" {
                    continue;
                }
                let path = entry.path();
                let relative = path
                    .strip_prefix(&root)
                    .map_err(|_| invalid("watch directory escaped its worktree"))?;
                if !repo
                    .status_should_ignore(relative)
                    .map_err(|error| git_err(OPERATION, error))?
                {
                    pending.push(path);
                }
            }
        }
    }
    for name in ["refs", "worktrees"] {
        let path = common.join(name);
        match path.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                let mut pending = vec![path];
                while let Some(directory) = pending.pop() {
                    insert(&mut directories, directory.clone())?;
                    for entry in std::fs::read_dir(directory).map_err(io_error)? {
                        entries += 1;
                        check_entries(entries)?;
                        let entry = entry.map_err(io_error)?;
                        let kind = entry.file_type().map_err(io_error)?;
                        if kind.is_dir() && !kind.is_symlink() {
                            pending.push(entry.path());
                        }
                    }
                }
            }
            Ok(_) => return Err(invalid("Git watch directory must not be a symlink")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(directories.into_iter().collect())
}

// NGG-302: canonical rebase recovery/sequencer roots for every registered
// main and non-prunable linked worktree, for the remote watcher's content_roots.
pub fn repository_recovery_watch_roots(repo_path: &str) -> Result<Vec<PathBuf>, Error> {
    let mut roots = BTreeSet::new();
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable {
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

fn insert(paths: &mut BTreeSet<PathBuf>, path: PathBuf) -> Result<(), Error> {
    paths.insert(path);
    if paths.len() > MAX_DIRECTORIES {
        return Err(invalid(
            "repository exceeds the native watcher directory budget; token polling remains available",
        ));
    }
    Ok(())
}
fn check_entries(count: usize) -> Result<(), Error> {
    if count > MAX_ENTRIES {
        return Err(invalid(
            "repository exceeds the native watcher scan budget; token polling remains available",
        ));
    }
    Ok(())
}
fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}
fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
