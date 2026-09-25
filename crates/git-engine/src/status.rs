use crate::index_lock_retry::{retry_index_lock, IndexAttempt, IndexLockWait, SystemIndexLockWait};
use git2::{Repository, Status, StatusOptions};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use std::path::Path;

use crate::repository::{git_err, open_repository};

const STATUSES_OPERATION: &str = "statuses";
const STATUS_INDEX_OPERATION: &str = "status_index";
const STATUS_BLOB_OPERATION: &str = "status_blob";
const STATUS_WORKDIR_REQUIRED: &str = "repository must have a working directory";
const STATUS_FILE_OPERATION: &str = "status_file";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub status: RepositoryStatus,
    pub identities: Vec<StatusIdentity>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusIdentity {
    pub path: String,
    pub index_oid: Option<String>,
    pub index_mode: Option<u32>,
    pub workdir_oid: Option<String>,
}

pub fn get_status_snapshot(repo_path: &str) -> Result<StatusSnapshot, Error> {
    let status = get_repository_status(repo_path)?;
    let repo = open_repository(repo_path)?;
    let index = repo.index().map_err(|error| git_err(STATUS_INDEX_OPERATION, error))?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: STATUS_WORKDIR_REQUIRED.to_owned() })?;
    let mut identities = Vec::with_capacity(status.entries.len());
    for entry in &status.entries {
        let path = Path::new(&entry.path);
        let indexed = index.get_path(path, 0);
        let workdir_path = workdir.join(path);
        let workdir_oid = match std::fs::symlink_metadata(&workdir_path) {
            Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => Some(
                repo.blob_path(&workdir_path)
                    .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?
                    .to_string(),
            ),
            Ok(_) => None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(Error::Repo {
                    operation: STATUS_FILE_OPERATION,
                    path: Some(workdir_path),
                    detail: error.to_string(),
                });
            }
        };
        identities.push(StatusIdentity {
            path: entry.path.clone(),
            index_oid: indexed.as_ref().map(|item| item.id.to_string()),
            index_mode: indexed.as_ref().map(|item| item.mode),
            workdir_oid,
        });
    }
    Ok(StatusSnapshot { status, identities })
}

pub fn get_repository_status(repo_path: &str) -> Result<RepositoryStatus, Error> {
    get_repository_status_with_retry(repo_path, &mut SystemIndexLockWait, || Ok(()))
}

pub fn worktree_has_local_changes(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let checkpoint = || Ok(());
    retry_index_lock(repo_path, &mut SystemIndexLockWait, &checkpoint, || {
        let mut options = StatusOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(false);
        let statuses = match repo.statuses(Some(&mut options)) {
            Ok(statuses) => statuses,
            Err(error) if error.code() == git2::ErrorCode::Locked => {
                return Ok(IndexAttempt::Locked)
            }
            Err(error) => return Err(git_err(STATUSES_OPERATION, error)),
        };
        Ok(IndexAttempt::Complete(statuses.iter().any(|entry| entry.status() != Status::CURRENT)))
    })
}
pub fn get_repository_status_with_retry(
    repo_path: &str,
    policy: &mut impl IndexLockWait,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    let repo = open_repository(repo_path)?;
    retry_index_lock(repo_path, policy, &checkpoint, || {
        let (head, head_sha, detached) = head_info(&repo)?;

        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .renames_head_to_index(true)
            .renames_index_to_workdir(true);

        let statuses = match repo.statuses(Some(&mut options)) {
            Ok(statuses) => statuses,
            Err(error) if error.code() == git2::ErrorCode::Locked => {
                return Ok(IndexAttempt::Locked)
            }
            Err(error) => return Err(git_err(STATUSES_OPERATION, error)),
        };

        let mut entries = Vec::with_capacity(statuses.len());
        for entry in statuses.iter() {
            let status = entry.status();
            if status == Status::CURRENT {
                continue;
            }

            let path = entry.path().map_err(|err| git_err("status_path", err))?.to_string();

            let orig_path = rename_source(&entry, &path);

            entries.push(StatusEntry {
                path,
                orig_path,
                index_status: index_status(status),
                worktree_status: worktree_status(status),
            });
        }

        Ok(IndexAttempt::Complete(RepositoryStatus { head, head_sha, detached, entries }))
    })
}

fn rename_source(entry: &git2::StatusEntry, current_path: &str) -> Option<String> {
    let from_index: Option<std::path::PathBuf> =
        entry.head_to_index().and_then(|delta| delta.old_file().path().map(|p| p.to_path_buf()));
    let from_workdir: Option<std::path::PathBuf> =
        entry.index_to_workdir().and_then(|delta| delta.old_file().path().map(|p| p.to_path_buf()));

    from_index
        .or(from_workdir)
        .map(|p| p.to_string_lossy().to_string())
        .filter(|old| old != current_path)
}

fn head_info(repo: &Repository) -> Result<(Option<String>, Option<String>, bool), Error> {
    match repo.head() {
        Ok(reference) => {
            let detached = repo.head_detached().map_err(|err| git_err("head_detached", err))?;
            let head_sha = reference.target().map(|oid| oid.to_string());
            let head = if detached {
                None
            } else {
                Some(
                    reference
                        .shorthand()
                        .map_err(|err| git_err("head_shorthand", err))?
                        .to_string(),
                )
            };
            Ok((head, head_sha, detached))
        }
        Err(err)
            if err.code() == git2::ErrorCode::UnbornBranch
                || err.code() == git2::ErrorCode::NotFound =>
        {
            Ok((None, None, false))
        }
        Err(err) => Err(git_err("head", err)),
    }
}

fn index_status(status: Status) -> WorkingTreeStatus {
    if status.contains(Status::CONFLICTED) {
        WorkingTreeStatus::Conflicted
    } else if status.contains(Status::INDEX_NEW) {
        WorkingTreeStatus::Added
    } else if status.contains(Status::INDEX_MODIFIED) {
        WorkingTreeStatus::Modified
    } else if status.contains(Status::INDEX_DELETED) {
        WorkingTreeStatus::Deleted
    } else if status.contains(Status::INDEX_RENAMED) {
        WorkingTreeStatus::Renamed
    } else if status.contains(Status::INDEX_TYPECHANGE) {
        WorkingTreeStatus::Modified
    } else {
        WorkingTreeStatus::Unmodified
    }
}

fn worktree_status(status: Status) -> WorkingTreeStatus {
    if status.contains(Status::CONFLICTED) {
        WorkingTreeStatus::Conflicted
    } else if status.contains(Status::WT_NEW) {
        WorkingTreeStatus::Untracked
    } else if status.contains(Status::WT_MODIFIED) {
        WorkingTreeStatus::Modified
    } else if status.contains(Status::WT_DELETED) {
        WorkingTreeStatus::Deleted
    } else if status.contains(Status::WT_RENAMED) {
        WorkingTreeStatus::Renamed
    } else if status.contains(Status::WT_TYPECHANGE) {
        WorkingTreeStatus::Modified
    } else if status.contains(Status::IGNORED) {
        WorkingTreeStatus::Ignored
    } else {
        WorkingTreeStatus::Unmodified
    }
}
