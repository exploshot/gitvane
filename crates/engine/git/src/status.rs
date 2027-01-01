use git2::{
    ErrorCode, ObjectFormat, ObjectType, Oid, Repository, RepositoryState, Status, StatusOptions,
};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{MergeState, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::external_filter::cancellation;
use crate::git_environment::optional_config;
use crate::repository::{git_err, open_repository, with_read_repository};
use crate::scan_checkpoint::with_deadline;
use crate::sequence_state::open_sequence;
use crate::switch::symbolic_head_branch;

mod head_changes;
mod ignore_rules;
mod index_file;
mod named_paths;
mod renames;
mod stat_memory;
mod untracked;
mod walk_record;
mod workers;
mod worktree_changes;

use head_changes::{HeadChange, head_changes};
pub(crate) use ignore_rules::SparsePatterns;
use index_file::{Entry, IndexFile};
pub(crate) use index_file::{is_plain_index, shared_index_name};
pub use named_paths::{MAX_NAMED_STATUS_PATHS, status_of_named_paths};
use renames::{Side, pair_renames};
use untracked::untracked_paths;
pub(crate) use worktree_changes::repository_head;
use worktree_changes::{WorktreeChange, worktree_changes};

pub const STATUS_RUN_DEADLINE: Duration = Duration::from_secs(60);
pub(crate) const RULE_FILES: [&str; 3] = [".gitignore", ".gitattributes", ".gitmodules"];
const FILE_TYPE_MASK: u32 = 0o170_000;
const FILE_MODE: u32 = 0o100_644;
const EXECUTABLE_MODE: u32 = 0o100_755;
const LINK_MODE: u32 = 0o120_000;
const GITLINK_MODE: u32 = 0o160_000;
const IGNORE_CASE_KEY: &str = "core.ignoreCase";
const FILE_MODE_KEY: &str = "core.fileMode";
const SYMLINKS_KEY: &str = "core.symlinks";
const PRECOMPOSE_KEY: &str = "core.precomposeUnicode";
const TRUST_CTIME_KEY: &str = "core.trustCtime";
const CHECK_STAT_KEY: &str = "core.checkStat";
const CHECK_STAT_MINIMAL: &str = "minimal";
const SPARSE_CHECKOUT_KEY: &str = "core.sparseCheckout";
const SPARSE_OUTSIDE_KEY: &str = "sparse.expectFilesOutsideOfPatterns";
const RENAME_LIMIT_KEYS: [&str; 2] = ["status.renameLimit", "diff.renameLimit"];
const DEFAULT_RENAME_LIMIT: usize = 1_000;
const STATUSES_OPERATION: &str = "statuses";
const STATUS_INDEX_OPERATION: &str = "status_index";
const STATUS_BLOB_OPERATION: &str = "status_blob";
const STATUS_FILE_OPERATION: &str = "status_file";
const INDEX_STAGE_NORMAL: i32 = 0;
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

pub fn get_status_snapshot_with_checkpoint(
    repo_path: &str,
    paths: &[String],
    checkpoint: &impl Fn() -> Result<(), Error>,
    status: impl FnOnce() -> Result<RepositoryStatus, Error>,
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
    let status = status()?;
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

pub fn get_repository_status(repo_path: &str) -> Result<RepositoryStatus, Error> {
    repository_status(repo_path, None, &|| Ok(()))
}

pub(crate) fn get_worktree_status(repo_path: &str) -> Result<RepositoryStatus, Error> {
    repository_status(repo_path, Some(UntrackedFilesMode::Normal), &|| Ok(()))
}

pub fn get_repository_status_with_checkpoint(
    repo_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    repository_status(repo_path, None, checkpoint)
}

pub fn get_refreshing_repository_status(
    repo_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    let status = repository_status(repo_path, None, checkpoint)?;
    if let Err(error) = with_read_repository(repo_path, stat_memory::write_to_index) {
        tracing::warn!(%error, "the refreshed file times were not written to the index");
    }
    Ok(status)
}

fn repository_status(
    repo_path: &str,
    untracked_mode: Option<UntrackedFilesMode>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    let bounded = with_deadline(checkpoint, STATUS_RUN_DEADLINE, STATUSES_OPERATION);
    with_read_repository(repo_path, |repo| repository_status_in(repo, untracked_mode, &bounded))
}

fn repository_status_in(
    repo: &Repository,
    untracked_mode: Option<UntrackedFilesMode>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepositoryStatus, Error> {
    if repo.workdir().is_none() {
        return Err(Error::RepositoryPathUnavailable { path: repo.path().to_path_buf() });
    }
    let (head, head_sha, detached) = head_info(repo)?;
    let merge_state = merge_state(repo)?;
    let untracked_mode = match untracked_mode {
        Some(mode) => mode,
        None => untracked_files_mode(repo)?,
    };
    let outside = walk_record::outside_files(repo)?;
    let entries = status_entries(repo, &untracked_mode, true, checkpoint)?;
    walk_record::remember(repo, outside, &entries)?;
    let jujutsu = match repo.workdir() {
        Some(workdir) => {
            engine_shared::jujutsu_manages(workdir, repo.commondir(), crate::tracked_jujutsu_paths)?
        }
        None => false,
    };
    Ok(RepositoryStatus {
        head,
        head_sha,
        detached,
        merge_state,
        jujutsu,
        lore: false,
        stale: false,
        entries,
    })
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenSequence {
    HeadMoved,
    StartMissing,
    AbortDiscards,
    AbortKeeps,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InProgressOperations {
    pub merging: bool,
    pub rebasing: bool,
    pub cherry_picking: bool,
    pub reverting: bool,
    pub open_sequence: Option<OpenSequence>,
}

pub fn in_progress_operations(repo_path: &str) -> Result<InProgressOperations, Error> {
    let repo = open_repository(repo_path)?;
    if crate::own_head::is_borrowed(&repo) {
        return Ok(InProgressOperations::default());
    }
    Ok(InProgressOperations {
        merging: repo.state() == RepositoryState::Merge,
        rebasing: crate::native_rebase::native_rebase_state(&repo),
        cherry_picking: crate::cherry_pick::is_cherry_pick(&repo)?,
        reverting: crate::revert::is_revert(&repo)?,
        open_sequence: open_sequence(&repo)?,
    })
}

pub fn paused_merge(repo_path: &str) -> Result<Option<MergeState>, Error> {
    merge_state(&open_repository(repo_path)?)
}

fn merge_state(repo: &Repository) -> Result<Option<MergeState>, Error> {
    if crate::own_head::is_borrowed(repo) || repo.state() != RepositoryState::Merge {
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
            let branch = symbolic_head_branch(repo).map_err(|err| git_err("unborn_head", err))?;
            Ok((branch, None, false))
        }
        Err(err) => Err(git_err("head", err)),
    }
}

pub(crate) fn dirty_workdir_paths(
    repo: &Repository,
    include_untracked: bool,
    include_staged: bool,
) -> Result<Vec<Vec<u8>>, Error> {
    dirty_workdir_paths_until(repo, include_untracked, include_staged, &|| Ok(()))
}

pub(crate) fn dirty_workdir_paths_until(
    repo: &Repository,
    include_untracked: bool,
    include_staged: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<Vec<u8>>, Error> {
    let mode = if include_untracked { UntrackedFilesMode::All } else { UntrackedFilesMode::No };
    changed_paths(status_entries(repo, &mode, include_staged, checkpoint)?, include_staged)
}

pub(crate) fn edited_paths(repo: &Repository, include_staged: bool) -> Result<Vec<Vec<u8>>, Error> {
    let conventions = Conventions::read(repo)?.checking_every_file();
    let entries = compared_entries(
        repo,
        conventions,
        &UntrackedFilesMode::No,
        include_staged,
        &cancellation,
    )?;
    changed_paths(entries, include_staged)
}

fn changed_paths(entries: Vec<StatusEntry>, include_staged: bool) -> Result<Vec<Vec<u8>>, Error> {
    let mut paths = Vec::new();
    for entry in entries {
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
    checked_worktree_status_entries(repo, &|| Ok(()))
}

pub(crate) fn checked_worktree_status_entries(
    repo: &Repository,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<StatusEntry>, Error> {
    status_entries(repo, &UntrackedFilesMode::Normal, true, checkpoint)
}

#[derive(Clone, Copy)]
pub(crate) struct Conventions {
    pub(crate) ignore_case: bool,
    pub(crate) file_mode: bool,
    symlinks: bool,
    precompose: bool,
    trust_ctime: bool,
    minimal_stat: bool,
    checks_skipped: bool,
    checks_assumed: bool,
}

impl Conventions {
    pub(crate) fn read(repo: &Repository) -> Result<Self, Error> {
        let config = repo.config().map_err(|error| git_err(STATUS_CONFIG_OPERATION, error))?;
        let flag = |key| optional_config(config.get_bool(key), STATUS_CONFIG_OPERATION);
        let check = optional_config(config.get_string(CHECK_STAT_KEY), STATUS_CONFIG_OPERATION)?;
        Ok(Self {
            ignore_case: flag(IGNORE_CASE_KEY)? == Some(true),
            file_mode: flag(FILE_MODE_KEY)? != Some(false),
            symlinks: flag(SYMLINKS_KEY)? != Some(false),
            precompose: flag(PRECOMPOSE_KEY)? == Some(true),
            trust_ctime: flag(TRUST_CTIME_KEY)? != Some(false),
            minimal_stat: check.is_some_and(|value| value.eq_ignore_ascii_case(CHECK_STAT_MINIMAL)),
            checks_skipped: flag(SPARSE_CHECKOUT_KEY)? == Some(true)
                && flag(SPARSE_OUTSIDE_KEY)? != Some(true),
            checks_assumed: false,
        })
    }

    fn checking_every_file(self) -> Self {
        Self { checks_skipped: true, checks_assumed: true, ..self }
    }

    pub(crate) fn repository_name(self, name: Vec<u8>) -> Result<Vec<u8>, Error> {
        if !self.precompose {
            return Ok(name);
        }
        let composed = git2::precompose_unicode(&name)
            .map_err(|error| git_err(STATUS_FILE_OPERATION, error))?;
        Ok(match composed {
            Some(composed) => composed,
            None => name,
        })
    }
}

struct Record {
    original: Option<Vec<u8>>,
    index: WorkingTreeStatus,
    worktree: WorkingTreeStatus,
}

type Records = BTreeMap<Vec<u8>, Record>;

fn status_entries(
    repo: &Repository,
    untracked_mode: &UntrackedFilesMode,
    include_staged: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<StatusEntry>, Error> {
    compared_entries(repo, Conventions::read(repo)?, untracked_mode, include_staged, checkpoint)
}

fn compared_entries(
    repo: &Repository,
    conventions: Conventions,
    untracked_mode: &UntrackedFilesMode,
    include_staged: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<StatusEntry>, Error> {
    checkpoint()?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repo.path().to_path_buf() })?;
    let limit = rename_limit(repo)?;
    let index = IndexFile::read(repo)?;
    let mut records = Records::new();
    if include_staged {
        let staged = head_changes(repo, &index, checkpoint)?;
        record_staged(repo, staged, limit, checkpoint, &mut records)?;
    }
    let changed =
        worktree_changes(repo, workdir, &index, conventions, untracked_mode, None, checkpoint)?;
    record_worktree(repo, &index, changed, limit, checkpoint, &mut records)?;
    let untracked =
        untracked_paths(repo, workdir, &index, conventions, untracked_mode, false, checkpoint)?;
    let mut entries: Vec<_> = records
        .into_iter()
        .map(|(path, record)| StatusEntry {
            path: crate::path_identity::encode(&path),
            orig_path: record.original.map(|original| crate::path_identity::encode(&original)),
            index_status: record.index,
            worktree_status: record.worktree,
        })
        .collect();
    entries.extend(unmerged_entries(&index));
    entries.extend(untracked.iter().map(|path| StatusEntry {
        path: crate::path_identity::encode(path),
        orig_path: None,
        index_status: WorkingTreeStatus::Unmodified,
        worktree_status: WorkingTreeStatus::Untracked,
    }));
    Ok(entries)
}

#[derive(Default)]
pub(crate) struct Unstaged {
    pub(crate) tracked: Vec<Vec<u8>>,
    pub(crate) untracked: Vec<Vec<u8>>,
}

pub(crate) fn unstaged_paths(
    repo: &Repository,
    include_ignored: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Unstaged, Error> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repo.path().to_path_buf() })?;
    let conventions = Conventions::read(repo)?;
    let index = IndexFile::read(repo)?;
    let no_untracked = UntrackedFilesMode::No;
    let changed =
        worktree_changes(repo, workdir, &index, conventions, &no_untracked, None, checkpoint)?;
    let mut tracked: Vec<_> = changed
        .iter()
        .map(|change| &index.entries[change.entry])
        .chain(index.entries.iter().filter(|entry| entry.stage != 0))
        .map(|entry| entry.path.clone())
        .collect();
    tracked.sort_unstable();
    tracked.dedup();
    let every = UntrackedFilesMode::All;
    let untracked =
        untracked_paths(repo, workdir, &index, conventions, &every, include_ignored, checkpoint)?;
    Ok(Unstaged { tracked, untracked })
}

fn record_staged(
    repo: &Repository,
    changes: Vec<HeadChange>,
    limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    records: &mut Records,
) -> Result<(), Error> {
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for change in &changes {
        let side = |(mode, id)| Side { path: &change.path, mode, id, content: None };
        match (change.old, change.new) {
            (Some(old), None) => removed.push(side(old)),
            (None, Some(new)) => added.push(side(new)),
            (Some((old, _)), Some((new, _))) => {
                let status = if file_type(old) == file_type(new) {
                    WorkingTreeStatus::Modified
                } else {
                    WorkingTreeStatus::TypeChanged
                };
                staged_record(records, &change.path, status, None);
            }
            (None, None) => {}
        }
    }
    pair_renames(repo, &removed, &added, limit, checkpoint)?.record(
        &removed,
        &added,
        |path, status, original| staged_record(records, path, status, original),
    );
    Ok(())
}

fn staged_record(
    records: &mut Records,
    path: &[u8],
    index: WorkingTreeStatus,
    original: Option<&[u8]>,
) {
    records.insert(
        path.to_vec(),
        Record {
            original: original.map(<[u8]>::to_vec),
            index,
            worktree: WorkingTreeStatus::Unmodified,
        },
    );
}

fn record_worktree(
    repo: &Repository,
    index: &IndexFile,
    changes: Vec<WorktreeChange>,
    limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    records: &mut Records,
) -> Result<(), Error> {
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for change in changes {
        let entry = &index.entries[change.entry];
        match (change.status, change.added) {
            (WorkingTreeStatus::Deleted, _) if !entry.intent_to_add => {
                removed.push((change.entry, side_of(entry)));
            }
            (_, Some(file)) => added.push((
                change.entry,
                Side {
                    path: &entry.path,
                    mode: file.mode,
                    id: file.id,
                    content: Some(file.content),
                },
            )),
            (status, None) => worktree_record(records, &entry.path, status, None),
        }
    }
    removed.sort_by_key(|(entry, _)| *entry);
    added.sort_by_key(|(entry, _)| *entry);
    let sides =
        |sides: Vec<(usize, _)>| sides.into_iter().map(|(_, side)| side).collect::<Vec<_>>();
    let (removed, added): (Vec<Side<'_>>, Vec<Side<'_>>) = (sides(removed), sides(added));
    pair_renames(repo, &removed, &added, limit, checkpoint)?.record(
        &removed,
        &added,
        |path, status, original| worktree_record(records, path, status, original),
    );
    Ok(())
}

fn side_of(entry: &Entry) -> Side<'_> {
    Side { path: &entry.path, mode: entry.mode, id: entry.id, content: None }
}

fn worktree_record(
    records: &mut Records,
    path: &[u8],
    worktree: WorkingTreeStatus,
    original: Option<&[u8]>,
) {
    let record = records.entry(path.to_vec()).or_insert(Record {
        original: None,
        index: WorkingTreeStatus::Unmodified,
        worktree,
    });
    record.worktree = worktree;
    if let Some(original) = original {
        record.original = Some(original.to_vec());
    }
}

fn unmerged_entries(index: &IndexFile) -> Vec<StatusEntry> {
    let mut stages: BTreeMap<&[u8], u16> = BTreeMap::new();
    for entry in index.entries.iter().filter(|entry| entry.stage != 0) {
        *stages.entry(&entry.path).or_default() |= 1 << (entry.stage - 1);
    }
    stages
        .into_iter()
        .map(|(path, stages)| {
            let (index_status, worktree_status) = unmerged_columns(stages);
            StatusEntry {
                path: crate::path_identity::encode(path),
                orig_path: None,
                index_status,
                worktree_status,
            }
        })
        .collect()
}

fn unmerged_columns(stages: u16) -> (WorkingTreeStatus, WorkingTreeStatus) {
    use WorkingTreeStatus::{Added, Conflicted, Deleted};
    match stages {
        0b001 => (Deleted, Deleted),
        0b010 => (Added, Conflicted),
        0b011 => (Conflicted, Deleted),
        0b100 => (Conflicted, Added),
        0b101 => (Deleted, Conflicted),
        0b110 => (Added, Added),
        _ => (Conflicted, Conflicted),
    }
}

fn rename_limit(repo: &Repository) -> Result<usize, Error> {
    let config = repo.config().map_err(|error| git_err(STATUS_CONFIG_OPERATION, error))?;
    for key in RENAME_LIMIT_KEYS {
        if let Some(limit) = optional_config(config.get_i64(key), STATUS_CONFIG_OPERATION)? {
            return usize::try_from(limit.max(0)).map_err(|error| Error::Git {
                operation: STATUS_CONFIG_OPERATION,
                detail: error.to_string(),
            });
        }
    }
    Ok(DEFAULT_RENAME_LIMIT)
}

fn file_type(mode: u32) -> u32 {
    mode & FILE_TYPE_MASK
}

fn is_regular(mode: u32) -> bool {
    file_type(mode) == file_type(FILE_MODE)
}

fn bytes_path(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}

fn file_error(path: &Path, error: std::io::Error) -> Error {
    Error::Repo {
        operation: STATUS_FILE_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}
