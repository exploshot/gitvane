use crate::index_lock_retry::{IndexAttempt, SystemIndexLockWait, retry_index_lock};
use git2::{
    ErrorCode, ObjectFormat, ObjectType, Oid, Repository, RepositoryState, Status, StatusOptions,
};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{MergeState, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use std::collections::{BTreeSet, HashSet};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::agent_snapshot::INDEX_FILE;
use crate::git_environment::{
    GitEnvironmentPolicy, capture_capped_output_cancellable, select_repository_location,
};
use crate::repository::{git_err, open_repository, with_read_repository};
use crate::scan_checkpoint::with_deadline;

const REFRESH_MARKER_FILE: &str = "gitvane-status-refresh";
const GIT_PROGRAM: &str = "git";
pub(crate) const FSMONITOR_DISABLED_ARGS: [&str; 2] = ["-c", "core.fsmonitor=false"];
const STATUS_CLI_ARGS: [&str; 4] = ["status", "--porcelain=v2", "-z", "--renames"];
const NO_OPTIONAL_LOCKS: &str = "--no-optional-locks";
pub const STATUS_RUN_DEADLINE: Duration = Duration::from_secs(60);
const STATUS_STAT_REFRESH_THRESHOLD: Duration = Duration::from_millis(100);
const SLOW_STATUS_POISONED: &str = "slow status repository lock poisoned";
const MAX_STATUS_CLI_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_STATUS_CLI_ERROR_BYTES: usize = 64 * 1024;
const STATUS_RECORD_SEPARATOR: u8 = 0;
const STATUS_FIELD_SEPARATOR: u8 = b' ';
const STATUS_ORDINARY_FIELDS: usize = 9;
const STATUS_RENAMED_FIELDS: usize = 10;
const STATUS_UNMERGED_FIELDS: usize = 11;
const STATUS_PLAIN_FIELDS: usize = 2;
const STATUS_CODE_FIELD: usize = 1;
const STATUS_ORDINARY_PATH_FIELD: usize = 8;
const STATUS_RENAMED_PATH_FIELD: usize = 9;
const STATUS_UNMERGED_PATH_FIELD: usize = 10;
const STATUS_PLAIN_PATH_FIELD: usize = 1;
const STATUS_CODE_BYTES: usize = 2;
const STATUS_MALFORMED: &str = "git status returned a malformed record";
const STATUSES_OPERATION: &str = "statuses";
const STATUS_INDEX_OPERATION: &str = "status_index";
const STATUS_BLOB_OPERATION: &str = "status_blob";
const STATUS_FILE_OPERATION: &str = "status_file";
const INDEX_STAGE_NORMAL: i32 = 0;
const INDEX_LOCK_FILE: &str = "index.lock";
const MERGE_HEAD_REF: &str = "MERGE_HEAD";
const MERGE_HEAD_LINE_FEED_BYTES: u64 = 1;
const MAX_MERGE_HEAD_BYTES: u64 =
    crate::validation::MAX_OID_HEX_LEN as u64 + MERGE_HEAD_LINE_FEED_BYTES;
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
    let status = repository_status_in(&repo, StatusRefresh::LockFree, checkpoint)?;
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
                repo.object_format(),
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
                    Oid::hash_object_ext(
                        ObjectType::Blob,
                        target.as_os_str().as_encoded_bytes(),
                        repo.object_format(),
                    )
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

enum BlobHasher {
    Sha1(Sha1),
    Sha256(Sha256),
}

impl BlobHasher {
    fn new(format: ObjectFormat) -> Result<Self, git2::Error> {
        match format {
            ObjectFormat::Sha1 => Ok(Self::Sha1(Sha1::new())),
            ObjectFormat::Sha256 => Ok(Self::Sha256(Sha256::new())),
            _ => Err(git2::Error::from_str(crate::validation::UNSUPPORTED_OBJECT_FORMAT)),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(hasher) => hasher.update(data),
            Self::Sha256(hasher) => hasher.update(data),
        }
    }

    fn finalize(self) -> Vec<u8> {
        match self {
            Self::Sha1(hasher) => hasher.finalize().to_vec(),
            Self::Sha256(hasher) => hasher.finalize().to_vec(),
        }
    }
}

fn hash_workdir_file(
    path: &Path,
    format: ObjectFormat,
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
    let mut hasher =
        BlobHasher::new(format).map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusRefresh {
    LockFree,
    WhenSlow,
}

static SLOW_STATUS_REPOSITORIES: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

fn slow_status_repositories() -> Result<MutexGuard<'static, HashSet<PathBuf>>, Error> {
    SLOW_STATUS_REPOSITORIES.lock().map_err(|_| Error::Git {
        operation: STATUSES_OPERATION,
        detail: SLOW_STATUS_POISONED.to_owned(),
    })
}

pub fn get_repository_status(repo_path: &str) -> Result<RepositoryStatus, Error> {
    repository_status(repo_path, StatusRefresh::LockFree, &|| Ok(()))
}

pub fn get_repository_status_with_checkpoint(
    repo_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    repository_status(repo_path, StatusRefresh::LockFree, checkpoint)
}

pub fn get_refreshing_repository_status(repo_path: &str) -> Result<RepositoryStatus, Error> {
    repository_status(repo_path, StatusRefresh::WhenSlow, &|| Ok(()))
}

fn repository_status(
    repo_path: &str,
    refresh: StatusRefresh,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    let bounded = with_deadline(checkpoint, STATUS_RUN_DEADLINE, STATUSES_OPERATION);
    with_read_repository(repo_path, |repo| repository_status_in(repo, refresh, &bounded))
}

fn repository_status_in(
    repo: &Repository,
    refresh: StatusRefresh,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    if repo.workdir().is_none() {
        return Err(Error::RepositoryPathUnavailable { path: repo.path().to_path_buf() });
    }
    let (head, head_sha, detached) = head_info(repo)?;
    let merge_state = merge_state(repo)?;
    let untracked_mode = untracked_files_mode(repo)?;
    let entries = cli_status_entries(repo, &untracked_mode, refresh, checkpoint)?;
    Ok(RepositoryStatus { head, head_sha, detached, merge_state, entries })
}

pub(crate) fn worktree_ignored_path_count(
    repo: &Repository,
    exclude_submodules: bool,
) -> Result<usize, Error> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .exclude_submodules(exclude_submodules)
        .update_index(false);
    let statuses =
        repo.statuses(Some(&mut options)).map_err(|error| git_err(STATUSES_OPERATION, error))?;
    Ok(statuses.iter().filter(|entry| entry.status().contains(Status::IGNORED)).count())
}

