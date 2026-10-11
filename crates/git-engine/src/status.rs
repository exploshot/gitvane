use crate::index_lock_retry::{IndexAttempt, IndexLockWait, SystemIndexLockWait, retry_index_lock};
use git2::{ErrorCode, ObjectType, Oid, Repository, RepositoryState, Status, StatusOptions};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{MergeState, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use sha1::{Digest, Sha1};

use crate::repository::{git_err, open_repository, with_read_repository};

const STATUSES_OPERATION: &str = "statuses";
const STATUS_INDEX_OPERATION: &str = "status_index";
const STATUS_BLOB_OPERATION: &str = "status_blob";
const STATUS_FILE_OPERATION: &str = "status_file";
const INDEX_STAGE_NORMAL: i32 = 0;
const INDEX_LOCK_FILE: &str = "index.lock";
const MERGE_HEAD_REF: &str = "MERGE_HEAD";
const MERGE_HEAD_OID_HEX_BYTES: u64 = 40;
const MERGE_HEAD_LINE_FEED_BYTES: u64 = 1;
const MAX_MERGE_HEAD_BYTES: u64 = MERGE_HEAD_OID_HEX_BYTES + MERGE_HEAD_LINE_FEED_BYTES;
const STATUS_CONFIG_OPERATION: &str = "status_config";
const SHOW_UNTRACKED_FILES_KEY: &str = "status.showUntrackedFiles";
const SHOW_UNTRACKED_FILES_NO: &str = "no";
const SHOW_UNTRACKED_FILES_NORMAL: &str = "normal";
const SHOW_UNTRACKED_FILES_ALL: &str = "all";
pub const MAX_STATUS_SNAPSHOT_PATHS: usize = 32;
pub const MAX_STATUS_SNAPSHOT_HASH_BYTES: u64 = 16 * 1024 * 1024;
const STATUS_HASH_CHUNK_BYTES: usize = 64 * 1024;
const STATUS_SNAPSHOT_PATH_LIMIT: &str = "status snapshot requests exceed the path limit";
const STATUS_SNAPSHOT_HASH_LIMIT: &str = "status snapshot requests exceed the hash byte limit";
const STATUS_SNAPSHOT_FILE_CHANGED: &str = "working file changed while hashing its status";
const IGNORED_STATUS_PATH_EMPTY: &str = "ignored status path is empty";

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
    get_status_snapshot_with_checkpoint(repo_path, paths, &|| Ok(()))
}

