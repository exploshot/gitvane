use crate::index_lock_retry::{retry_index_lock, IndexAttempt, IndexLockWait, SystemIndexLockWait};
use git2::{ErrorCode, ObjectType, Oid, Repository, Status, StatusOptions};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use std::collections::BTreeSet;

use crate::repository::{git_err, open_repository};

const STATUSES_OPERATION: &str = "statuses";
const STATUS_INDEX_OPERATION: &str = "status_index";
const STATUS_BLOB_OPERATION: &str = "status_blob";
const STATUS_FILE_OPERATION: &str = "status_file";
const INDEX_STAGE_NORMAL: i32 = 0;
const INDEX_LOCK_FILE: &str = "index.lock";
const STATUS_CONFIG_OPERATION: &str = "status_config";
const SHOW_UNTRACKED_FILES_KEY: &str = "status.showUntrackedFiles";
const SHOW_UNTRACKED_FILES_NO: &str = "no";
const SHOW_UNTRACKED_FILES_NORMAL: &str = "normal";
const SHOW_UNTRACKED_FILES_ALL: &str = "all";

enum UntrackedFilesMode {
    No,
    Normal,
    All,
}

fn untracked_files_mode(repo: &Repository) -> Result<UntrackedFilesMode, Error> {
    let config = repo.config().map_err(|error| git_err(STATUS_CONFIG_OPERATION, error))?;
    let value = match config.get_string(SHOW_UNTRACKED_FILES_KEY) {
        Ok(value) => value,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(UntrackedFilesMode::Normal);
        }
        Err(error) => return Err(git_err(STATUS_CONFIG_OPERATION, error)),
    };
    if value.eq_ignore_ascii_case(SHOW_UNTRACKED_FILES_NO) {
        Ok(UntrackedFilesMode::No)
    } else if value.eq_ignore_ascii_case(SHOW_UNTRACKED_FILES_NORMAL) {
        Ok(UntrackedFilesMode::Normal)
    } else if value.eq_ignore_ascii_case(SHOW_UNTRACKED_FILES_ALL) {
        Ok(UntrackedFilesMode::All)
    } else {
        match git2::Config::parse_bool(&value) {
            Ok(true) => Ok(UntrackedFilesMode::Normal),
            Ok(false) => Ok(UntrackedFilesMode::No),
            Err(error) => Err(git_err(STATUS_CONFIG_OPERATION, error)),
        }
    }
}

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

pub fn get_status_snapshot(repo_path: &str, paths: &[String]) -> Result<StatusSnapshot, Error> {
    let status = get_repository_status(repo_path)?;
    let repo = open_repository(repo_path)?;
    let index = repo.index().map_err(|error| git_err(STATUS_INDEX_OPERATION, error))?;
    let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let mut identities = Vec::with_capacity(selected.len());
    for path in selected {
        let relative = crate::validation::validated_path(path)?;
        let indexed = index.get_path(&relative, INDEX_STAGE_NORMAL);
        let workdir_path = crate::validation::validated_index_entry_path(&repo, path)?;
        let workdir_oid = match std::fs::symlink_metadata(&workdir_path) {
            Ok(metadata) if metadata.is_file() => Some(
                Oid::hash_file(ObjectType::Blob, &workdir_path)
                    .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?
                    .to_string(),
            ),
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let target = std::fs::read_link(&workdir_path).map_err(|error| Error::Repo {
                    operation: STATUS_FILE_OPERATION,
                    path: Some(workdir_path.clone()),
                    detail: error.to_string(),
                })?;
                Some(
                    Oid::hash_object(ObjectType::Blob, target.as_os_str().as_encoded_bytes())
                        .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?
                        .to_string(),
                )
            }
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
            path: path.to_owned(),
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
    worktree_has_changes(repo_path, true)
}

pub(crate) fn worktree_ignored_path_count(repo: &Repository) -> Result<usize, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).include_ignored(true).recurse_ignored_dirs(true);
    let statuses =
        repo.statuses(Some(&mut options)).map_err(|error| git_err(STATUSES_OPERATION, error))?;
    Ok(statuses.iter().filter(|entry| entry.status().contains(Status::IGNORED)).count())
}

pub(crate) fn worktree_has_tracked_changes(repo_path: &str) -> Result<bool, Error> {
    worktree_has_changes(repo_path, false)
}

fn worktree_has_changes(repo_path: &str, include_untracked: bool) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let checkpoint = || Ok(());
    retry_index_lock(repo_path, &mut SystemIndexLockWait, &checkpoint, || {
        let mut options = StatusOptions::new();
        options.include_untracked(include_untracked).recurse_untracked_dirs(false);
        let statuses = match repo.statuses(Some(&mut options)) {
            Ok(statuses) => statuses,
            Err(error)
                if error.code() == git2::ErrorCode::Locked
                    && repo.path().join(INDEX_LOCK_FILE).exists() =>
            {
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
        let untracked_mode = untracked_files_mode(&repo)?;

        let mut options = StatusOptions::new();
        options
            .include_untracked(!matches!(untracked_mode, UntrackedFilesMode::No))
            .recurse_untracked_dirs(matches!(untracked_mode, UntrackedFilesMode::All))
            .renames_head_to_index(true)
            .renames_index_to_workdir(true);

        let statuses = match repo.statuses(Some(&mut options)) {
            Ok(statuses) => statuses,
            Err(error)
                if error.code() == git2::ErrorCode::Locked
                    && repo.path().join(INDEX_LOCK_FILE).exists() =>
            {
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

            let path = crate::path_identity::encode(entry.path_bytes());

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
    let from_index = entry.head_to_index().and_then(|delta| delta.old_file().path_bytes());
    let from_workdir = entry.index_to_workdir().and_then(|delta| delta.old_file().path_bytes());

    from_index.or(from_workdir).map(crate::path_identity::encode).filter(|old| old != current_path)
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