pub fn ignored_worktree_top_level_paths(worktree_path: &str) -> Result<Vec<String>, Error> {
    let repo = open_repository(worktree_path)?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .update_index(false);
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
        options.include_untracked(false).recurse_untracked_dirs(false).update_index(false);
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InProgressOperations {
    pub merging: bool,
    pub rebasing: bool,
    pub cherry_picking: bool,
    pub reverting: bool,
}

pub fn in_progress_operations(repo_path: &str) -> Result<InProgressOperations, Error> {
    let repo = open_repository(repo_path)?;
    Ok(InProgressOperations {
        merging: repo.state() == RepositoryState::Merge,
        rebasing: crate::native_rebase::native_rebase_state(&repo),
        cherry_picking: crate::cherry_pick::is_cherry_pick(&repo),
        reverting: crate::revert::is_revert(&repo),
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
    let oid_hex_len = crate::validation::repository_oid_hex_len(repo)
        .map_err(|error| git_err(STATUSES_OPERATION, error))?;
    if merge_head_text.len() != oid_hex_len {
        return Ok(Some(MergeState { source_ref: None }));
    }
    let merge_head = match crate::validation::parse_repository_oid(repo, merge_head_text) {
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

pub(crate) fn dirty_workdir_paths(
    repo: &Repository,
    include_untracked: bool,
    include_staged: bool,
) -> Result<Vec<Vec<u8>>, Error> {
    let mode = if include_untracked { UntrackedFilesMode::All } else { UntrackedFilesMode::No };
    let mut paths = Vec::new();
    for entry in cli_status_entries(repo, &mode, StatusRefresh::LockFree, &|| Ok(()))? {
        let staged = include_staged && !matches!(entry.index_status, WorkingTreeStatus::Unmodified);
        if matches!(entry.worktree_status, WorkingTreeStatus::Unmodified) && !staged {
            continue;
        }
        paths.push(crate::path_identity::decode(&entry.path)?);
        if let Some(original) = entry.orig_path.filter(|_| staged) {
            paths.push(crate::path_identity::decode(&original)?);
        }
    }
    Ok(paths)
}

pub(crate) fn worktree_status_entries(repo: &Repository) -> Result<Vec<StatusEntry>, Error> {
    cli_status_entries(repo, &UntrackedFilesMode::Normal, StatusRefresh::LockFree, &|| Ok(()))
}

fn status_io_error(path: PathBuf, error: std::io::Error) -> Error {
    Error::Repo { operation: STATUSES_OPERATION, path: Some(path), detail: error.to_string() }
}

fn marker_unrecordable(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem)
}

fn index_identity(repo: &Repository) -> Result<Option<String>, Error> {
    let path = repo.path().join(INDEX_FILE);
    match std::fs::metadata(&path) {
        Ok(metadata) => {
            Ok(Some(format!("{} {} {}", metadata.mtime(), metadata.mtime_nsec(), metadata.len())))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(status_io_error(path, error)),
    }
}

fn index_changed_since_refresh(repo: &Repository, current: &str) -> Result<bool, Error> {
    let path = repo.path().join(REFRESH_MARKER_FILE);
    match std::fs::read(&path) {
        Ok(recorded) => Ok(recorded != current.as_bytes()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) if marker_unrecordable(error.kind()) => Ok(false),
        Err(error) => Err(status_io_error(path, error)),
    }
}

fn marker_writable(repo: &Repository) -> Result<bool, Error> {
    let path = repo.path().join(REFRESH_MARKER_FILE);
    match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(_) => Ok(true),
        Err(error) if marker_unrecordable(error.kind()) => Ok(false),
        Err(error) => Err(status_io_error(path, error)),
    }
}

fn index_refresh_due(repo: &Repository) -> Result<bool, Error> {
    match index_identity(repo)? {
        Some(current) => Ok(index_changed_since_refresh(repo, &current)? && marker_writable(repo)?),
        None => Ok(false),
    }
}

fn record_refreshed_index(repo: &Repository) -> Result<(), Error> {
    let Some(current) = index_identity(repo)? else {
        return Ok(());
    };
    let path = repo.path().join(REFRESH_MARKER_FILE);
    std::fs::write(&path, current).map_err(|error| status_io_error(path, error))
}

fn cli_status_entries(
    repo: &Repository,
    untracked_mode: &UntrackedFilesMode,
    refresh: StatusRefresh,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<StatusEntry>, Error> {
    let started = Instant::now();
    let slow_before =
        refresh == StatusRefresh::WhenSlow && slow_status_repositories()?.remove(repo.path());
    let forced = slow_before && index_refresh_due(repo)?;
    let mut command = Command::new(GIT_PROGRAM);
    select_repository_location(&mut command, repo, GitEnvironmentPolicy::ScrubInherited)?;
    if !forced {
        command.arg(NO_OPTIONAL_LOCKS);
    }
    command.args(FSMONITOR_DISABLED_ARGS).args(STATUS_CLI_ARGS).arg(match untracked_mode {
        UntrackedFilesMode::No => "--untracked-files=no",
        UntrackedFilesMode::Normal => "--untracked-files=normal",
        UntrackedFilesMode::All => "--untracked-files=all",
    });
    let output = capture_capped_output_cancellable(
        &mut command,
        STATUSES_OPERATION,
        Some(MAX_STATUS_CLI_OUTPUT_BYTES),
        MAX_STATUS_CLI_ERROR_BYTES,
        checkpoint,
    )?;
    if !output.status.success() {
        return Err(Error::Git {
            operation: STATUSES_OPERATION,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    if forced {
        record_refreshed_index(repo)?;
    } else if refresh == StatusRefresh::WhenSlow
        && started.elapsed() > STATUS_STAT_REFRESH_THRESHOLD
        && index_refresh_due(repo)?
    {
        slow_status_repositories()?.insert(repo.path().to_path_buf());
    }
    let mut records = output.stdout.split(|byte| *byte == STATUS_RECORD_SEPARATOR);
    let mut entries = Vec::new();
    while let Some(record) = records.next() {
        let Some(kind) = record.first() else {
            continue;
        };
        let entry = match kind {
            b'1' => {
                let fields = status_fields(record, STATUS_ORDINARY_FIELDS)?;
                status_entry(&fields, STATUS_ORDINARY_PATH_FIELD, None)?
            }
            b'2' => {
                let fields = status_fields(record, STATUS_RENAMED_FIELDS)?;
                let original = records.next().ok_or_else(status_malformed)?;
                status_entry(
                    &fields,
                    STATUS_RENAMED_PATH_FIELD,
                    Some(crate::path_identity::encode(original)),
                )?
            }
            b'u' => {
                let fields = status_fields(record, STATUS_UNMERGED_FIELDS)?;
                let (index, worktree) = status_columns(fields[STATUS_CODE_FIELD])?;
                StatusEntry {
                    path: crate::path_identity::encode(fields[STATUS_UNMERGED_PATH_FIELD]),
                    orig_path: None,
                    index_status: index,
                    worktree_status: worktree,
                }
            }
            b'?' => {
                let fields = status_fields(record, STATUS_PLAIN_FIELDS)?;
                StatusEntry {
                    path: crate::path_identity::encode(fields[STATUS_PLAIN_PATH_FIELD]),
                    orig_path: None,
                    index_status: WorkingTreeStatus::Unmodified,
                    worktree_status: WorkingTreeStatus::Untracked,
                }
            }
            _ => return Err(status_malformed()),
        };
        entries.push(entry);
    }
    Ok(entries)
}

fn status_malformed() -> Error {
    Error::Git { operation: STATUSES_OPERATION, detail: STATUS_MALFORMED.to_owned() }
}

fn status_fields(record: &[u8], count: usize) -> Result<Vec<&[u8]>, Error> {
    let fields: Vec<&[u8]> = record.splitn(count, |byte| *byte == STATUS_FIELD_SEPARATOR).collect();
    if fields.len() == count { Ok(fields) } else { Err(status_malformed()) }
}

fn status_entry(
    fields: &[&[u8]],
    path_field: usize,
    orig_path: Option<String>,
) -> Result<StatusEntry, Error> {
    let (index_status, worktree_status) = status_columns(fields[STATUS_CODE_FIELD])?;
    let path = crate::path_identity::encode(fields[path_field]);
    Ok(StatusEntry {
        orig_path: orig_path.filter(|original| *original != path),
        path,
        index_status,
        worktree_status,
    })
}

fn status_columns(code: &[u8]) -> Result<(WorkingTreeStatus, WorkingTreeStatus), Error> {
    if code.len() != STATUS_CODE_BYTES {
        return Err(status_malformed());
    }
    Ok((status_code(code[0])?, status_code(code[1])?))
}

fn status_code(code: u8) -> Result<WorkingTreeStatus, Error> {
    match code {
        b'.' => Ok(WorkingTreeStatus::Unmodified),
        b'M' => Ok(WorkingTreeStatus::Modified),
        b'T' => Ok(WorkingTreeStatus::TypeChanged),
        b'A' => Ok(WorkingTreeStatus::Added),
        b'D' => Ok(WorkingTreeStatus::Deleted),
        b'R' => Ok(WorkingTreeStatus::Renamed),
        b'C' => Ok(WorkingTreeStatus::Copied),
        b'U' => Ok(WorkingTreeStatus::Conflicted),
        _ => Err(status_malformed()),
    }
}