pub fn get_status_snapshot_with_checkpoint(
    repo_path: &str,
    paths: &[String],
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<StatusSnapshot, Error> {
    checkpoint()?;
    if paths.len() > MAX_STATUS_SNAPSHOT_PATHS {
        return Err(Error::Validation { reason: STATUS_SNAPSHOT_PATH_LIMIT.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let mut planned_bytes = 0_u64;
    for path in &selected {
        checkpoint()?;
        let workdir_path = crate::validation::validated_index_entry_path(&repo, path)?;
        match std::fs::symlink_metadata(&workdir_path) {
            Ok(metadata) if metadata.is_file() => {
                reserve_hash_bytes(&mut planned_bytes, metadata.len())?;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Repo {
                    operation: STATUS_FILE_OPERATION,
                    path: Some(workdir_path),
                    detail: error.to_string(),
                });
            }
        }
    }
    let status = get_repository_status_with_retry(repo_path, &mut SystemIndexLockWait, checkpoint)?;
    checkpoint()?;
    let index = repo.index().map_err(|error| git_err(STATUS_INDEX_OPERATION, error))?;
    let mut identities = Vec::with_capacity(selected.len());
    let mut hashed_bytes = 0_u64;
    for path in selected {
        checkpoint()?;
        let relative = crate::validation::validated_path(path)?;
        let indexed = index.get_path(&relative, INDEX_STAGE_NORMAL);
        let workdir_path = crate::validation::validated_index_entry_path(&repo, path)?;
        let workdir_oid = match std::fs::symlink_metadata(&workdir_path) {
            Ok(metadata) if metadata.is_file() => Some(hash_workdir_file(
                &workdir_path,
                metadata.len(),
                &mut hashed_bytes,
                checkpoint,
            )?),
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let target = std::fs::read_link(&workdir_path).map_err(|error| Error::Repo {
                    operation: STATUS_FILE_OPERATION,
                    path: Some(workdir_path.clone()),
                    detail: error.to_string(),
                })?;
                reserve_hash_bytes(
                    &mut hashed_bytes,
                    target.as_os_str().as_encoded_bytes().len() as u64,
                )?;
                checkpoint()?;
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
    checkpoint()?;
    Ok(StatusSnapshot { status, identities })
}

fn reserve_hash_bytes(used: &mut u64, additional: u64) -> Result<(), Error> {
    *used = used
        .checked_add(additional)
        .filter(|total| *total <= MAX_STATUS_SNAPSHOT_HASH_BYTES)
        .ok_or_else(|| Error::Validation { reason: STATUS_SNAPSHOT_HASH_LIMIT.to_owned() })?;
    Ok(())
}

fn hash_workdir_file(
    path: &Path,
    expected_bytes: u64,
    hashed_bytes: &mut u64,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<String, Error> {
    reserve_hash_bytes(hashed_bytes, expected_bytes)?;
    let mut file = std::fs::File::open(path).map_err(|error| Error::Repo {
        operation: STATUS_FILE_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    let mut hasher = Sha1::new();
    hasher.update(format!("blob {expected_bytes}\0").as_bytes());
    let mut seen_bytes = 0_u64;
    let mut buffer = [0_u8; STATUS_HASH_CHUNK_BYTES];
    loop {
        checkpoint()?;
        let read = file.read(&mut buffer).map_err(|error| Error::Repo {
            operation: STATUS_FILE_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })?;
        if read == 0 {
            break;
        }
        seen_bytes = seen_bytes
            .checked_add(read as u64)
            .ok_or_else(|| Error::Validation { reason: STATUS_SNAPSHOT_HASH_LIMIT.to_owned() })?;
        if seen_bytes > expected_bytes {
            return Err(Error::Validation { reason: STATUS_SNAPSHOT_FILE_CHANGED.to_owned() });
        }
        hasher.update(&buffer[..read]);
    }
    if seen_bytes != expected_bytes {
        return Err(Error::Validation { reason: STATUS_SNAPSHOT_FILE_CHANGED.to_owned() });
    }
    checkpoint()?;
    Oid::from_bytes(&hasher.finalize())
        .map(|oid| oid.to_string())
        .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))
}

pub fn get_repository_status(repo_path: &str) -> Result<RepositoryStatus, Error> {
    get_repository_status_with_retry(repo_path, &mut SystemIndexLockWait, || Ok(()))
}

pub(crate) fn worktree_ignored_path_count(repo: &Repository) -> Result<usize, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).include_ignored(true).recurse_ignored_dirs(true);
    let statuses =
        repo.statuses(Some(&mut options)).map_err(|error| git_err(STATUSES_OPERATION, error))?;
    Ok(statuses.iter().filter(|entry| entry.status().contains(Status::IGNORED)).count())
}

pub fn ignored_worktree_top_level_paths(worktree_path: &str) -> Result<Vec<String>, Error> {
    let repo = open_repository(worktree_path)?;
    let mut options = StatusOptions::new();
    options.include_untracked(true).include_ignored(true).recurse_ignored_dirs(true);
    let statuses =
        repo.statuses(Some(&mut options)).map_err(|error| git_err(STATUSES_OPERATION, error))?;
    let mut paths = BTreeSet::new();
    for entry in statuses.iter().filter(|entry| entry.status().contains(Status::IGNORED)) {
        let path = std::str::from_utf8(entry.path_bytes()).map_err(|error| Error::Git {
            operation: STATUSES_OPERATION,
            detail: error.to_string(),
        })?;
        let top_level = path.split('/').next().ok_or_else(|| Error::Git {
            operation: STATUSES_OPERATION,
            detail: IGNORED_STATUS_PATH_EMPTY.to_owned(),
        })?;
        if top_level.is_empty() {
            return Err(Error::Git {
                operation: STATUSES_OPERATION,
                detail: IGNORED_STATUS_PATH_EMPTY.to_owned(),
            });
        }
        paths.insert(top_level.to_owned());
    }
    Ok(paths.into_iter().collect())
}

pub(crate) fn worktree_has_tracked_changes(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let checkpoint = || Ok(());
    retry_index_lock(repo_path, &mut SystemIndexLockWait, &checkpoint, || {
        let mut options = StatusOptions::new();
        options.include_untracked(false).recurse_untracked_dirs(false);
        let statuses = match repo.statuses(Some(&mut options)) {
            Ok(statuses) => statuses,
            Err(error)
                if error.code() == git2::ErrorCode::Locked
                    && repo.path().join(INDEX_LOCK_FILE).exists() =>
            {
                return Ok(IndexAttempt::Locked);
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
    with_read_repository(repo_path, |repo| {
        retry_index_lock(repo_path, policy, &checkpoint, || {
            let (head, head_sha, detached) = head_info(repo)?;
            let merge_state = merge_state(&repo)?;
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
                    return Ok(IndexAttempt::Locked);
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

            Ok(IndexAttempt::Complete(RepositoryStatus {
                head,
                head_sha,
                detached,
                merge_state,
                entries,
            }))
        })
    })
}

fn merge_state(repo: &Repository) -> Result<Option<MergeState>, Error> {
    if repo.state() != RepositoryState::Merge {
        return Ok(None);
    }
    let path = repo.path().join(MERGE_HEAD_REF);
    let mut text = String::new();
    std::fs::File::open(&path)
        .map_err(|error| Error::Repo {
            operation: STATUSES_OPERATION,
            path: Some(path.clone()),
            detail: error.to_string(),
        })?
        .take(MAX_MERGE_HEAD_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| Error::Repo {
            operation: STATUSES_OPERATION,
            path: Some(path),
            detail: error.to_string(),
        })?;
    let merge_head_text = match text.strip_suffix('\n') {
        Some(value) => value,
        None => text.as_str(),
    };
    if merge_head_text.len() as u64 != MERGE_HEAD_OID_HEX_BYTES {
        return Ok(Some(MergeState { source_ref: None }));
    }
    let merge_head = match Oid::from_str(merge_head_text) {
        Ok(oid) => oid,
        Err(_) => return Ok(Some(MergeState { source_ref: None })),
    };
    if repo.find_commit(merge_head).is_err() {
        return Ok(Some(MergeState { source_ref: None }));
    }
    let branches = repo.branches(None).map_err(|error| git_err(STATUSES_OPERATION, error))?;
    let mut local_source_ref = None;
    let mut local_source_ref_ambiguous = false;
    let mut remote_source_ref = None;
    let mut remote_source_ref_ambiguous = false;
    for branch in branches {
        let (branch, branch_type) = branch.map_err(|error| git_err(STATUSES_OPERATION, error))?;
        if branch.is_head() || branch.get().target() != Some(merge_head) {
            continue;
        }
        let name = branch.get().name().map_err(|error| git_err(STATUSES_OPERATION, error))?;
        let (source_ref, ambiguous) = match branch_type {
            git2::BranchType::Local => (&mut local_source_ref, &mut local_source_ref_ambiguous),
            git2::BranchType::Remote => (&mut remote_source_ref, &mut remote_source_ref_ambiguous),
        };
        if source_ref.is_some() {
            *ambiguous = true;
        } else {
            *source_ref = Some(name.to_owned());
        }
    }
    let source_ref = match (local_source_ref, local_source_ref_ambiguous) {
        (Some(source_ref), false) => Some(source_ref),
        (Some(_), true) => None,
        (None, _) => match (remote_source_ref, remote_source_ref_ambiguous) {
            (Some(source_ref), false) => Some(source_ref),
            _ => None,
        },
    };
    Ok(Some(MergeState { source_ref }))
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
