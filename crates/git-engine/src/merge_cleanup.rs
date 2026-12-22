use std::io::Read;

use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState, WorktreeLockStatus};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{BranchHygieneVerdict, MergeCleanup};

use crate::command_failure::full_failure_detail;
use crate::git_environment::{
    GitEnvironmentPolicy, configured_hooks_path, select_repository_location_without_selection,
    spawn_error,
};
use crate::merge::command;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
#[cfg(unix)]
use crate::repository::open_repository_path;
use crate::repository::{git_err, open_repository};
#[cfg(unix)]
use crate::staged_directory_removal::{
    MAX_STAGED_TREE_DEPTH, QuarantineReconciliation, SNAPSHOT_ROOT_QUARANTINE_NAME,
    SnapshotRemovalPhase, StagedQuarantineIdentity, reconcile_recorded_snapshot_quarantine,
    record_staged_checkout_snapshot, remove_recorded_snapshot_directory,
    remove_snapshot_directory_recorded_with,
};
use crate::staged_directory_removal::{SnapshotEntry, SnapshotKind};
#[cfg(not(unix))]
use crate::staged_directory_removal::{record_snapshot_directory, remove_snapshot_directory};
#[cfg(unix)]
use crate::staged_directory_removal::{
    remove_staged_directory_until_done, remove_staged_directory_without_checkout,
};
use crate::status::worktree_ignored_path_count;
use crate::worktrees::{get_worktree_state, list_worktrees};

const OPERATION: &str = "merge_cleanup";
const RECORD: &str = "gitvane-merge-cleanup.json";
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const RECORD_TOO_LARGE: &str = "merge cleanup record exceeds its bound";
const MERGE_HEAD: &str = "MERGE_HEAD";
const MERGE_HEAD_LINE_FEED_BYTES: u64 = 1;
const MAX_MERGE_HEAD_BYTES: u64 =
    crate::validation::MAX_OID_HEX_LEN as u64 + MERGE_HEAD_LINE_FEED_BYTES;
const MERGE_HEAD_TOO_LARGE: &str = "MERGE_HEAD exceeds its bound";
const CURRENT_BRANCH: &str = "the current branch cannot be cleaned up";
const NOT_LOCAL_BRANCH: &str = "cleanup requires a local branch";
const TIP_MOVED: &str = "the merged branch moved after the merge started";
const NOT_MERGED: &str = "the branch tip is not an ancestor of HEAD";
const CLASSIFICATION_CHANGED: &str = "the branch classification changed after the report was read";
const BASE_MOVED: &str = "the base branch moved after the report was read";
const BASE_BRANCH: &str = "the base branch cannot be cleaned up";
const MULTIPLE_WORKTREES: &str = "the branch is checked out in multiple worktrees";
const MULTIPLE_BRANCHES: &str = "multiple local branches match MERGE_HEAD";
const NO_BRANCH: &str = "no local branch matches MERGE_HEAD";
const OPERATION_ACTIVE: &str = "another worktree has an operation in progress";
const REBASE_DIRECTORIES: [&str; 2] = ["rebase-merge", "rebase-apply"];
const REBASE_HEAD_NAME: &str = "head-name";
const BISECT_START: &str = "BISECT_START";
const MAX_OPERATION_FILE_BYTES: u64 = 4096;
const OPERATION_FILE_TOO_LARGE: &str = "operation state file exceeds its bound";
const UPDATE_REF: &str = "update-ref";
const NO_DEREF: &str = "--no-deref";
const DELETE_REF: &str = "-d";
const STATUS: &str = "status";
const PORCELAIN: &str = "--porcelain=v1";
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubmoduleStatus {
    Include,
    Ignore,
}

impl SubmoduleStatus {
    fn flag(self) -> &'static str {
        match self {
            Self::Include => INCLUDE_SUBMODULES,
            Self::Ignore => IGNORE_SUBMODULES,
        }
    }
}

pub(crate) const UNTRACKED_ALL: &str = "--untracked-files=all";
pub(crate) const UNTRACKED_NO: &str = "--untracked-files=no";
const INCLUDE_SUBMODULES: &str = "--ignore-submodules=none";
const IGNORE_SUBMODULES: &str = "--ignore-submodules=all";
const MODULES_DIRECTORY: &str = "modules";
const GIT_PROGRAM: &str = "git";
const GIT_DIR_FLAG: &str = "--git-dir";
const WORK_TREE_FLAG: &str = "--work-tree";
const GITLINK_MODE: u32 = 0o160000;
const GITDIR_FILE_PREFIX: &str = "gitdir: ";
const GITDIR_FILE_INVALID: &str = "initialized submodule has an unreadable gitdir file";
const CHECKOUT_REQUIRED: &str = "linked worktree has no checkout directory";
const SUBMODULE_GIT_ENTRY: &str = ".git";
const REV_PARSE_HEAD: [&str; 2] = ["rev-parse", "HEAD"];
const UNPUSHED_WORK: [&str; 6] =
    ["rev-list", "-n1", "--exclude=refs/tags/*", "--all", "--not", "--remotes"];
const SUBMODULE_STATUS: [&str; 4] = ["status", PORCELAIN, UNTRACKED_ALL, IGNORE_SUBMODULES];
const SUBMODULE_STATUS_IGNORING_CTIME: [&str; 6] =
    [CONFIG, IGNORE_CTIME, "status", PORCELAIN, UNTRACKED_ALL, IGNORE_SUBMODULES];
const STATUS_CONFIG: &str = "status.showUntrackedFiles=all";
const TRUST_CTIME: &str = "core.trustctime=true";
const IGNORE_CTIME: &str = "core.trustctime=false";
const CONFIG: &str = "-c";
const HOOK_NAME: &str = "reference-transaction";
const HOOKS_DIRECTORY: &str = "hooks";
const HOOK_ACTIVE: &str = "linked worktree cleanup cannot run with a reference-transaction hook";
const STAGING_PREFIX: &str = "gitvane-merge-cleanup-";
#[cfg(unix)]
const STAGING_ROOT_PREFIX: &str = "gitvane-merge-cleanup-staging-";
#[cfg(unix)]
const JOURNAL_POINTER_PREFIX: &str = "gitvane-merge-cleanup-journal-";
#[cfg(unix)]
const STAGING_INTENT_PREFIX: &str = "gitvane-merge-cleanup-intent-";
#[cfg(unix)]
const JOURNAL_SUFFIX: &str = ".json";
#[cfg(unix)]
const SNAPSHOT_DIRECTORY_SUFFIX_LENGTH: usize = 6;
#[cfg(unix)]
const STAGING_NONCE_BYTES: usize = 16;
const FINDER_FILE: &str = ".DS_Store";
const APPLEDOUBLE_PREFIX: &str = "._";
const STAGED_CHECKOUT: &str = "checkout";
const RECOVERY_CHECKOUT: &str = "recovery";
const WORKTREE_GIT_METADATA: &str = ".git";
const INDEX_STAGE_NORMAL: i32 = 0;
#[cfg(unix)]
const QUARANTINE_RECORD_VERSION: u8 = 2;
#[cfg(unix)]
const MAX_QUARANTINE_RECORD_BYTES: u64 = 64 * 1024 * 1024;
const SNAPSHOT_CHANGED: &str = "linked worktree changed after its clean snapshot";
const READ_ONLY_CHECKOUT: &str = "linked worktree contains a read-only directory";
const IMMUTABLE_CHECKOUT: &str = "linked worktree contains an immutable path";
const UNSUPPORTED_CHECKOUT_ENTRY: &str = "linked worktree contains an unsupported file type";
#[cfg(unix)]
const CHECKOUT_GITLINK: &str = ".git";
#[cfg(unix)]
const GITLINK_PREFIX: &str = "gitdir: ";
#[cfg(unix)]
const MAX_GITLINK_BYTES: u64 = 64 * 1024;
#[cfg(unix)]
const HEAD_REFERENCE: &str = "HEAD";
#[cfg(unix)]
const HEAD_DETACH_REFLOG_PREFIX: &str = "checkout: moving from ";
#[cfg(unix)]
const HEAD_DETACH_REFLOG_SEPARATOR: &str = " to ";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
#[cfg(unix)]
const WORKTREE_ADMIN_GITDIR: &str = "gitdir";
const ADMIN_SNAPSHOT: &str = "admin";
const PARTIAL_ADMIN: &str = "partial-admin";
const READ_ONLY_ADMIN: &str = "linked worktree registration cannot be removed";
#[cfg(unix)]
const EXECUTABLE_PERMISSION_BITS: u32 = 0o111;

#[cfg(unix)]
pub(crate) mod cleanup_check {
    pub const JSON_DECODE: &str = "cleanup record JSON decoding";
    pub const JSON_ENCODE: &str = "cleanup record JSON encoding";
    pub const RECORD_OPEN: &str = "cleanup record open without following symlinks";
    pub const RECORD_READ: &str = "cleanup record read";
    pub const METADATA: &str = "cleanup path metadata read";
    pub const DIRECTORY_OPEN: &str = "cleanup directory open for synchronization";
    pub const DIRECTORY_SYNC: &str = "cleanup directory synchronization";
    pub const DIRECTORY_READ: &str = "cleanup directory enumeration";
    pub const FILE_REMOVAL: &str = "cleanup file removal";
    pub const DIRECTORY_CREATE: &str = "cleanup staging root creation";
    pub const DIRECTORY_REMOVAL: &str = "cleanup empty directory removal";
    pub const CHECKOUT_RESTORE: &str = "cleanup checkout restore rename";
    pub const REPOSITORY_OPEN: &str = "restored checkout repository open";
    pub const HEAD_RESTORE: &str = "restored checkout branch attachment";
    pub const BRANCH_LOOKUP: &str = "cleanup branch reference lookup";
    pub const CANONICALIZE: &str = "cleanup path canonicalization";
    pub const RECORD_PUBLISH: &str = "cleanup record atomic publication";
    pub const RECORD_WRITE: &str = "cleanup temporary record write";
    pub const RECORD_SYNC: &str = "cleanup temporary record synchronization";
    pub const TEMPORARY_CREATE: &str = "cleanup temporary record creation";
    pub const REPLAY: &str = "pending cleanup replay";
    pub const REGISTRATION: &str = "cleanup checkout matches its worktree registration";
    pub const GITLINK: &str = "cleanup checkout gitlink matches its registered admin directory";
    pub const REGISTRATION_ABSENT: &str = "backup worktree registration was pruned";
    pub const BRANCH_IDENTITY: &str = "cleanup branch matches its registered checkout HEAD";
    pub const DETACH_PROVENANCE: &str = "detached HEAD transition names the recorded branch";
    #[cfg(unix)]
    pub const ORPHANED: &str =
        "cleanup record names a checkout that is neither present nor registered";
    #[cfg(unix)]
    pub const SNAPSHOT_UNMATCHED: &str =
        "prune snapshot matches a restored worktree admin directory";
    pub const SCOPE_DISCOVERY: &str = "pending cleanup ownership discovery";
    pub const SNAPSHOT_RECORDING: &str = "recorded checkout snapshot validation";
    pub const SNAPSHOT_REMOVAL: &str = "recorded backup snapshot removal";
    pub const STAGING_REMOVAL: &str = "identity-bound empty staging removal";
    pub const PARENT: &str = "path has a parent directory";
    pub const NAME: &str = "path has a filename";
    pub const UTF8_NAME: &str = "staging filename is UTF-8";
    pub const DIRECTORY: &str = "path is a directory without following symlinks";
    pub const REGULAR_FILE: &str = "record is a regular file";
    pub const RECORD_BOUND: &str = "record fits the maximum byte bound";
    pub const VERSION: &str = "record version matches the cleanup schema";
    pub const REPOSITORY: &str = "record belongs to this repository";
    pub const STAGING: &str = "record staging path matches its owner";
    pub const STAGING_PREFIX: &str = "staging filename has the cleanup prefix";
    pub const STAGING_NONCE: &str = "staging filename has a valid cleanup nonce";
    pub const STAGING_IDENTITY: &str = "staging device and inode match the record";
    pub const POINTER_JOURNAL_IDENTITY: &str = "pointer and journal staging identities match; restore the matching pointer and journal from a trusted copy before retrying";
    pub const ARCHIVE_IDENTITY: &str = "archive and journal device and inode match; move the conflicting .abandoned archive aside before retrying";
    pub const ROOT: &str = "staging directory belongs to the recorded root";
    pub const SINGLE_LINK: &str = "temporary record has exactly one hard link";
    pub const BACKUP_PATH: &str = "backup path matches the recorded backup";
    pub const BACKUP_NAME: &str = "backup checkout is named recovery";
    pub const BACKUP_SEPARATE: &str = "backup staging differs from checkout staging";
    pub const BACKUP_IDENTITY_ABSENT: &str = "uncreated backup has no checkout identity";
    pub const BACKUP_SNAPSHOT_ABSENT: &str = "uncreated backup has no snapshot";
    pub const BACKUP_ABSENT: &str = "uncreated backup checkout is absent";
    pub const BACKUP_STATE: &str = "backup identity and snapshot are recorded together";
    pub const BACKUP_PRESENT: &str = "backup record is present";
    pub const BACKUP_IDENTITY: &str = "backup checkout identity is recorded";
    pub const BACKUP_DIRECTORY_IDENTITY: &str = "backup staging identity is recorded";
    pub const BACKUP_DIRECTORY_MATCH: &str = "backup staging device and inode match the record";
    pub const BACKUP_SNAPSHOT: &str = "backup snapshot is recorded";
    pub const BACKUP_SNAPSHOT_ENTRY: &str = "backup entry path and type match the source snapshot";
    pub const JOURNAL_PATH: &str = "journal path matches the recorded staging directory";
    pub const CHECKOUT_PARENT: &str = "checkout belongs to the staging root parent";
    pub const LOCAL_BRANCH: &str = "cleanup branch is a local branch reference";
    pub const CHECKOUT_IDENTITY: &str = "checkout device and inode match the record";
    pub const CHECKOUT_ABSENT: &str = "restore destination is absent";
    pub const CHECKOUT_PRESENT: &str = "checkout exists for its recorded branch";
    pub const QUARANTINE_ABSENT: &str = "quarantine is not already recorded";
    pub const QUARANTINE_PARENT: &str = "quarantine belongs to the recorded staging directory";
    pub const QUARANTINE_PREFIX: &str = "quarantine filename has the staged deletion prefix";
    pub const QUARANTINE_IDENTITY: &str = "quarantine staged identity matches the checkout";
    pub const SNAPSHOT_PRESENT: &str = "checkout snapshot is recorded";
    pub const QUARANTINE_STAGED: &str = "pending quarantine reconciles to the staged checkout";
    pub const QUARANTINE_REMOVED: &str = "recorded quarantine reconciles to removed";
    pub const FOREIGN_ENTRY: &str = "cleanup staging holds only recorded entries; inspect the named entry and remove it manually, then rerun the cleanup";
    pub const STAGED_ABSENT: &str = "quarantined checkout has no staged checkout sibling";
    pub const SINGLE_CHECKOUT: &str = "staged checkout and recovery are not both present";
    pub const STAGED_TREE_DEPTH: &str = "staged tree entry stays within the maximum depth";
}

#[cfg(unix)]
pub(crate) fn invalid_cleanup(path: &std::path::Path, check: &'static str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        Error::MergeCleanupValidation { path: path.to_path_buf(), check },
    )
}

#[cfg(unix)]
pub(crate) fn staged_tree_depth_path(error: &std::io::Error) -> Option<&std::path::Path> {
    match error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) {
        Some(Error::MergeCleanupValidation { path, check })
            if *check == cleanup_check::STAGED_TREE_DEPTH =>
        {
            Some(path)
        }
        _ => None,
    }
}

#[cfg(unix)]
pub(crate) fn is_staged_tree_depth_error(error: &std::io::Error) -> bool {
    staged_tree_depth_path(error).is_some()
}

#[cfg(unix)]
fn cleanup_step(
    path: &std::path::Path,
    check: &'static str,
    source: std::io::Error,
) -> std::io::Error {
    std::io::Error::new(
        source.kind(),
        Error::MergeCleanupRecovery { path: path.to_path_buf(), check, source: source.into() },
    )
}

#[cfg(unix)]
fn restore_checkout_head(record: &MergeCleanupQuarantineRecord) -> std::io::Result<()> {
    let linked = open_repository_path(&record.checkout).map_err(|error| {
        cleanup_step(&record.checkout, cleanup_check::REPOSITORY_OPEN, std::io::Error::other(error))
    })?;
    linked.set_head(&record.branch_ref).map_err(|error| {
        cleanup_step(&record.checkout, cleanup_check::HEAD_RESTORE, std::io::Error::other(error))
    })?;
    Ok(())
}

#[cfg(unix)]
fn sync_cleanup_directory(path: &std::path::Path) -> std::io::Result<()> {
    let directory = std::fs::File::open(path)
        .map_err(|error| cleanup_step(path, cleanup_check::DIRECTORY_OPEN, error))?;
    directory.sync_all().map_err(|error| cleanup_step(path, cleanup_check::DIRECTORY_SYNC, error))
}

#[cfg(unix)]
fn rename_cleanup_checkout(
    source: &std::path::Path,
    target: &std::path::Path,
) -> std::io::Result<()> {
    clear_finder_metadata_destination(target)?;
    std::fs::rename(source, target).map_err(|error| {
        cleanup_step(
            target,
            cleanup_check::CHECKOUT_RESTORE,
            cleanup_step(source, cleanup_check::CHECKOUT_RESTORE, error),
        )
    })
}

#[cfg(unix)]
fn validate_cleanup(
    valid: bool,
    path: &std::path::Path,
    check: &'static str,
) -> std::io::Result<()> {
    if valid { Ok(()) } else { Err(invalid_cleanup(path, check)) }
}

#[cfg(unix)]
fn read_merge_cleanup_json<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
) -> std::io::Result<T> {
    let bytes = read_merge_cleanup_bytes(path, MAX_QUARANTINE_RECORD_BYTES)?;
    serde_json::from_slice(&bytes).map_err(|error| {
        cleanup_step(path, cleanup_check::JSON_DECODE, std::io::Error::other(error))
    })
}

#[cfg(unix)]
fn read_merge_cleanup_bytes(path: &std::path::Path, bound: u64) -> std::io::Result<Vec<u8>> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|error| cleanup_step(path, cleanup_check::RECORD_OPEN, std::io::Error::from(error)))?;
    let file = std::fs::File::from(descriptor);
    validate_cleanup(
        file.metadata()
            .map_err(|error| cleanup_step(path, cleanup_check::METADATA, error))?
            .is_file(),
        path,
        cleanup_check::REGULAR_FILE,
    )?;
    let mut bytes = Vec::new();
    file.take(bound + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| cleanup_step(path, cleanup_check::RECORD_READ, error))?;
    validate_cleanup(bytes.len() as u64 <= bound, path, cleanup_check::RECORD_BOUND)?;
    Ok(bytes)
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupQuarantineRecord {
    version: u8,
    repository_identity: std::path::PathBuf,
    staging: std::path::PathBuf,
    staging_identity: (u64, u64),
    checkout: std::path::PathBuf,
    checkout_identity: (u64, u64),
    branch_ref: String,
    backup: Option<MergeCleanupBackupRecord>,
    quarantine: Option<MergeCleanupQuarantine>,
    #[serde(default)]
    snapshot: Option<Vec<SnapshotEntry>>,
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupJournalPointer {
    version: u8,
    repository_identity: std::path::PathBuf,
    staging: std::path::PathBuf,
    staging_identity: (u64, u64),
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupStagingIntent {
    version: u8,
    repository_identity: std::path::PathBuf,
    staging: std::path::PathBuf,
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupQuarantine {
    path: std::path::PathBuf,
    staged: (u64, u64),
    quarantine: (u64, u64),
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupBackupRecord {
    path: std::path::PathBuf,
    identity: Option<(u64, u64)>,
    directory_identity: Option<(u64, u64)>,
    #[serde(default)]
    snapshot: Option<Vec<SnapshotEntry>>,
}

#[cfg(unix)]
fn merge_cleanup_identity(repo: &Repository) -> std::io::Result<std::path::PathBuf> {
    repo.commondir()
        .canonicalize()
        .map_err(|error| cleanup_step(repo.commondir(), cleanup_check::CANONICALIZE, error))
}

#[cfg(unix)]
fn merge_cleanup_staging_root(
    repo: &Repository,
    parent: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;

    let parent = parent
        .canonicalize()
        .map_err(|error| cleanup_step(parent, cleanup_check::CANONICALIZE, error))?;
    let identity = merge_cleanup_identity(repo)?;
    let digest = Sha256::digest(identity.as_os_str().as_bytes());
    Ok(parent.join(format!("{STAGING_ROOT_PREFIX}{digest:x}")))
}

#[cfg(unix)]
fn create_merge_cleanup_staging_root(root: &std::path::Path) -> std::io::Result<()> {
    match std::fs::create_dir(root) {
        Ok(()) => {
            let parent =
                root.parent().ok_or_else(|| invalid_cleanup(root, cleanup_check::PARENT))?;
            sync_cleanup_directory(parent)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(cleanup_step(root, cleanup_check::DIRECTORY_CREATE, error)),
    }
    validate_cleanup(
        std::fs::symlink_metadata(root)
            .map_err(|error| cleanup_step(root, cleanup_check::METADATA, error))?
            .is_dir(),
        root,
        cleanup_check::DIRECTORY,
    )?;
    Ok(())
}

#[cfg(unix)]
pub fn merge_cleanup_journal_path(
    staging: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, cleanup_check::NAME))?;
    let mut journal_name = name.to_os_string();
    journal_name.push(JOURNAL_SUFFIX);
    Ok(root.join(journal_name))
}

#[cfg(unix)]
fn merge_cleanup_pointer_path(
    common: &std::path::Path,
    staging: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, cleanup_check::NAME))?;
    validate_cleanup(
        name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        staging,
        cleanup_check::STAGING_PREFIX,
    )?;
    let mut pointer_name = std::ffi::OsString::from(JOURNAL_POINTER_PREFIX);
    pointer_name.push(name);
    pointer_name.push(JOURNAL_SUFFIX);
    Ok(common.join(pointer_name))
}

#[cfg(unix)]
fn merge_cleanup_intent_path(
    common: &std::path::Path,
    staging: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, cleanup_check::NAME))?;
    validate_cleanup(
        name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        staging,
        cleanup_check::STAGING_PREFIX,
    )?;
    let mut intent_name = std::ffi::OsString::from(STAGING_INTENT_PREFIX);
    intent_name.push(name);
    intent_name.push(JOURNAL_SUFFIX);
    Ok(common.join(intent_name))
}

#[cfg(unix)]
fn write_merge_cleanup_intent(intent: &MergeCleanupStagingIntent) -> std::io::Result<()> {
    let path = merge_cleanup_intent_path(&intent.repository_identity, &intent.staging)?;
    let bytes = serde_json::to_vec(intent).map_err(|error| {
        cleanup_step(&path, cleanup_check::JSON_ENCODE, std::io::Error::other(error))
    })?;
    crate::atomic_write::publish(&path, &bytes, true)
        .map_err(|error| cleanup_step(&path, cleanup_check::RECORD_PUBLISH, error))
}

#[cfg(unix)]
fn read_merge_cleanup_intent(path: &std::path::Path) -> std::io::Result<MergeCleanupStagingIntent> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
fn remove_merge_cleanup_intent(
    common: &std::path::Path,
    staging: &std::path::Path,
) -> std::io::Result<()> {
    let path = merge_cleanup_intent_path(common, staging)?;
    if merge_cleanup_metadata(&path)?.is_none() {
        return Ok(());
    }
    let intent = read_merge_cleanup_intent(&path)?;
    validate_cleanup(intent.version == QUARANTINE_RECORD_VERSION, &path, cleanup_check::VERSION)?;
    validate_cleanup(
        intent.repository_identity.as_path() == common,
        &path,
        cleanup_check::REPOSITORY,
    )?;
    validate_cleanup(intent.staging.as_path() == staging, &path, cleanup_check::STAGING)?;
    std::fs::remove_file(&path)
        .map_err(|error| cleanup_step(&path, cleanup_check::FILE_REMOVAL, error))?;
    sync_cleanup_directory(common)
}

#[cfg(unix)]
struct ForeignEntrySearch<'a> {
    roots: &'a [&'a std::path::Path],
    snapshot: &'a [SnapshotEntry],
    quarantine: Option<&'a std::path::Path>,
}

fn is_finder_metadata_name(name: &std::ffi::OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    bytes == FINDER_FILE.as_bytes() || bytes.starts_with(APPLEDOUBLE_PREFIX.as_bytes())
}

fn finder_metadata_only_tree(directory: &std::path::Path) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let finder_only = if kind.is_dir() {
            finder_metadata_only_tree(&entry.path())?
        } else {
            kind.is_file() && is_finder_metadata_name(&entry.file_name())
        };
        if !finder_only {
            return Ok(false);
        }
    }
    Ok(true)
}

fn clear_finder_metadata_destination(path: &std::path::Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
        Ok(metadata) if !metadata.is_dir() || !finder_metadata_only_tree(path)? => Ok(false),
        Ok(_) => std::fs::remove_dir_all(path).map(|()| true),
    }
}

#[cfg(unix)]
fn is_finder_metadata_file(
    directory: &std::path::Path,
    name: &std::ffi::OsStr,
) -> std::io::Result<bool> {
    if !is_finder_metadata_name(name) {
        return Ok(false);
    }
    let path = directory.join(name);
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| cleanup_step(&path, cleanup_check::METADATA, error))?;
    Ok(metadata.file_type().is_file())
}

#[cfg(unix)]
fn sorted_directory_names(
    directory: &std::path::Path,
) -> std::io::Result<Option<Vec<std::ffi::OsString>>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    for entry in entries {
        names.push(entry?.file_name());
    }
    names.sort();
    Ok(Some(names))
}

#[cfg(unix)]
fn first_unrecorded_entry(
    directory: &std::path::Path,
    relative: &std::path::Path,
    recorded: &std::collections::BTreeSet<&std::path::Path>,
    depth: usize,
) -> std::io::Result<Option<std::path::PathBuf>> {
    if depth >= MAX_STAGED_TREE_DEPTH {
        return Err(invalid_cleanup(directory, cleanup_check::STAGED_TREE_DEPTH));
    }
    let Some(names) = sorted_directory_names(directory)? else {
        return Ok(None);
    };
    for name in names {
        if is_finder_metadata_file(directory, &name)? {
            continue;
        }
        let path = directory.join(&name);
        let name_relative = relative.join(&name);
        if !recorded.contains(name_relative.as_path()) {
            return Ok(Some(path));
        }
        if std::fs::symlink_metadata(&path)?.file_type().is_dir()
            && let Some(found) = first_unrecorded_entry(&path, &name_relative, recorded, depth + 1)?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn first_unrecorded_quarantine_entry(
    quarantine: &std::path::Path,
    snapshot: &[SnapshotEntry],
    recorded: &std::collections::BTreeSet<&std::path::Path>,
) -> std::io::Result<Option<std::path::PathBuf>> {
    let Some(names) = sorted_directory_names(quarantine)? else {
        return Ok(None);
    };
    let recorded_indices = snapshot
        .iter()
        .enumerate()
        .map(|(index, entry)| (index.to_string(), entry))
        .collect::<std::collections::BTreeMap<_, _>>();
    for name in names {
        let path = quarantine.join(&name);
        let indexed = name.to_str().and_then(|name| recorded_indices.get(name));
        if let Some(entry) = indexed {
            if std::fs::symlink_metadata(&path)?.file_type().is_dir()
                && let Some(found) = first_unrecorded_entry(
                    &path,
                    &entry.relative,
                    recorded,
                    entry.relative.components().count(),
                )?
            {
                return Ok(Some(found));
            }
        } else if name.to_str() != Some(SNAPSHOT_ROOT_QUARANTINE_NAME)
            && !is_finder_metadata_file(quarantine, &name)?
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn first_foreign_entry(search: &ForeignEntrySearch) -> std::io::Result<Option<std::path::PathBuf>> {
    let recorded = search
        .snapshot
        .iter()
        .map(|entry| entry.relative.as_path())
        .collect::<std::collections::BTreeSet<_>>();
    for root in search.roots {
        if let Some(found) = first_unrecorded_entry(root, std::path::Path::new(""), &recorded, 0)? {
            return Ok(Some(found));
        }
    }
    match search.quarantine {
        Some(quarantine) => {
            first_unrecorded_quarantine_entry(quarantine, search.snapshot, &recorded)
        }
        None => Ok(None),
    }
}

#[cfg(unix)]
fn blocked_by_foreign_entry(
    search: &ForeignEntrySearch,
    path: &std::path::Path,
    check: &'static str,
    source: std::io::Error,
) -> std::io::Error {
    if !matches!(
        source.kind(),
        std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::PermissionDenied
    ) {
        return cleanup_step(path, check, source);
    }
    match first_foreign_entry(search) {
        Ok(Some(entry)) => invalid_cleanup(&entry, cleanup_check::FOREIGN_ENTRY),
        Ok(None) => cleanup_step(path, check, source),
        Err(enumeration) => cleanup_step(path, cleanup_check::DIRECTORY_READ, enumeration),
    }
}

#[cfg(unix)]
fn remove_unrecorded_merge_cleanup_staging(
    staging: &std::path::Path,
    identity: (u64, u64),
) -> std::io::Result<()> {
    let roots = [staging];
    let search = ForeignEntrySearch { roots: &roots, snapshot: &[], quarantine: None };
    if remove_staged_directory_until_done(|| {
        remove_staged_directory_without_checkout(staging, None, FINDER_FILE, identity)
    })
    .map_err(|error| {
        blocked_by_foreign_entry(&search, staging, cleanup_check::STAGING_REMOVAL, error)
    })? {
        Ok(())
    } else {
        Err(blocked_by_foreign_entry(
            &search,
            staging,
            cleanup_check::STAGING_REMOVAL,
            std::io::ErrorKind::DirectoryNotEmpty.into(),
        ))
    }
}

#[cfg(unix)]
fn write_merge_cleanup_pointer(record: &MergeCleanupQuarantineRecord) -> std::io::Result<()> {
    let path = merge_cleanup_pointer_path(&record.repository_identity, &record.staging)?;
    let pointer = MergeCleanupJournalPointer {
        version: record.version,
        repository_identity: record.repository_identity.clone(),
        staging: record.staging.clone(),
        staging_identity: record.staging_identity,
    };
    let bytes = serde_json::to_vec(&pointer).map_err(|error| {
        cleanup_step(&path, cleanup_check::JSON_ENCODE, std::io::Error::other(error))
    })?;
    crate::atomic_write::publish(&path, &bytes, true)
        .map_err(|error| cleanup_step(&path, cleanup_check::RECORD_PUBLISH, error))
}

#[cfg(unix)]
fn read_merge_cleanup_pointer(
    path: &std::path::Path,
) -> std::io::Result<MergeCleanupJournalPointer> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
fn write_merge_cleanup_journal(
    staging: &std::path::Path,
    record: &MergeCleanupQuarantineRecord,
    replace: bool,
) -> std::io::Result<()> {
    use std::io::Write;

    let path = merge_cleanup_journal_path(staging)?;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let temporary_prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    let bytes = serde_json::to_vec(record).map_err(|error| {
        cleanup_step(&path, cleanup_check::JSON_ENCODE, std::io::Error::other(error))
    })?;
    validate_cleanup(
        bytes.len() as u64 <= MAX_QUARANTINE_RECORD_BYTES,
        &path,
        cleanup_check::RECORD_BOUND,
    )?;
    if replace {
        let mut file = tempfile::Builder::new()
            .prefix(&temporary_prefix)
            .tempfile_in(root)
            .map_err(|error| cleanup_step(root, cleanup_check::TEMPORARY_CREATE, error))?;
        file.write_all(&bytes)
            .map_err(|error| cleanup_step(file.path(), cleanup_check::RECORD_WRITE, error))?;
        file.as_file()
            .sync_all()
            .map_err(|error| cleanup_step(file.path(), cleanup_check::RECORD_SYNC, error))?;
        file.persist(&path)
            .map_err(|error| cleanup_step(&path, cleanup_check::RECORD_PUBLISH, error.error))?;
        sync_cleanup_directory(root)
    } else {
        crate::atomic_write::publish_prefixed(&path, &bytes, true, &temporary_prefix, |_| {})
            .map_err(|error| cleanup_step(&path, cleanup_check::RECORD_PUBLISH, error))
    }
}

#[cfg(unix)]
fn merge_cleanup_journal_temporary_prefix(staging: &std::path::Path) -> std::io::Result<String> {
    let name = staging
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| invalid_cleanup(staging, cleanup_check::UTF8_NAME))?;
    let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
    validate_cleanup(
        nonce.is_some_and(|bytes| {
            bytes.len() == STAGING_NONCE_BYTES * 2
                && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
        }),
        staging,
        cleanup_check::STAGING_NONCE,
    )?;
    Ok(format!(".{name}.tmp-"))
}

#[cfg(unix)]
fn remove_merge_cleanup_journal_temporaries(staging: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    for entry in std::fs::read_dir(root)
        .map_err(|error| cleanup_step(root, cleanup_check::DIRECTORY_READ, error))?
    {
        let entry =
            entry.map_err(|error| cleanup_step(root, cleanup_check::DIRECTORY_READ, error))?;
        let name = entry.file_name();
        let temporary_suffix = name.as_bytes().strip_prefix(prefix.as_bytes());
        let temporary = temporary_suffix.is_some_and(|suffix| {
            !suffix.is_empty() && suffix.iter().all(|byte| byte.is_ascii_alphanumeric())
        });
        if !temporary && name.as_bytes() != FINDER_FILE.as_bytes() {
            continue;
        }
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| cleanup_step(&entry.path(), cleanup_check::METADATA, error))?;
        validate_cleanup(metadata.is_file(), &entry.path(), cleanup_check::REGULAR_FILE)?;
        validate_cleanup(metadata.nlink() == 1, &entry.path(), cleanup_check::SINGLE_LINK)?;
        std::fs::remove_file(entry.path())
            .map_err(|error| cleanup_step(&entry.path(), cleanup_check::FILE_REMOVAL, error))?;
    }
    sync_cleanup_directory(root)
}

#[cfg(unix)]
fn read_merge_cleanup_journal(
    path: &std::path::Path,
) -> std::io::Result<MergeCleanupQuarantineRecord> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
fn merge_cleanup_metadata(path: &std::path::Path) -> std::io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(cleanup_step(path, cleanup_check::METADATA, error)),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCleanupCandidate {
    pub branch_name: String,
    pub tip_oid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BranchCleanupCondition {
    Head,
    Hygiene {
        base_ref: String,
        base_tip_oid: String,
        verdict: Box<BranchHygieneVerdict>,
        include_ignored: bool,
    },
}

fn operation_holds_branch(
    repo: &mut Repository,
    candidate: &MergeCleanupCandidate,
) -> Result<bool, Error> {
    match repo.state() {
        RepositoryState::Merge => {
            let mut merge_heads = Vec::new();
            repo.mergehead_foreach(|oid| {
                merge_heads.push(*oid);
                true
            })
            .map_err(|error| git_err(OPERATION, error))?;
            let tip = crate::validation::parse_repository_oid(repo, &candidate.tip_oid)
                .map_err(|error| git_err(OPERATION, error))?;
            Ok(merge_heads.contains(&tip))
        }
        RepositoryState::Rebase
        | RepositoryState::RebaseInteractive
        | RepositoryState::RebaseMerge => {
            let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name);
            for directory in REBASE_DIRECTORIES {
                let head_name = repo.path().join(directory).join(REBASE_HEAD_NAME);
                if read_operation_file(&head_name)?
                    .is_some_and(|name| name.trim_end() == branch_ref)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        RepositoryState::Bisect => Ok(read_operation_file(&repo.path().join(BISECT_START))?
            .is_some_and(|name| name.trim_end() == candidate.branch_name)),
        _ => Ok(false),
    }
}

fn read_operation_file(path: &std::path::Path) -> Result<Option<String>, Error> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    };
    let mut bytes = Vec::new();
    file.take(MAX_OPERATION_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    if bytes.len() as u64 > MAX_OPERATION_FILE_BYTES {
        return Err(Error::Git {
            operation: OPERATION,
            detail: OPERATION_FILE_TOO_LARGE.to_owned(),
        });
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_owned(), detail: detail.to_owned() }
}

pub(crate) fn linked_worktree_has_changes(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
    untracked: &'static str,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    worktree_status_has_changes(linked, environment, untracked, submodules, TRUST_CTIME)
}

fn worktree_status_has_changes(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
    untracked: &'static str,
    submodules: SubmoduleStatus,
    ctime_config: &'static str,
) -> Result<bool, Error> {
    let output = command(linked, environment)?
        .arg(CONFIG)
        .arg(ctime_config)
        .arg(CONFIG)
        .arg(STATUS_CONFIG)
        .arg(STATUS)
        .arg(PORCELAIN)
        .arg(untracked)
        .arg(submodules.flag())
        .output()
        .map_err(|error| spawn_error(OPERATION, &error))?;
    if !output.status.success() {
        return Err(Error::Git {
            operation: OPERATION,
            detail: full_failure_detail(&output.stdout, &output.stderr),
        });
    }
    Ok(!output.stdout.is_empty())
}

pub(crate) enum CleanupWorktreeBlocker {
    Dirty,
    Ignored { count: usize },
}

pub(crate) fn cleanup_worktree_blocker(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
    submodules: SubmoduleStatus,
) -> Result<Option<CleanupWorktreeBlocker>, Error> {
    if linked_worktree_has_changes(linked, environment, UNTRACKED_ALL, submodules)? {
        return Ok(Some(CleanupWorktreeBlocker::Dirty));
    }
    let count = worktree_ignored_path_count(linked, submodules == SubmoduleStatus::Ignore)?;
    if count > 0 {
        return Ok(Some(CleanupWorktreeBlocker::Ignored { count }));
    }
    Ok(None)
}

fn refuse_worktree_cleanup_blocker(path: &str, blocker: CleanupWorktreeBlocker) -> Error {
    match blocker {
        CleanupWorktreeBlocker::Dirty => {
            Error::WorktreeRemoveDirty { worktree_path: path.to_owned() }
        }
        CleanupWorktreeBlocker::Ignored { count } => {
            Error::WorktreeRemoveIgnored { worktree_path: path.to_owned(), count }
        }
    }
}

fn check_cleanup_worktree(
    linked: &Repository,
    path: &str,
    environment: GitEnvironmentPolicy,
    allow_ignored: bool,
    submodules: SubmoduleStatus,
) -> Result<(), Error> {
    match cleanup_worktree_blocker(linked, environment, submodules)? {
        Some(CleanupWorktreeBlocker::Ignored { .. }) if allow_ignored => {}
        Some(blocker) => return Err(refuse_worktree_cleanup_blocker(path, blocker)),
        None => {}
    }
    check_submodule_work(linked, path, environment, &SUBMODULE_STATUS)
}

fn normalized_join(base: &std::path::Path, relative: &str) -> std::path::PathBuf {
    let mut joined = std::path::PathBuf::new();
    for component in base.join(relative).components() {
        match component {
            std::path::Component::ParentDir => {
                joined.pop();
            }
            std::path::Component::CurDir => {}
            other => joined.push(other),
        }
    }
    joined
}

fn submodule_git_dir(
    work_tree: &std::path::Path,
    original_work_tree: &std::path::Path,
) -> Result<Option<std::path::PathBuf>, Error> {
    let dot_git = work_tree.join(SUBMODULE_GIT_ENTRY);
    match std::fs::symlink_metadata(&dot_git) {
        Ok(metadata) if metadata.is_dir() => return Ok(Some(dot_git)),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
    let content = std::fs::read_to_string(&dot_git)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let relative = content
        .strip_prefix(GITDIR_FILE_PREFIX)
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: GITDIR_FILE_INVALID.to_owned() })?
        .trim_end();
    Ok(Some(normalized_join(original_work_tree, relative)))
}

fn submodule_output(
    git_dir: &std::path::Path,
    work_tree: Option<&std::path::Path>,
    environment: GitEnvironmentPolicy,
    arguments: &[&str],
) -> Result<Vec<u8>, Error> {
    let mut command = std::process::Command::new(GIT_PROGRAM);
    select_repository_location_without_selection(&mut command, environment);
    command.arg(GIT_DIR_FLAG).arg(git_dir);
    if let Some(work_tree) = work_tree {
        command.arg(WORK_TREE_FLAG).arg(work_tree);
    }
    let output = command
        .args(crate::status::FSMONITOR_DISABLED_ARGS)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| spawn_error(OPERATION, &error))?;
    if !output.status.success() {
        return Err(Error::Git {
            operation: OPERATION,
            detail: full_failure_detail(&output.stdout, &output.stderr),
        });
    }
    Ok(output.stdout)
}

fn check_submodule_work(
    linked: &Repository,
    original_path: &str,
    environment: GitEnvironmentPolicy,
    status_arguments: &[&str],
) -> Result<(), Error> {
    let checkout = linked
        .workdir()
        .ok_or_else(|| Error::Validation { reason: CHECKOUT_REQUIRED.to_owned() })?;
    let index = linked.index().map_err(|error| git_err(OPERATION, error))?;
    for entry in index.iter().filter(|entry| entry.mode == GITLINK_MODE) {
        let relative = std::str::from_utf8(&entry.path)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let work_tree = checkout.join(relative);
        let original = std::path::Path::new(original_path).join(relative);
        let Some(git_dir) = submodule_git_dir(&work_tree, &original)? else {
            let admin = linked.path().join(MODULES_DIRECTORY).join(relative);
            let present = std::fs::exists(&admin)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            if present && !submodule_output(&admin, None, environment, &UNPUSHED_WORK)?.is_empty() {
                return Err(Error::WorktreeRemoveDirty { worktree_path: original_path.to_owned() });
            }
            continue;
        };
        let work = Some(work_tree.as_path());
        let status = submodule_output(&git_dir, work, environment, status_arguments)?;
        let head = submodule_output(&git_dir, work, environment, &REV_PARSE_HEAD)?;
        let unpushed = submodule_output(&git_dir, work, environment, &UNPUSHED_WORK)?;
        if !status.is_empty()
            || head.trim_ascii() != entry.id.to_string().as_bytes()
            || !unpushed.is_empty()
        {
            return Err(Error::WorktreeRemoveDirty { worktree_path: original_path.to_owned() });
        }
    }
    Ok(())
}

fn partial_failure(path: &str, branch_name: &str, detail: String) -> Error {
    Error::Git {
        operation: OPERATION,
        detail: format!(
            "cleanup of worktree '{path}' and branch '{branch_name}' did not complete: {detail}"
        ),
    }
}

fn reference_transaction_hook_exists(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let directory = match configured_hooks_path(repo, environment)? {
        Some(path) if path.is_absolute() => path,
        Some(path) => {
            repo.workdir().ok_or_else(|| refused(HOOK_NAME, OPERATION_ACTIVE))?.join(path)
        }
        None => repo.commondir().join(HOOKS_DIRECTORY),
    };
    match std::fs::metadata(directory.join(HOOK_NAME)) {
        Ok(metadata) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                Ok(metadata.is_file()
                    && metadata.permissions().mode() & EXECUTABLE_PERMISSION_BITS != 0)
            }
            #[cfg(not(unix))]
            {
                Ok(metadata.is_file())
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeCleanupMovePhase {
    StagingCreated,
    Recorded,
    Moved,
    RecoveryRecorded,
    RecoveryMoved,
}

#[cfg(unix)]
pub fn stage_merge_cleanup_worktree_with(
    repo: &Repository,
    path: &str,
    branch_name: &str,
    branch_ref: &str,
    mut after_phase: impl FnMut(MergeCleanupMovePhase, &std::path::Path) -> std::io::Result<()>,
) -> Result<std::path::PathBuf, Error> {
    let checkout = std::path::Path::new(path);
    validate_linked_worktree_for_stage(checkout, branch_name)?;
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let root = merge_cleanup_staging_root(repo, parent)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let common = merge_cleanup_identity(repo)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let mut nonce = [0_u8; STAGING_NONCE_BYTES];
    getrandom::fill(&mut nonce)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let staging = root.join(format!("{STAGING_PREFIX}{:032x}", u128::from_ne_bytes(nonce)));
    let intent = MergeCleanupStagingIntent {
        version: QUARANTINE_RECORD_VERSION,
        repository_identity: common.clone(),
        staging: staging.clone(),
    };
    write_merge_cleanup_intent(&intent)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    create_merge_cleanup_staging_root(&root)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    std::fs::create_dir(&staging)
        .and_then(|()| std::fs::File::open(&root)?.sync_all())
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    after_phase(MergeCleanupMovePhase::StagingCreated, &staging)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let checkout_metadata = std::fs::symlink_metadata(checkout)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let staging_metadata = std::fs::symlink_metadata(&staging)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    use std::os::unix::fs::MetadataExt;
    let checkout_name =
        checkout.file_name().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let record = MergeCleanupQuarantineRecord {
        version: QUARANTINE_RECORD_VERSION,
        repository_identity: common,
        staging: staging.clone(),
        staging_identity: (staging_metadata.dev(), staging_metadata.ino()),
        checkout: parent
            .canonicalize()
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
            .join(checkout_name),
        checkout_identity: (checkout_metadata.dev(), checkout_metadata.ino()),
        branch_ref: branch_ref.to_owned(),
        backup: None,
        quarantine: None,
        snapshot: None,
    };
    write_merge_cleanup_pointer(&record)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    write_merge_cleanup_journal(&staging, &record, false)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    std::fs::File::open(&root)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    after_phase(MergeCleanupMovePhase::Recorded, &staging)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let staged = staging.join(STAGED_CHECKOUT);
    std::fs::rename(checkout, &staged)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    after_phase(MergeCleanupMovePhase::Moved, &staging)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(staged)
}

fn validate_linked_worktree_for_stage(
    checkout: &std::path::Path,
    branch_name: &str,
) -> Result<(), Error> {
    let mut directories = vec![checkout.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let metadata = std::fs::symlink_metadata(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        if metadata.permissions().readonly() {
            return Err(refused(branch_name, READ_ONLY_CHECKOUT));
        }
        if path_is_immutable(&metadata) {
            return Err(refused(branch_name, IMMUTABLE_CHECKOUT));
        }
        for entry in std::fs::read_dir(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        {
            let entry = entry
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            if path_is_immutable(&metadata) {
                return Err(refused(branch_name, IMMUTABLE_CHECKOUT));
            }
            if metadata.is_dir() {
                directories.push(entry.path());
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn stage_linked_worktree(path: &str, branch_name: &str) -> Result<std::path::PathBuf, Error> {
    let checkout = std::path::Path::new(path);
    validate_linked_worktree_for_stage(checkout, branch_name)?;
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        .keep();
    let staged = staging.join(STAGED_CHECKOUT);
    std::fs::rename(checkout, &staged)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(staged)
}

#[cfg(target_os = "macos")]
fn path_is_immutable(metadata: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    metadata.st_flags() & (libc::UF_IMMUTABLE | libc::SF_IMMUTABLE) != 0
}

#[cfg(not(target_os = "macos"))]
fn path_is_immutable(_metadata: &std::fs::Metadata) -> bool {
    false
}

fn link_checkout(
    source: &std::path::Path,
    target: &std::path::Path,
) -> Result<Vec<SnapshotEntry>, Error> {
    std::fs::create_dir(target)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let root = source.to_path_buf();
    let mut directories = vec![(source.to_path_buf(), target.to_path_buf())];
    let mut permissions = Vec::new();
    let mut entries = Vec::new();
    while let Some((source, target)) = directories.pop() {
        let metadata = std::fs::metadata(&source)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        permissions.push((target.clone(), metadata.permissions()));
        for entry in std::fs::read_dir(&source)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        {
            let entry = entry
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            let input = entry.path();
            let output = target.join(entry.file_name());
            let relative = input
                .strip_prefix(&root)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            let metadata = std::fs::symlink_metadata(&input)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            if metadata.is_dir() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::Directory));
                std::fs::create_dir(&output).map_err(|error| Error::Git {
                    operation: OPERATION,
                    detail: error.to_string(),
                })?;
                directories.push((input, output));
            } else if metadata.is_file() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::File));
                std::fs::hard_link(&input, &output).map_err(|error| Error::Git {
                    operation: OPERATION,
                    detail: error.to_string(),
                })?;
            } else if metadata.file_type().is_symlink() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::Symlink));
                recreate_checkout_symlink(&input, &output)?;
            } else {
                return Err(Error::Git {
                    operation: OPERATION,
                    detail: UNSUPPORTED_CHECKOUT_ENTRY.to_owned(),
                });
            }
        }
    }
    for (directory, permissions) in permissions.into_iter().rev() {
        std::fs::set_permissions(directory, permissions)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    }
    for entry in &mut entries {
        entry
            .record(source)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    }
    Ok(entries)
}

#[cfg(unix)]
fn backing_files_match(left: &std::path::Path, right: &std::path::Path) -> Result<bool, Error> {
    use std::os::unix::fs::MetadataExt;
    let left = std::fs::symlink_metadata(left)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let right = std::fs::symlink_metadata(right)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

#[cfg(not(unix))]
fn backing_files_match(left: &std::path::Path, right: &std::path::Path) -> Result<bool, Error> {
    let left = std::fs::symlink_metadata(left)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let right = std::fs::symlink_metadata(right)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let modified = |metadata: &std::fs::Metadata| {
        metadata
            .modified()
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
    };
    Ok(left.len() == right.len() && modified(&left)? == modified(&right)?)
}

fn tracked_directory_paths(
    index: &git2::Index,
) -> Result<std::collections::BTreeSet<std::path::PathBuf>, Error> {
    let mut directories = std::collections::BTreeSet::new();
    for entry in index.iter() {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;

            std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&entry.path))
        };
        #[cfg(not(unix))]
        let path = std::path::PathBuf::from(
            std::str::from_utf8(&entry.path)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?,
        );
        directories.extend(path.ancestors().map(std::path::Path::to_path_buf));
    }
    Ok(directories)
}

fn verify_snapshot_checkout(
    linked: &Repository,
    recovery: &std::path::Path,
    snapshot: &std::path::Path,
    entries: &[SnapshotEntry],
    branch_name: &str,
    allow_ignored: bool,
) -> Result<(), Error> {
    let index = linked.index().map_err(|error| git_err(OPERATION, error))?;
    let tracked_directories =
        if allow_ignored { tracked_directory_paths(&index)? } else { Default::default() };
    let cache = std::cell::RefCell::new(std::collections::BTreeMap::new());
    let ignored = |relative: &std::path::Path, kind: SnapshotKind| -> Result<bool, Error> {
        if relative.file_name() == Some(std::ffi::OsStr::new(WORKTREE_GIT_METADATA))
            || (!allow_ignored && matches!(kind, SnapshotKind::Directory))
        {
            return Ok(false);
        }
        if let Some(known) = cache.borrow().get(relative) {
            return Ok(*known);
        }
        let tracked = if matches!(kind, SnapshotKind::Directory) {
            tracked_directories.contains(relative)
        } else {
            index.get_path(relative, INDEX_STAGE_NORMAL).is_some()
        };
        let flagged = !tracked
            && linked.status_should_ignore(relative).map_err(|error| git_err(OPERATION, error))?;
        cache.borrow_mut().insert(relative.to_path_buf(), flagged);
        Ok(flagged)
    };
    let mut expected: std::collections::BTreeMap<&std::path::Path, &SnapshotEntry> =
        std::collections::BTreeMap::new();
    let mut recorded_paths = std::collections::BTreeSet::new();
    for entry in entries {
        if !recorded_paths.insert(entry.relative.as_path()) {
            return Err(refused(branch_name, SNAPSHOT_CHANGED));
        }
        if !ignored(&entry.relative, entry.kind)? {
            expected.insert(entry.relative.as_path(), entry);
        } else if !allow_ignored {
            return Err(refused(branch_name, SNAPSHOT_CHANGED));
        }
    }
    let mut directories = vec![recovery.to_path_buf()];
    let mut actual = std::collections::BTreeSet::new();
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        {
            let entry = entry
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            let path = entry.path();
            let relative = path
                .strip_prefix(recovery)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
                .to_path_buf();
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            let kind = if metadata.is_dir() {
                SnapshotKind::Directory
            } else if metadata.is_file() {
                SnapshotKind::File
            } else if metadata.file_type().is_symlink() {
                SnapshotKind::Symlink
            } else {
                return Err(refused(branch_name, SNAPSHOT_CHANGED));
            };
            if allow_ignored && ignored(&relative, kind)? {
                continue;
            }
            if matches!(kind, SnapshotKind::File)
                && is_finder_metadata_name(entry.file_name().as_os_str())
                && !expected.contains_key(relative.as_path())
            {
                continue;
            }
            let recorded = expected
                .get(relative.as_path())
                .ok_or_else(|| refused(branch_name, SNAPSHOT_CHANGED))?;
            let snapshot_path = snapshot.join(&relative);
            let equal = match recorded.kind {
                SnapshotKind::Directory if metadata.is_dir() => {
                    directories.push(path);
                    true
                }
                SnapshotKind::File if metadata.is_file() => {
                    recorded.unchanged_under(recovery).map_err(|error| Error::Git {
                        operation: OPERATION,
                        detail: error.to_string(),
                    })? && backing_files_match(&path, &snapshot_path)?
                }
                SnapshotKind::Symlink if metadata.file_type().is_symlink() => {
                    std::fs::read_link(&path).map_err(|error| Error::Git {
                        operation: OPERATION,
                        detail: error.to_string(),
                    })? == std::fs::read_link(&snapshot_path).map_err(|error| Error::Git {
                        operation: OPERATION,
                        detail: error.to_string(),
                    })?
                }
                _ => false,
            };
            if !equal {
                return Err(refused(branch_name, SNAPSHOT_CHANGED));
            }
            actual.insert(relative);
        }
    }
    if actual.len() != expected.len() {
        return Err(refused(branch_name, SNAPSHOT_CHANGED));
    }
    Ok(())
}

#[cfg(unix)]
fn recreate_checkout_symlink(
    source: &std::path::Path,
    target: &std::path::Path,
) -> Result<(), Error> {
    use std::os::unix::fs::symlink;
    let destination = std::fs::read_link(source)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    symlink(destination, target)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

#[cfg(windows)]
fn recreate_checkout_symlink(
    source: &std::path::Path,
    target: &std::path::Path,
) -> Result<(), Error> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let destination = std::fs::read_link(source)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let result = if source.is_dir() {
        symlink_dir(destination, target)
    } else {
        symlink_file(destination, target)
    };
    result.map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

fn restore_staged_worktree(
    linked: &Repository,
    path: &str,
    staged: &std::path::Path,
    branch_ref: &str,
) -> Result<(), Error> {
    clear_finder_metadata_destination(std::path::Path::new(path))
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    std::fs::rename(staged, path)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    linked.set_head(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let staging = staged
        .parent()
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() })?;
    #[cfg(unix)]
    {
        finish_merge_cleanup_stage(linked, staging)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
    }
    #[cfg(not(unix))]
    {
        std::fs::remove_dir(staging)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
    }
}

pub fn recovery_checkout_with(
    staged: &std::path::Path,
    after_directory_created: impl FnOnce(&std::path::Path) -> std::io::Result<()>,
) -> Result<(std::path::PathBuf, Vec<SnapshotEntry>), Error> {
    let parent = staged
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() })?;
    #[cfg(unix)]
    let directory = {
        use std::os::unix::fs::MetadataExt;

        let mut nonce = [0_u8; STAGING_NONCE_BYTES];
        getrandom::fill(&mut nonce)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let directory = parent.join(format!("{STAGING_PREFIX}{:032x}", u128::from_ne_bytes(nonce)));
        if merge_cleanup_metadata(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
            .is_some()
        {
            return Err(Error::Git {
                operation: OPERATION,
                detail: std::io::Error::from(std::io::ErrorKind::AlreadyExists).to_string(),
            });
        }
        let staging = staged.parent().ok_or_else(|| Error::Git {
            operation: OPERATION,
            detail: OPERATION_ACTIVE.to_owned(),
        })?;
        let journal_path = merge_cleanup_journal_path(staging)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let mut record = read_merge_cleanup_journal(&journal_path)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        if record.backup.is_some() {
            return Err(Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() });
        }
        record.snapshot = Some(
            record_staged_checkout_snapshot(
                staging,
                STAGED_CHECKOUT,
                record.staging_identity,
                record.checkout_identity,
            )
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?,
        );
        record.backup = Some(MergeCleanupBackupRecord {
            path: directory.join(RECOVERY_CHECKOUT),
            identity: None,
            directory_identity: None,
            snapshot: None,
        });
        write_merge_cleanup_journal(staging, &record, true)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        std::fs::create_dir(&directory)
            .and_then(|()| sync_cleanup_directory(parent))
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        after_directory_created(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let metadata = std::fs::symlink_metadata(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let backup = record.backup.as_mut().ok_or_else(|| Error::Git {
            operation: OPERATION,
            detail: OPERATION_ACTIVE.to_owned(),
        })?;
        backup.directory_identity = Some((metadata.dev(), metadata.ino()));
        write_merge_cleanup_journal(staging, &record, true)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        directory
    };
    #[cfg(not(unix))]
    let directory = {
        let directory = tempfile::Builder::new()
            .prefix(STAGING_PREFIX)
            .tempdir_in(parent)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
            .keep();
        after_directory_created(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        directory
    };
    let recovery = directory.join(RECOVERY_CHECKOUT);
    match link_checkout(staged, &recovery) {
        Ok(entries) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;

                let staging = staged.parent().ok_or_else(|| Error::Git {
                    operation: OPERATION,
                    detail: OPERATION_ACTIVE.to_owned(),
                })?;
                let journal_path = merge_cleanup_journal_path(staging).map_err(|error| {
                    Error::Git { operation: OPERATION, detail: error.to_string() }
                })?;
                let mut record = read_merge_cleanup_journal(&journal_path).map_err(|error| {
                    Error::Git { operation: OPERATION, detail: error.to_string() }
                })?;
                let backup = record.backup.as_mut().ok_or_else(|| Error::Git {
                    operation: OPERATION,
                    detail: OPERATION_ACTIVE.to_owned(),
                })?;
                let metadata = std::fs::symlink_metadata(&recovery).map_err(|error| {
                    Error::Git { operation: OPERATION, detail: error.to_string() }
                })?;
                backup.identity = Some((metadata.dev(), metadata.ino()));
                backup.snapshot = Some(
                    record_staged_checkout_snapshot(
                        &directory,
                        RECOVERY_CHECKOUT,
                        backup.directory_identity.ok_or_else(|| Error::Git {
                            operation: OPERATION,
                            detail: OPERATION_ACTIVE.to_owned(),
                        })?,
                        (metadata.dev(), metadata.ino()),
                    )
                    .map_err(|error| Error::Git {
                        operation: OPERATION,
                        detail: error.to_string(),
                    })?,
                );
                write_merge_cleanup_journal(staging, &record, true).map_err(|error| {
                    Error::Git { operation: OPERATION, detail: error.to_string() }
                })?;
            }
            Ok((recovery, entries))
        }
        Err(error) => {
            std::fs::remove_dir_all(&directory).map_err(|cleanup_error| Error::Git {
                operation: OPERATION,
                detail: format!("{error}; recovery cleanup failed: {cleanup_error}"),
            })?;
            Err(error)
        }
    }
}

#[cfg(unix)]
pub fn move_merge_cleanup_recovery_with(
    staged: &std::path::Path,
    backup: &std::path::Path,
    mut after_phase: impl FnMut(MergeCleanupMovePhase, &std::path::Path) -> std::io::Result<()>,
) -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;

    let staging = staged.parent().ok_or_else(|| invalid_cleanup(staged, cleanup_check::PARENT))?;
    let record_path = merge_cleanup_journal_path(staging)?;
    let mut record = read_merge_cleanup_journal(&record_path)?;
    let backup_staging =
        backup.parent().ok_or_else(|| invalid_cleanup(backup, cleanup_check::PARENT))?;
    let backup_metadata = std::fs::symlink_metadata(backup)
        .map_err(|error| cleanup_step(backup, cleanup_check::METADATA, error))?;
    let backup_staging_metadata = std::fs::symlink_metadata(backup_staging)
        .map_err(|error| cleanup_step(backup_staging, cleanup_check::METADATA, error))?;
    validate_cleanup(record.staging == staging, &record_path, cleanup_check::STAGING)?;
    validate_cleanup(backup_metadata.is_dir(), backup, cleanup_check::DIRECTORY)?;
    validate_cleanup(backup_staging_metadata.is_dir(), backup_staging, cleanup_check::DIRECTORY)?;
    validate_cleanup(
        backup_staging.parent() == staging.parent(),
        backup_staging,
        cleanup_check::ROOT,
    )?;
    record.backup = Some(MergeCleanupBackupRecord {
        path: backup.to_path_buf(),
        identity: Some((backup_metadata.dev(), backup_metadata.ino())),
        directory_identity: Some((backup_staging_metadata.dev(), backup_staging_metadata.ino())),
        snapshot: Some(record_staged_checkout_snapshot(
            backup_staging,
            RECOVERY_CHECKOUT,
            (backup_staging_metadata.dev(), backup_staging_metadata.ino()),
            (backup_metadata.dev(), backup_metadata.ino()),
        )?),
    });
    write_merge_cleanup_journal(staging, &record, true)?;
    sync_cleanup_directory(staging)?;
    after_phase(MergeCleanupMovePhase::RecoveryRecorded, staging)?;
    let recovery = staging.join(RECOVERY_CHECKOUT);
    rename_cleanup_checkout(staged, &recovery)?;
    after_phase(MergeCleanupMovePhase::RecoveryMoved, staging)?;
    Ok(recovery)
}

#[cfg(unix)]
pub fn remove_merge_cleanup_snapshot_with(
    recovery: &std::path::Path,
    backup: Option<&std::path::Path>,
    entries: &[SnapshotEntry],
    after_phase: impl FnMut(SnapshotRemovalPhase, &std::path::Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let directory = recovery.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let backup = backup
        .map(|path| -> std::io::Result<MergeCleanupBackupRecord> {
            let staging = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
            let metadata = std::fs::symlink_metadata(path)
                .map_err(|error| cleanup_step(path, cleanup_check::METADATA, error))?;
            let staging_metadata = std::fs::symlink_metadata(staging)
                .map_err(|error| cleanup_step(staging, cleanup_check::METADATA, error))?;
            validate_cleanup(metadata.is_dir(), path, cleanup_check::DIRECTORY)?;
            validate_cleanup(staging_metadata.is_dir(), staging, cleanup_check::DIRECTORY)?;
            Ok(MergeCleanupBackupRecord {
                path: path.to_path_buf(),
                identity: Some((metadata.dev(), metadata.ino())),
                directory_identity: Some((staging_metadata.dev(), staging_metadata.ino())),
                snapshot: None,
            })
        })
        .transpose()?;
    let journal_path = merge_cleanup_journal_path(directory)?;
    let mut record = read_merge_cleanup_journal(&journal_path)?;
    validate_cleanup(record.staging == directory, &journal_path, cleanup_check::STAGING)?;
    validate_cleanup(
        record.backup.as_ref().map(|value| &value.path) == backup.as_ref().map(|value| &value.path),
        &journal_path,
        cleanup_check::BACKUP_PATH,
    )?;
    validate_cleanup(record.quarantine.is_none(), &journal_path, cleanup_check::QUARANTINE_ABSENT)?;
    record.snapshot = Some(entries.to_vec());
    write_merge_cleanup_journal(directory, &record, true)?;
    remove_snapshot_directory_recorded_with(
        recovery,
        entries,
        |path, identity: StagedQuarantineIdentity| {
            let mut record = read_merge_cleanup_journal(&merge_cleanup_journal_path(directory)?)?;
            validate_cleanup(record.staging == directory, &journal_path, cleanup_check::STAGING)?;
            validate_cleanup(
                record.backup.as_ref().map(|value| &value.path)
                    == backup.as_ref().map(|value| &value.path),
                &journal_path,
                cleanup_check::BACKUP_PATH,
            )?;
            record.quarantine = Some(MergeCleanupQuarantine {
                path: path.to_path_buf(),
                staged: identity.staged,
                quarantine: identity.quarantine,
            });
            write_merge_cleanup_journal(directory, &record, true)
        },
        after_phase,
    )
}

#[cfg(unix)]
fn finish_merge_cleanup_stage(repo: &Repository, staging: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let journal = merge_cleanup_journal_path(staging)?;
    let record = read_merge_cleanup_journal(&journal)?;
    let common = merge_cleanup_identity(repo)?;
    validate_cleanup(record.repository_identity == common, &journal, cleanup_check::REPOSITORY)?;
    validate_cleanup(record.staging == staging, &journal, cleanup_check::STAGING)?;
    if let Some(backup) = &record.backup
        && backup.directory_identity.is_none()
    {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, cleanup_check::PARENT))?;
        let name = backup_staging
            .file_name()
            .ok_or_else(|| invalid_cleanup(backup_staging, cleanup_check::NAME))?;
        let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
        validate_cleanup(
            backup.identity.is_none(),
            &backup.path,
            cleanup_check::BACKUP_IDENTITY_ABSENT,
        )?;
        validate_cleanup(
            backup.snapshot.is_none(),
            &backup.path,
            cleanup_check::BACKUP_SNAPSHOT_ABSENT,
        )?;
        validate_cleanup(
            backup.path.file_name() == Some(std::ffi::OsStr::new(RECOVERY_CHECKOUT)),
            &backup.path,
            cleanup_check::BACKUP_NAME,
        )?;
        validate_cleanup(
            backup_staging.parent() == Some(root),
            backup_staging,
            cleanup_check::ROOT,
        )?;
        validate_cleanup(
            backup_staging != staging,
            backup_staging,
            cleanup_check::BACKUP_SEPARATE,
        )?;
        validate_cleanup(
            nonce.is_some_and(|bytes| {
                bytes.len() == STAGING_NONCE_BYTES * 2
                    && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
            }),
            backup_staging,
            cleanup_check::STAGING_NONCE,
        )?;
        validate_cleanup(
            merge_cleanup_metadata(&backup.path)?.is_none(),
            &backup.path,
            cleanup_check::BACKUP_ABSENT,
        )?;
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            validate_cleanup(metadata.is_dir(), backup_staging, cleanup_check::DIRECTORY)?;
            remove_unrecorded_merge_cleanup_staging(
                backup_staging,
                (metadata.dev(), metadata.ino()),
            )?;
        }
    }
    let pointer = merge_cleanup_pointer_path(&common, staging)?;
    if merge_cleanup_metadata(staging)?.is_some() {
        remove_unrecorded_merge_cleanup_staging(staging, record.staging_identity)?;
    }
    sync_cleanup_directory(root)?;
    std::fs::remove_file(&journal)
        .map_err(|error| cleanup_step(&journal, cleanup_check::FILE_REMOVAL, error))?;
    sync_cleanup_directory(root)?;
    remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    std::fs::remove_file(&pointer)
        .map_err(|error| cleanup_step(&pointer, cleanup_check::FILE_REMOVAL, error))?;
    sync_cleanup_directory(&common)?;
    remove_merge_cleanup_intent(&common, staging)
}

#[cfg(unix)]
fn remove_merge_cleanup_staging_root_if_empty(root: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_dir(root) {
        Ok(()) => sync_cleanup_directory(
            root.parent().ok_or_else(|| invalid_cleanup(root, cleanup_check::PARENT))?,
        ),
        Err(error)
            if error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                || error.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(())
        }
        Err(error) => Err(cleanup_step(root, cleanup_check::DIRECTORY_REMOVAL, error)),
    }
}

#[cfg(unix)]
fn remove_merge_cleanup_staging_root_after_replay(
    root: &std::path::Path,
    staging: &std::path::Path,
) -> std::io::Result<()> {
    remove_merge_cleanup_journal_temporaries(staging)?;
    remove_merge_cleanup_staging_root_if_empty(root)
}

#[cfg(unix)]
fn record_incomplete_merge_cleanup_backup(
    record: &mut MergeCleanupQuarantineRecord,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(backup) = &record.backup else {
        return Ok(());
    };
    match (backup.identity, backup.snapshot.as_ref()) {
        (Some(_), Some(_)) => return Ok(()),
        (None, None) => {}
        _ => return Err(invalid_cleanup(&backup.path, cleanup_check::BACKUP_STATE)),
    }
    let Some(backup_metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    validate_cleanup(backup_metadata.is_dir(), &backup.path, cleanup_check::DIRECTORY)?;
    let source = match &record.snapshot {
        Some(source) => std::borrow::Cow::Borrowed(source),
        None => {
            let checkout_parent = record
                .checkout
                .parent()
                .ok_or_else(|| invalid_cleanup(&record.checkout, cleanup_check::PARENT))?;
            let checkout_name = record
                .checkout
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .ok_or_else(|| invalid_cleanup(&record.checkout, cleanup_check::UTF8_NAME))?;
            let parent_metadata = std::fs::symlink_metadata(checkout_parent)
                .map_err(|error| cleanup_step(checkout_parent, cleanup_check::METADATA, error))?;
            validate_cleanup(parent_metadata.is_dir(), checkout_parent, cleanup_check::DIRECTORY)?;
            std::borrow::Cow::Owned(
                record_staged_checkout_snapshot(
                    checkout_parent,
                    checkout_name,
                    (parent_metadata.dev(), parent_metadata.ino()),
                    record.checkout_identity,
                )
                .map_err(|error| {
                    cleanup_step(&record.checkout, cleanup_check::SNAPSHOT_RECORDING, error)
                })?,
            )
        }
    };
    let backup_staging =
        backup.path.parent().ok_or_else(|| invalid_cleanup(&backup.path, cleanup_check::PARENT))?;
    let snapshot = record_staged_checkout_snapshot(
        backup_staging,
        RECOVERY_CHECKOUT,
        backup.directory_identity.ok_or_else(|| {
            invalid_cleanup(&backup.path, cleanup_check::BACKUP_DIRECTORY_IDENTITY)
        })?,
        (backup_metadata.dev(), backup_metadata.ino()),
    )
    .map_err(|error| cleanup_step(&backup.path, cleanup_check::SNAPSHOT_RECORDING, error))?;
    let source_entries = source
        .iter()
        .map(|entry| (entry.relative.clone(), std::mem::discriminant(&entry.kind)))
        .collect::<std::collections::BTreeMap<_, _>>();
    for entry in &snapshot {
        validate_cleanup(
            source_entries.get(&entry.relative) == Some(&std::mem::discriminant(&entry.kind)),
            &backup.path.join(&entry.relative),
            cleanup_check::BACKUP_SNAPSHOT_ENTRY,
        )?;
    }
    let backup = record
        .backup
        .as_mut()
        .ok_or_else(|| invalid_cleanup(&record.staging, cleanup_check::BACKUP_PRESENT))?;
    backup.identity = Some((backup_metadata.dev(), backup_metadata.ino()));
    backup.snapshot = Some(snapshot);
    write_merge_cleanup_journal(&record.staging, record, true)
}

#[cfg(unix)]
fn validate_merge_cleanup_scope(
    repo: &Repository,
    root: &std::path::Path,
    journal: &std::path::Path,
    pointer: &MergeCleanupJournalPointer,
    record: &MergeCleanupQuarantineRecord,
) -> std::io::Result<PendingMergeCleanupScope> {
    use std::os::unix::ffi::OsStrExt;

    let staging = record.staging.clone();
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, cleanup_check::PARENT))?;
    let staging_name =
        staging.file_name().ok_or_else(|| invalid_cleanup(&staging, cleanup_check::NAME))?;
    validate_cleanup(
        record.repository_identity == merge_cleanup_identity(repo)?,
        journal,
        cleanup_check::REPOSITORY,
    )?;
    validate_cleanup(record.staging == pointer.staging, journal, cleanup_check::STAGING)?;
    validate_cleanup(
        record.staging_identity == pointer.staging_identity,
        journal,
        cleanup_check::POINTER_JOURNAL_IDENTITY,
    )?;
    validate_cleanup(staging.parent() == Some(root), &staging, cleanup_check::ROOT)?;
    validate_cleanup(
        staging_name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        &staging,
        cleanup_check::STAGING_PREFIX,
    )?;
    validate_cleanup(
        merge_cleanup_journal_path(&staging)? == journal,
        journal,
        cleanup_check::JOURNAL_PATH,
    )?;
    validate_cleanup(
        record.checkout.parent() == Some(parent),
        &record.checkout,
        cleanup_check::CHECKOUT_PARENT,
    )?;
    validate_cleanup(record.checkout.file_name().is_some(), &record.checkout, cleanup_check::NAME)?;
    validate_cleanup(
        record.branch_ref.starts_with(LOCAL_BRANCH_REF_PREFIX)
            && git2::Reference::is_valid_name(&record.branch_ref),
        journal,
        cleanup_check::LOCAL_BRANCH,
    )?;
    Ok(PendingMergeCleanupScope {
        validated: true,
        checkout: Some(record.checkout.clone()),
        branch_ref: Some(record.branch_ref.clone()),
        ..Default::default()
    })
}

#[cfg(unix)]
fn validate_merge_cleanup_directories(
    record: &MergeCleanupQuarantineRecord,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    if let Some(metadata) = merge_cleanup_metadata(&record.staging)? {
        validate_cleanup(metadata.is_dir(), &record.staging, cleanup_check::DIRECTORY)?;
        validate_cleanup(
            (metadata.dev(), metadata.ino()) == record.staging_identity,
            &record.staging,
            cleanup_check::STAGING_IDENTITY,
        )?;
    }
    if let Some(metadata) = merge_cleanup_metadata(&record.checkout)? {
        validate_cleanup(metadata.is_dir(), &record.checkout, cleanup_check::DIRECTORY)?;
        let identity = (metadata.dev(), metadata.ino());
        validate_cleanup(
            identity == record.checkout_identity
                || record.backup.as_ref().is_some_and(|backup| backup.identity == Some(identity)),
            &record.checkout,
            cleanup_check::CHECKOUT_IDENTITY,
        )?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_guarded_checkout(
    path: &std::path::Path,
    identity: (u64, u64),
    snapshot: &[SnapshotEntry],
) -> std::io::Result<()> {
    let mut ordered = snapshot.to_vec();
    ordered.sort_by_key(|entry| entry.relative == std::path::Path::new(CHECKOUT_GITLINK));
    remove_recorded_snapshot_directory(path, identity, &ordered)
        .map_err(|error| cleanup_step(path, cleanup_check::SNAPSHOT_REMOVAL, error))
}

#[cfg(unix)]
enum ReplayDestination {
    Staged,
    RestoredBackup((u64, u64)),
}

#[cfg(unix)]
impl ReplayDestination {
    fn expected_identity(&self, checkout_identity: (u64, u64)) -> (u64, u64) {
        match self {
            Self::Staged => checkout_identity,
            Self::RestoredBackup(identity) => *identity,
        }
    }
}

#[cfg(unix)]
fn replay_destination(
    backup: Option<&MergeCleanupBackupRecord>,
    checkout: &std::path::Path,
) -> std::io::Result<ReplayDestination> {
    use std::os::unix::fs::MetadataExt;

    let Some(backup) = backup else {
        return Ok(ReplayDestination::Staged);
    };
    let Some(identity) = backup.identity else {
        return Ok(ReplayDestination::Staged);
    };
    if merge_cleanup_metadata(&backup.path)?.is_some() {
        return Ok(ReplayDestination::Staged);
    }
    let restored = merge_cleanup_metadata(checkout)?
        .is_some_and(|metadata| metadata.is_dir() && (metadata.dev(), metadata.ino()) == identity);
    Ok(if restored {
        ReplayDestination::RestoredBackup(identity)
    } else {
        ReplayDestination::Staged
    })
}

#[cfg(unix)]
fn replay_merge_cleanup_record(
    repo: &Repository,
    root: &std::path::Path,
    journal: &std::path::Path,
    pointer: &MergeCleanupJournalPointer,
    scope: &mut PendingMergeCleanupScope,
) -> std::io::Result<()> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let mut record = read_merge_cleanup_journal(journal)?;
    validate_cleanup(record.version == QUARANTINE_RECORD_VERSION, journal, cleanup_check::VERSION)?;
    let mut validated_scope = validate_merge_cleanup_scope(repo, root, journal, pointer, &record)?;
    validate_merge_cleanup_directories(&record)?;
    let staging = record.staging.clone();
    if let Some(backup) = &record.backup {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, cleanup_check::PARENT))?;
        validate_cleanup(
            backup.path.file_name() == Some(OsStr::new(RECOVERY_CHECKOUT)),
            &backup.path,
            cleanup_check::BACKUP_NAME,
        )?;
        validate_cleanup(
            backup_staging.parent() == Some(root),
            backup_staging,
            cleanup_check::ROOT,
        )?;
        validate_cleanup(
            backup_staging != staging.as_path(),
            backup_staging,
            cleanup_check::BACKUP_SEPARATE,
        )?;
        validate_cleanup(
            backup_staging
                .file_name()
                .is_some_and(|name| name.as_bytes().starts_with(STAGING_PREFIX.as_bytes())),
            backup_staging,
            cleanup_check::STAGING_PREFIX,
        )?;
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            validate_cleanup(metadata.is_dir(), backup_staging, cleanup_check::DIRECTORY)?;
            if let Some(identity) = backup.directory_identity {
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    backup_staging,
                    cleanup_check::BACKUP_DIRECTORY_MATCH,
                )?;
            }
        }
        if backup.directory_identity.is_none() {
            validate_cleanup(
                backup.identity.is_none(),
                &backup.path,
                cleanup_check::BACKUP_IDENTITY_ABSENT,
            )?;
            validate_cleanup(
                backup.snapshot.is_none(),
                &backup.path,
                cleanup_check::BACKUP_SNAPSHOT_ABSENT,
            )?;
            validate_cleanup(
                merge_cleanup_metadata(&backup.path)?.is_none(),
                &backup.path,
                cleanup_check::BACKUP_ABSENT,
            )?;
        } else if let Some(metadata) = merge_cleanup_metadata(&backup.path)? {
            validate_cleanup(metadata.is_dir(), &backup.path, cleanup_check::DIRECTORY)?;
            if let Some(identity) = backup.identity {
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &backup.path,
                    cleanup_check::CHECKOUT_IDENTITY,
                )?;
            }
        }
    }
    if let Some(quarantine) = &record.quarantine {
        validate_cleanup(
            quarantine.path.parent() == Some(staging.as_path()),
            &quarantine.path,
            cleanup_check::QUARANTINE_PARENT,
        )?;
        validate_cleanup(
            quarantine.path.file_name().is_some_and(|name| {
                name.as_bytes().starts_with(
                    crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX.as_bytes(),
                )
            }),
            &quarantine.path,
            cleanup_check::QUARANTINE_PREFIX,
        )?;
        validate_cleanup(
            quarantine.staged == record.checkout_identity,
            &quarantine.path,
            cleanup_check::QUARANTINE_IDENTITY,
        )?;
    }
    let staged = staging.join(STAGED_CHECKOUT);
    let recovery = staging.join(RECOVERY_CHECKOUT);
    let branch_exists = match repo.find_reference(&record.branch_ref) {
        Ok(_) => true,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => {
            return Err(cleanup_step(
                journal,
                cleanup_check::BRANCH_LOOKUP,
                std::io::Error::other(error),
            ));
        }
    };
    let restores_checkout = branch_exists
        || match &record.quarantine {
            Some(quarantine) => {
                quarantine.quarantine
                    == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
            }
            None => {
                checkout_registered(repo, &record.checkout)?
                    || cleanup_record_orphaned(repo, &record)?
            }
        };
    if restores_checkout {
        bind_merge_cleanup_scope(repo, &record, &mut validated_scope)?;
        validate_cleanup(
            validated_scope.branch_ref.as_deref() == Some(record.branch_ref.as_str())
                || validated_scope.claimed_branch_ref.as_deref()
                    == Some(record.branch_ref.as_str()),
            journal,
            cleanup_check::BRANCH_IDENTITY,
        )?;
    } else if let Some(backup) = &record.backup {
        validate_cleanup(
            clear_finder_metadata_destination(&record.checkout)?,
            &record.checkout,
            cleanup_check::CHECKOUT_ABSENT,
        )?;
        validate_pruned_merge_cleanup_backup(repo, backup)?;
    }
    if let Some(quarantine) = &record.quarantine
        && quarantine.quarantine == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
    {
        validate_cleanup(record.snapshot.is_some(), journal, cleanup_check::SNAPSHOT_PRESENT)?;
        let reconciled = crate::staged_directory_removal::reconcile_pending_quarantine(
            &recovery,
            &quarantine.path,
            record.checkout_identity,
            false,
        )
        .map_err(|error| cleanup_step(&quarantine.path, cleanup_check::QUARANTINE_STAGED, error))?;
        validate_cleanup(
            matches!(reconciled, QuarantineReconciliation::Staged),
            &quarantine.path,
            cleanup_check::QUARANTINE_STAGED,
        )?;
        record.quarantine = None;
        write_merge_cleanup_journal(&staging, &record, true)?;
    }
    *scope = validated_scope;
    if record.quarantine.is_some()
        && let Some(metadata) = merge_cleanup_metadata(&recovery)?
    {
        validate_cleanup(
            metadata.is_dir() && (metadata.dev(), metadata.ino()) == record.checkout_identity,
            &recovery,
            cleanup_check::CHECKOUT_IDENTITY,
        )?;
    }
    if branch_exists && let (Some(backup), Some(_)) = (&record.backup, &record.quarantine) {
        let identity = backup
            .identity
            .ok_or_else(|| invalid_cleanup(&backup.path, cleanup_check::BACKUP_IDENTITY))?;
        match merge_cleanup_metadata(&record.checkout)? {
            Some(metadata) => {
                validate_cleanup(metadata.is_dir(), &record.checkout, cleanup_check::DIRECTORY)?;
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &record.checkout,
                    cleanup_check::CHECKOUT_IDENTITY,
                )?;
            }
            None => {
                let metadata = merge_cleanup_metadata(&backup.path)?.ok_or_else(|| {
                    invalid_cleanup(&backup.path, cleanup_check::CHECKOUT_PRESENT)
                })?;
                validate_cleanup(metadata.is_dir(), &backup.path, cleanup_check::DIRECTORY)?;
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &backup.path,
                    cleanup_check::CHECKOUT_IDENTITY,
                )?;
                rename_cleanup_checkout(&backup.path, &record.checkout)?;
            }
        }
        restore_checkout_head(&record)?;
    }
    if let Some(quarantine) = &record.quarantine {
        validate_cleanup(
            merge_cleanup_metadata(&staged)?.is_none(),
            &staged,
            cleanup_check::STAGED_ABSENT,
        )?;
        let identity = StagedQuarantineIdentity {
            staged: quarantine.staged,
            quarantine: quarantine.quarantine,
            stage_token: None,
            sidecar: None,
            holder: None,
        };
        let snapshot = record
            .snapshot
            .as_deref()
            .ok_or_else(|| invalid_cleanup(&record.staging, cleanup_check::SNAPSHOT_PRESENT))?;
        match reconcile_recorded_snapshot_quarantine(
            &recovery,
            &quarantine.path,
            &identity,
            snapshot,
        )
        .map_err(|error| {
            let moved_root = quarantine.path.join(SNAPSHOT_ROOT_QUARANTINE_NAME);
            let search = ForeignEntrySearch {
                roots: &[recovery.as_path(), moved_root.as_path()],
                snapshot,
                quarantine: Some(quarantine.path.as_path()),
            };
            blocked_by_foreign_entry(
                &search,
                &quarantine.path,
                cleanup_check::QUARANTINE_REMOVED,
                error,
            )
        })? {
            QuarantineReconciliation::Removed => {}
            QuarantineReconciliation::Staged | QuarantineReconciliation::Unrecovered => {
                return Err(invalid_cleanup(&quarantine.path, cleanup_check::QUARANTINE_REMOVED));
            }
        }
    } else {
        let staged_metadata = merge_cleanup_metadata(&staged)?;
        let recovery_metadata = merge_cleanup_metadata(&recovery)?;
        let moved = if staged_metadata.is_some() {
            Some(&staged)
        } else if recovery_metadata.is_some() {
            Some(&recovery)
        } else {
            None
        };
        validate_cleanup(
            !(staged_metadata.is_some() && recovery_metadata.is_some()),
            &staging,
            cleanup_check::SINGLE_CHECKOUT,
        )?;
        let destination = replay_destination(record.backup.as_ref(), &record.checkout)?;
        let finished =
            !restores_checkout || matches!(destination, ReplayDestination::RestoredBackup(_));
        if let (Some(moved), true) = (moved, finished) {
            let snapshot = record
                .snapshot
                .as_deref()
                .ok_or_else(|| invalid_cleanup(&record.staging, cleanup_check::SNAPSHOT_PRESENT))?;
            remove_guarded_checkout(moved, record.checkout_identity, snapshot)?;
        } else if let Some(moved) = moved {
            let metadata = std::fs::symlink_metadata(moved)
                .map_err(|error| cleanup_step(moved, cleanup_check::METADATA, error))?;
            validate_cleanup(metadata.is_dir(), moved, cleanup_check::DIRECTORY)?;
            validate_cleanup(
                (metadata.dev(), metadata.ino()) == record.checkout_identity,
                moved,
                cleanup_check::CHECKOUT_IDENTITY,
            )?;
            validate_cleanup(
                clear_finder_metadata_destination(&record.checkout)?,
                &record.checkout,
                cleanup_check::CHECKOUT_ABSENT,
            )?;
            rename_cleanup_checkout(moved, &record.checkout)?;
        }
        if branch_exists {
            let metadata = merge_cleanup_metadata(&record.checkout)?.ok_or_else(|| {
                invalid_cleanup(&record.checkout, cleanup_check::CHECKOUT_PRESENT)
            })?;
            validate_cleanup(metadata.is_dir(), &record.checkout, cleanup_check::DIRECTORY)?;
            validate_cleanup(
                (metadata.dev(), metadata.ino())
                    == destination.expected_identity(record.checkout_identity),
                &record.checkout,
                cleanup_check::CHECKOUT_IDENTITY,
            )?;
            restore_checkout_head(&record)?;
        }
    }
    record_incomplete_merge_cleanup_backup(&mut record)?;
    if let Some(backup) = &record.backup {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, cleanup_check::PARENT))?;
        if merge_cleanup_metadata(backup_staging)?.is_some()
            && let Some(directory_identity) = backup.directory_identity
        {
            if merge_cleanup_metadata(&backup.path)?.is_some() {
                let snapshot = backup
                    .snapshot
                    .as_deref()
                    .ok_or_else(|| invalid_cleanup(&backup.path, cleanup_check::BACKUP_SNAPSHOT))?;
                remove_guarded_checkout(
                    &backup.path,
                    backup.identity.ok_or_else(|| {
                        invalid_cleanup(&backup.path, cleanup_check::BACKUP_IDENTITY)
                    })?,
                    snapshot,
                )?;
            }
            remove_unrecorded_merge_cleanup_staging(backup_staging, directory_identity)?;
        }
    }
    finish_merge_cleanup_stage(repo, &staging)
}

#[derive(Default)]
pub(crate) struct MergeCleanupRecovery {
    pub outcomes: Vec<shared_types::MergeCleanupRecoveryOutcome>,
    #[cfg(unix)]
    pending: Vec<(PendingMergeCleanupScope, Error)>,
}

#[cfg(unix)]
#[derive(Default)]
struct PendingMergeCleanupScope {
    validated: bool,
    named: bool,
    checkout: Option<std::path::PathBuf>,
    branch_ref: Option<String>,
    claimed_branch_ref: Option<String>,
}

#[cfg(unix)]
impl PendingMergeCleanupScope {
    fn names_only(&self) -> bool {
        !self.validated && !self.named
    }
}

#[cfg(unix)]
impl MergeCleanupRecovery {
    fn skipped(self, error: Error) -> MergeCleanup {
        MergeCleanup {
            branch_deleted: false,
            worktree_removed: None,
            skipped_reason: Some(error.to_string()),
            cleanup_recovery: self.outcomes,
        }
    }

    pub(crate) fn reserves_checkout(&self, checkout: &std::path::Path) -> bool {
        self.pending
            .iter()
            .any(|(scope, _)| scope.names_only() || scope.checkout.as_deref() == Some(checkout))
    }

    pub(crate) fn permits_unrelated_missing_detached_checkout(
        &self,
        checkout: &std::path::Path,
        branch_name: &str,
    ) -> bool {
        let mut matched = false;
        for (scope, _) in &self.pending {
            if !scope.validated {
                return false;
            }
            if scope.checkout.as_deref() != Some(checkout) {
                continue;
            }
            let Some(claimed) = scope
                .claimed_branch_ref
                .as_deref()
                .and_then(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
            else {
                return false;
            };
            if claimed == branch_name {
                return false;
            }
            matched = true;
        }
        matched
    }

    pub(crate) fn check_target(
        &self,
        repo: &Repository,
        checkout: Option<&std::path::Path>,
        branch_name: Option<&str>,
    ) -> Result<(), Error> {
        for (scope, error) in &self.pending {
            let same_checkout =
                checkout.is_some_and(|path| scope.checkout.as_deref() == Some(path));
            let same_branch = branch_name.is_some_and(|name| {
                [scope.branch_ref.as_deref(), scope.claimed_branch_ref.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX) == Some(name))
            });
            if same_checkout || same_branch {
                return Err(error.clone());
            }
            if scope.names_only() {
                let target_live =
                    crate::worktrees::cleanup_target_is_live(repo, checkout, branch_name);
                if !matches!(target_live, Ok(true)) {
                    return Err(error.clone());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn verifies_missing_checkout(
        &self,
        repo: &Repository,
        checkout: &std::path::Path,
        branch_name: &str,
    ) -> Result<bool, Error> {
        for (scope, error) in &self.pending {
            if !scope.validated
                || scope.checkout.as_deref() != Some(checkout)
                || scope.branch_ref.is_none()
            {
                continue;
            }
            let Error::MergeCleanupRecovery { path, .. } = error else {
                return Err(error.clone());
            };
            let Some(suffix) = path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .and_then(|name| name.strip_prefix(JOURNAL_POINTER_PREFIX))
            else {
                return Err(error.clone());
            };
            let common = merge_cleanup_identity(repo)
                .map_err(|source| cleanup_recovery_error(path, source))?;
            if path.parent() != Some(common.as_path()) || !suffix.ends_with(JOURNAL_SUFFIX) {
                return Err(error.clone());
            }
            let intent = common.join(format!("{STAGING_INTENT_PREFIX}{suffix}"));
            let DiscoveredCleanup::Scope(discovered) =
                discover_merge_cleanup_scope(repo, &common, &intent)
                    .map_err(|source| cleanup_recovery_error(&intent, source))?
            else {
                return Ok(false);
            };
            return Ok(discovered.validated
                && discovered.checkout.as_deref() == Some(checkout)
                && discovered.branch_ref == scope.branch_ref
                && discovered
                    .branch_ref
                    .as_deref()
                    .and_then(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
                    == Some(branch_name));
        }
        Ok(false)
    }

    fn record(
        &mut self,
        repo: &Repository,
        path: &std::path::Path,
        scope: PendingMergeCleanupScope,
        replay: std::io::Result<bool>,
    ) {
        use shared_types::{MergeCleanupRecoveryOutcome, StagedPathStatus};

        let (status, error_code, detail, recovery_command) = match replay {
            Ok(false) => return,
            Ok(true) => (StagedPathStatus::Completed, None, None, Vec::new()),
            Err(source) => {
                let abandonable = cleanup_replay_requires_abandonment(&source);
                let error = cleanup_recovery_error(path, source);
                let code = error.code().to_owned();
                let detail = error.to_string();
                self.pending.push((scope, error));
                let repository_path = match repo.workdir() {
                    Some(path) => path,
                    None => repo.commondir(),
                };
                let mut recovery_command = vec![
                    RECOVERY_EXECUTABLE.to_owned(),
                    RECOVERY_REPOSITORY_FLAG.to_owned(),
                    repository_path.to_string_lossy().into_owned(),
                    RECOVERY_WORKTREE_COMMAND.to_owned(),
                    RECOVERY_PRUNE_COMMAND.to_owned(),
                ];
                if abandonable {
                    recovery_command.extend([
                        RECOVERY_ABANDON_FLAG.to_owned(),
                        path.to_string_lossy().into_owned(),
                    ]);
                }
                (StagedPathStatus::RequiresAttention, Some(code), Some(detail), recovery_command)
            }
        };
        self.outcomes.push(MergeCleanupRecoveryOutcome {
            path: path.to_string_lossy().into_owned(),
            status,
            error_code,
            detail,
            recovery_command,
        });
    }
}

#[cfg(unix)]
const RECOVERY_EXECUTABLE: &str = "gv";
#[cfg(unix)]
const RECOVERY_REPOSITORY_FLAG: &str = "--repo";
#[cfg(unix)]
const RECOVERY_WORKTREE_COMMAND: &str = "worktree";
#[cfg(unix)]
const RECOVERY_PRUNE_COMMAND: &str = "prune";
#[cfg(unix)]
const RECOVERY_ABANDON_FLAG: &str = "--abandon-cleanup";
#[cfg(unix)]
const ABANDONED_EXTENSION: &str = "abandoned";
#[cfg(unix)]
const RECOVERY_RETAINED: &str = "Replay abandoned; recovery copies kept";
const REGISTRATION_MISSING: &str = "cleanup checkout has no matching worktree registration";
#[cfg(unix)]
const CHECK_INTENT_PATH: &str = "intent path matches staging name";
#[cfg(unix)]
const CHECK_POINTER_PATH: &str = "pointer path matches staging name";
#[cfg(unix)]
const CHECK_STAGING_ROOT: &str = "staging root matches repository identity";
#[cfg(unix)]
const CHECK_ORPHAN_JOURNAL: &str = "journal has a published pointer";

#[cfg(unix)]
fn cleanup_replay_requires_abandonment(source: &std::io::Error) -> bool {
    cause_requires_abandonment(source.get_ref().map(|error| error as _))
}

#[cfg(unix)]
fn cause_requires_abandonment(mut cause: Option<&(dyn std::error::Error + 'static)>) -> bool {
    while let Some(error) = cause {
        if let Some(Error::MergeCleanupDiscovery { discovery, .. }) = error.downcast_ref::<Error>()
            && cause_requires_abandonment(Some(discovery))
        {
            return true;
        }
        if matches!(
            error.downcast_ref::<Error>(),
            Some(Error::MergeCleanupEntryChanged { .. })
                | Some(Error::MergeCleanupValidation {
                    check: REGISTRATION_MISSING
                        | cleanup_check::CHECKOUT_IDENTITY
                        | cleanup_check::BACKUP_DIRECTORY_MATCH
                        | cleanup_check::STAGING_IDENTITY,
                    ..
                })
        ) {
            return true;
        }
        cause = error.source();
    }
    false
}

#[cfg(unix)]
fn cleanup_recovery_error(path: &std::path::Path, source: std::io::Error) -> Error {
    Error::MergeCleanupRecovery {
        path: path.to_path_buf(),
        check: cleanup_check::REPLAY,
        source: source.into(),
    }
}

#[cfg(unix)]
fn read_validated_merge_cleanup_intent(
    repo: &Repository,
    common: &std::path::Path,
    path: &std::path::Path,
) -> std::io::Result<MergeCleanupStagingIntent> {
    let intent = read_merge_cleanup_intent(path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, cleanup_check::PARENT))?;
    validate_cleanup(intent.version == QUARANTINE_RECORD_VERSION, path, cleanup_check::VERSION)?;
    validate_cleanup(
        intent.repository_identity.as_path() == common,
        path,
        cleanup_check::REPOSITORY,
    )?;
    validate_cleanup(merge_cleanup_intent_path(common, staging)? == path, path, CHECK_INTENT_PATH)?;
    validate_cleanup(merge_cleanup_staging_root(repo, parent)? == root, root, CHECK_STAGING_ROOT)?;
    merge_cleanup_journal_temporary_prefix(staging)?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, cleanup_check::DIRECTORY)?;
    }
    Ok(intent)
}

#[cfg(unix)]
fn replay_merge_cleanup_staging_intent(
    repo: &Repository,
    common: &std::path::Path,
    path: &std::path::Path,
) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let intent = read_validated_merge_cleanup_intent(repo, common, path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    if merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_some() {
        return Ok(false);
    }
    let journal = merge_cleanup_journal_path(staging)?;
    validate_cleanup(merge_cleanup_metadata(&journal)?.is_none(), &journal, CHECK_ORPHAN_JOURNAL)?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, cleanup_check::DIRECTORY)?;
    }
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, cleanup_check::DIRECTORY)?;
        remove_unrecorded_merge_cleanup_staging(staging, (metadata.dev(), metadata.ino()))?;
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    remove_merge_cleanup_intent(common, staging)?;
    Ok(true)
}

#[cfg(unix)]
fn validate_merge_cleanup_pointer<'a>(
    repo: &Repository,
    common: &std::path::Path,
    path: &std::path::Path,
    pointer: &'a MergeCleanupJournalPointer,
) -> std::io::Result<&'a std::path::Path> {
    let staging = &pointer.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, cleanup_check::PARENT))?;
    validate_cleanup(pointer.version == QUARANTINE_RECORD_VERSION, path, cleanup_check::VERSION)?;
    validate_cleanup(
        pointer.repository_identity.as_path() == common,
        path,
        cleanup_check::REPOSITORY,
    )?;
    validate_cleanup(
        merge_cleanup_pointer_path(common, staging)? == path,
        path,
        CHECK_POINTER_PATH,
    )?;
    validate_cleanup(merge_cleanup_staging_root(repo, parent)? == root, root, CHECK_STAGING_ROOT)?;
    merge_cleanup_journal_temporary_prefix(staging)?;
    Ok(root)
}

#[cfg(unix)]
fn replay_merge_cleanup_pointer(
    repo: &Repository,
    common: &std::path::Path,
    path: &std::path::Path,
    scope: &mut PendingMergeCleanupScope,
    outcomes: &mut Vec<shared_types::MergeCleanupRecoveryOutcome>,
) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let pointer = read_merge_cleanup_pointer(path)?;
    let staging = &pointer.staging;
    let root = validate_merge_cleanup_pointer(repo, common, path, &pointer)?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, cleanup_check::DIRECTORY)?;
    }
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal.with_extension(ABANDONED_EXTENSION))?.is_some() {
        outcomes.push(abandon_merge_cleanup_record(repo, path)?);
        return Ok(false);
    }
    if merge_cleanup_metadata(&journal)?.is_some() {
        replay_merge_cleanup_record(repo, root, &journal, &pointer, scope)?;
        return Ok(true);
    }
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, cleanup_check::DIRECTORY)?;
        validate_cleanup(
            (metadata.dev(), metadata.ino()) == pointer.staging_identity,
            staging,
            cleanup_check::STAGING_IDENTITY,
        )?;
        remove_unrecorded_merge_cleanup_staging(staging, pointer.staging_identity)?;
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    std::fs::remove_file(path)
        .map_err(|error| cleanup_step(path, cleanup_check::FILE_REMOVAL, error))?;
    sync_cleanup_directory(common)?;
    remove_merge_cleanup_intent(common, staging)?;
    Ok(true)
}

#[cfg(unix)]
fn checkout_registered(repo: &Repository, checkout: &std::path::Path) -> std::io::Result<bool> {
    Ok(find_registration(repo, checkout).map_err(std::io::Error::other)?.is_some())
}

#[cfg(unix)]
fn bind_merge_cleanup_scope(
    repo: &Repository,
    record: &MergeCleanupQuarantineRecord,
    scope: &mut PendingMergeCleanupScope,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let checkout = record
        .checkout
        .to_str()
        .ok_or_else(|| invalid_cleanup(&record.checkout, cleanup_check::REGISTRATION))?;
    if cleanup_record_orphaned(repo, record)? {
        return Err(invalid_cleanup(&record.checkout, cleanup_check::ORPHANED));
    }
    let registration = registered_worktree(repo, checkout).map_err(|error| {
        cleanup_step(&record.checkout, cleanup_check::REGISTRATION, std::io::Error::other(error))
    })?;
    let name = registration
        .name()
        .map_err(|error| {
            cleanup_step(
                &record.checkout,
                cleanup_check::REGISTRATION,
                std::io::Error::other(error),
            )
        })?
        .ok_or_else(|| invalid_cleanup(&record.checkout, cleanup_check::REGISTRATION))?;
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
    let metadata = merge_cleanup_metadata(&admin)?
        .ok_or_else(|| invalid_cleanup(&admin, cleanup_check::REGISTRATION))?;
    validate_cleanup(metadata.is_dir(), &admin, cleanup_check::REGISTRATION)?;
    let admin_link = admin.join(WORKTREE_ADMIN_GITDIR);
    let metadata = merge_cleanup_metadata(&admin_link)?
        .ok_or_else(|| invalid_cleanup(&admin_link, cleanup_check::REGISTRATION))?;
    validate_cleanup(metadata.is_file(), &admin_link, cleanup_check::REGISTRATION)?;
    let reservation_reference =
        crate::checkout_reservations::head_reference(repo.commondir(), name).map_err(|error| {
            cleanup_step(
                &admin.join(HEAD_REFERENCE),
                cleanup_check::BRANCH_IDENTITY,
                std::io::Error::other(error),
            )
        })?;
    let candidates = [
        record.checkout.clone(),
        record.staging.join(STAGED_CHECKOUT),
        record.staging.join(RECOVERY_CHECKOUT),
    ];
    for candidate in
        candidates.into_iter().chain(record.backup.iter().map(|backup| backup.path.clone()))
    {
        let Some(metadata) = merge_cleanup_metadata(&candidate)? else {
            continue;
        };
        let identity = (metadata.dev(), metadata.ino());
        let owned = identity == record.checkout_identity
            || record.backup.as_ref().is_some_and(|backup| {
                (candidate == record.checkout || candidate == backup.path)
                    && backup.identity == Some(identity)
            });
        if !metadata.is_dir() || !owned {
            continue;
        }
        let gitlink = candidate.join(CHECKOUT_GITLINK);
        let metadata = merge_cleanup_metadata(&gitlink)?
            .ok_or_else(|| invalid_cleanup(&gitlink, cleanup_check::GITLINK))?;
        validate_cleanup(metadata.is_file(), &gitlink, cleanup_check::GITLINK)?;
        let linked = open_repository_path(&candidate).map_err(|error| {
            cleanup_step(&gitlink, cleanup_check::GITLINK, std::io::Error::other(error))
        })?;
        let actual_admin = linked
            .path()
            .canonicalize()
            .map_err(|error| cleanup_step(linked.path(), cleanup_check::CANONICALIZE, error))?;
        let expected_admin = admin
            .canonicalize()
            .map_err(|error| cleanup_step(&admin, cleanup_check::CANONICALIZE, error))?;
        validate_cleanup(actual_admin == expected_admin, &gitlink, cleanup_check::GITLINK)?;
        validate_cleanup(
            merge_cleanup_identity(&linked)? == merge_cleanup_identity(repo)?,
            &gitlink,
            cleanup_check::REPOSITORY,
        )?;
        let head = linked.head().map_err(|error| {
            cleanup_step(&admin, cleanup_check::BRANCH_IDENTITY, std::io::Error::other(error))
        })?;
        scope.branch_ref = if head.is_branch() {
            let branch = head.name().map_err(|error| {
                cleanup_step(&admin, cleanup_check::BRANCH_IDENTITY, std::io::Error::other(error))
            })?;
            validate_cleanup(
                branch == record.branch_ref && reservation_reference.as_deref() == Some(branch),
                &admin,
                cleanup_check::BRANCH_IDENTITY,
            )?;
            Some(branch.to_owned())
        } else {
            validate_cleanup(
                reservation_reference.is_none(),
                &admin,
                cleanup_check::BRANCH_IDENTITY,
            )?;
            let branch = repo.find_reference(&record.branch_ref).map_err(|error| {
                cleanup_step(&admin, cleanup_check::BRANCH_LOOKUP, std::io::Error::other(error))
            })?;
            let target = head
                .target()
                .ok_or_else(|| invalid_cleanup(&admin, cleanup_check::BRANCH_IDENTITY))?;
            validate_cleanup(
                branch.target() == Some(target),
                &admin,
                cleanup_check::BRANCH_IDENTITY,
            )?;
            let branch_name = record
                .branch_ref
                .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
                .ok_or_else(|| invalid_cleanup(&admin, cleanup_check::DETACH_PROVENANCE))?;
            let reflog = linked.reflog(HEAD_REFERENCE).map_err(|error| {
                cleanup_step(&admin, cleanup_check::DETACH_PROVENANCE, std::io::Error::other(error))
            })?;
            let detach = reflog
                .get(0)
                .ok_or_else(|| invalid_cleanup(&admin, cleanup_check::DETACH_PROVENANCE))?;
            let expected = format!(
                "{HEAD_DETACH_REFLOG_PREFIX}{branch_name}{HEAD_DETACH_REFLOG_SEPARATOR}{target}"
            );
            validate_cleanup(
                detach.id_old() == target
                    && detach.id_new() == target
                    && detach.message_bytes() == Some(expected.as_bytes()),
                &admin,
                cleanup_check::DETACH_PROVENANCE,
            )?;
            scope.claimed_branch_ref = Some(record.branch_ref.clone());
            None
        };
        return Ok(());
    }
    Err(invalid_cleanup(&record.checkout, cleanup_check::CHECKOUT_IDENTITY))
}

#[cfg(unix)]
fn validate_pruned_merge_cleanup_backup(
    repo: &Repository,
    backup: &MergeCleanupBackupRecord,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    validate_cleanup(metadata.is_dir(), &backup.path, cleanup_check::DIRECTORY)?;
    validate_cleanup(
        backup.identity == Some((metadata.dev(), metadata.ino())),
        &backup.path,
        cleanup_check::CHECKOUT_IDENTITY,
    )?;
    validate_pruned_cleanup_gitlink(repo, &backup.path)
}

#[cfg(unix)]
fn validate_pruned_cleanup_gitlink(
    repo: &Repository,
    checkout: &std::path::Path,
) -> std::io::Result<()> {
    let gitlink = checkout.join(CHECKOUT_GITLINK);
    if merge_cleanup_metadata(&gitlink)?.is_none() {
        return Ok(());
    }
    let bytes = read_merge_cleanup_bytes(&gitlink, MAX_GITLINK_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|error| {
        cleanup_step(&gitlink, cleanup_check::GITLINK, std::io::Error::other(error))
    })?;
    let target = text
        .trim_end_matches(['\r', '\n'])
        .strip_prefix(GITLINK_PREFIX)
        .ok_or_else(|| invalid_cleanup(&gitlink, cleanup_check::GITLINK))?;
    let admin = std::path::Path::new(target);
    validate_cleanup(
        admin.is_absolute()
            && admin.components().all(|component| {
                matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
            }),
        &gitlink,
        cleanup_check::GITLINK,
    )?;
    let parent = admin.parent().ok_or_else(|| invalid_cleanup(&gitlink, cleanup_check::GITLINK))?;
    let expected_parent = merge_cleanup_identity(repo)?.join(WORKTREE_ADMIN_DIRECTORY);
    let parent = parent
        .canonicalize()
        .map_err(|error| cleanup_step(parent, cleanup_check::CANONICALIZE, error))?;
    validate_cleanup(parent == expected_parent, &gitlink, cleanup_check::GITLINK)?;
    validate_cleanup(
        merge_cleanup_metadata(admin)?.is_none(),
        admin,
        cleanup_check::REGISTRATION_ABSENT,
    )
}

#[cfg(unix)]
fn is_prune_snapshot_name(name: &[u8]) -> bool {
    name.strip_prefix(STAGING_PREFIX.as_bytes()).is_some_and(|suffix| {
        suffix.len() == SNAPSHOT_DIRECTORY_SUFFIX_LENGTH
            && suffix.iter().all(u8::is_ascii_alphanumeric)
    })
}

#[cfg(unix)]
fn directories_match(left: &std::path::Path, right: &std::path::Path) -> std::io::Result<bool> {
    let mut pending = vec![(left.to_path_buf(), right.to_path_buf())];
    while let Some((left, right)) = pending.pop() {
        let mut names = std::fs::read_dir(&left)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut other = std::fs::read_dir(&right)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        names.sort();
        other.sort();
        if names != other {
            return Ok(false);
        }
        for name in names {
            let (left, right) = (left.join(&name), right.join(&name));
            let (left_metadata, right_metadata) =
                (std::fs::symlink_metadata(&left)?, std::fs::symlink_metadata(&right)?);
            if left_metadata.is_dir() && right_metadata.is_dir() {
                pending.push((left, right));
            } else if left_metadata.is_file() && right_metadata.is_file() {
                if std::fs::read(&left)? != std::fs::read(&right)? {
                    return Ok(false);
                }
            } else {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[cfg(unix)]
fn sweep_restored_prune_snapshot(
    common: &std::path::Path,
    snapshot: &std::path::Path,
) -> std::io::Result<bool> {
    let Some(metadata) = merge_cleanup_metadata(snapshot)? else {
        return Ok(true);
    };
    let saved = snapshot.join(ADMIN_SNAPSHOT);
    let single_saved_admin = metadata.is_dir()
        && std::fs::read_dir(snapshot)
            .map_err(|error| cleanup_step(snapshot, cleanup_check::DIRECTORY_READ, error))?
            .count()
            == 1
        && merge_cleanup_metadata(&saved)?.is_some_and(|saved| saved.is_dir());
    if !single_saved_admin {
        return Ok(false);
    }
    let admin_root = common.join(WORKTREE_ADMIN_DIRECTORY);
    let registered = match std::fs::read_dir(&admin_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(cleanup_step(&admin_root, cleanup_check::DIRECTORY_READ, error)),
    };
    for entry in registered {
        let admin = entry
            .map_err(|error| cleanup_step(&admin_root, cleanup_check::DIRECTORY_READ, error))?
            .path();
        let restored = std::fs::symlink_metadata(&admin).is_ok_and(|metadata| metadata.is_dir());
        if restored && directories_match(&saved, &admin)? {
            std::fs::remove_dir_all(snapshot)
                .map_err(|error| cleanup_step(snapshot, cleanup_check::STAGING_REMOVAL, error))?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
enum DiscoveredCleanup {
    Unpublished,
    Scope(PendingMergeCleanupScope),
    Orphaned(Box<MergeCleanupQuarantineRecord>),
    Blocked(PendingMergeCleanupScope, std::io::Error),
}

#[cfg(unix)]
fn cleanup_record_orphaned(
    repo: &Repository,
    record: &MergeCleanupQuarantineRecord,
) -> std::io::Result<bool> {
    if checkout_registered(repo, &record.checkout)? {
        return Ok(false);
    }
    let candidates = [
        record.checkout.clone(),
        record.staging.join(STAGED_CHECKOUT),
        record.staging.join(RECOVERY_CHECKOUT),
    ];
    for candidate in
        candidates.into_iter().chain(record.backup.iter().map(|backup| backup.path.clone()))
    {
        if merge_cleanup_metadata(&candidate)?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(unix)]
fn discard_orphaned_cleanup(
    common: &std::path::Path,
    record: &MergeCleanupQuarantineRecord,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let staging = &record.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, cleanup_check::DIRECTORY)?;
        remove_unrecorded_merge_cleanup_staging(staging, (metadata.dev(), metadata.ino()))?;
    }
    for path in [merge_cleanup_journal_path(staging)?, merge_cleanup_pointer_path(common, staging)?]
    {
        if merge_cleanup_metadata(&path)?.is_some() {
            std::fs::remove_file(&path)
                .map_err(|error| cleanup_step(&path, cleanup_check::FILE_REMOVAL, error))?;
        }
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    sync_cleanup_directory(common)?;
    remove_merge_cleanup_intent(common, staging)
}

#[cfg(unix)]
fn discover_merge_cleanup_scope(
    repo: &Repository,
    common: &std::path::Path,
    intent_path: &std::path::Path,
) -> std::io::Result<DiscoveredCleanup> {
    if merge_cleanup_metadata(intent_path)?.is_none() {
        return Ok(DiscoveredCleanup::Scope(PendingMergeCleanupScope::default()));
    }
    let intent = read_validated_merge_cleanup_intent(repo, common, intent_path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, cleanup_check::PARENT))?;
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal)?.is_none()
        && merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_none()
    {
        return Ok(DiscoveredCleanup::Unpublished);
    }
    let record = read_merge_cleanup_journal(&journal)?;
    let pointer = MergeCleanupJournalPointer {
        version: intent.version,
        repository_identity: intent.repository_identity,
        staging: staging.clone(),
        staging_identity: record.staging_identity,
    };
    let mut scope = validate_merge_cleanup_scope(repo, root, &journal, &pointer, &record)?;
    if let Err(source) = validate_merge_cleanup_directories(&record) {
        if !cleanup_replay_requires_abandonment(&source) {
            return Err(source);
        }
        scope.validated = false;
        scope.named = true;
        return Ok(DiscoveredCleanup::Blocked(scope, source));
    }
    if cleanup_record_orphaned(repo, &record)? {
        return Ok(DiscoveredCleanup::Orphaned(Box::new(record)));
    }
    if checkout_registered(repo, &record.checkout)? {
        bind_merge_cleanup_scope(repo, &record, &mut scope)?;
    } else {
        for checkout in [
            record.checkout.as_path(),
            &staging.join(STAGED_CHECKOUT),
            &staging.join(RECOVERY_CHECKOUT),
        ]
        .into_iter()
        .chain(record.backup.iter().map(|backup| backup.path.as_path()))
        {
            validate_pruned_cleanup_gitlink(repo, checkout)?;
        }
    }
    Ok(DiscoveredCleanup::Scope(scope))
}

#[cfg(unix)]
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct CleanupRecordPath {
    path: std::path::PathBuf,
    intent: Option<std::path::PathBuf>,
}

#[cfg(unix)]
type CleanupRecordPaths = (Vec<CleanupRecordPath>, Vec<std::path::PathBuf>);

#[cfg(unix)]
fn scan_merge_cleanup_records(common: &std::path::Path) -> Result<CleanupRecordPaths, Error> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let entries = std::fs::read_dir(common).map_err(|source| {
        cleanup_recovery_error(common, cleanup_step(common, cleanup_check::DIRECTORY_READ, source))
    })?;
    let mut paths = Vec::new();
    let mut stale_snapshots = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| {
            cleanup_recovery_error(
                common,
                cleanup_step(common, cleanup_check::DIRECTORY_READ, source),
            )
        })?;
        let name = entry.file_name();
        let bytes = name.as_bytes();
        if is_prune_snapshot_name(bytes) {
            stale_snapshots.push(entry.path());
            continue;
        }
        if bytes.ends_with(JOURNAL_SUFFIX.as_bytes()) {
            if bytes.starts_with(JOURNAL_POINTER_PREFIX.as_bytes()) {
                let suffix = &bytes[JOURNAL_POINTER_PREFIX.len()..];
                let mut intent_name = std::ffi::OsString::from(STAGING_INTENT_PREFIX);
                intent_name.push(std::ffi::OsString::from_vec(suffix.to_vec()));
                paths.push(CleanupRecordPath {
                    path: entry.path(),
                    intent: Some(common.join(intent_name)),
                });
            } else if bytes.starts_with(STAGING_INTENT_PREFIX.as_bytes()) {
                paths.push(CleanupRecordPath { path: entry.path(), intent: None });
            }
        }
    }
    let published_intents = paths
        .iter()
        .filter_map(|record| record.intent.clone())
        .collect::<std::collections::BTreeSet<_>>();
    paths.retain(|record| record.intent.is_some() || !published_intents.contains(&record.path));
    paths.sort();
    Ok((paths, stale_snapshots))
}

#[cfg(unix)]
pub(crate) fn replay_merge_cleanup_quarantines(
    repo: &Repository,
) -> Result<MergeCleanupRecovery, Error> {
    collect_merge_cleanup_recovery(repo, true)
}

#[cfg(unix)]
fn collect_merge_cleanup_recovery(
    repo: &Repository,
    replay_records: bool,
) -> Result<MergeCleanupRecovery, Error> {
    let common = merge_cleanup_identity(repo)
        .map_err(|source| cleanup_recovery_error(repo.commondir(), source))?;
    let (paths, stale_snapshots) = scan_merge_cleanup_records(&common)?;
    let mut recovery = MergeCleanupRecovery::default();
    for snapshot in stale_snapshots {
        let swept = match replay_records
            .then(|| sweep_restored_prune_snapshot(&common, &snapshot))
            .transpose()
        {
            Ok(Some(true)) => Ok(true),
            Ok(None | Some(false)) => {
                Err(invalid_cleanup(&snapshot, cleanup_check::SNAPSHOT_UNMATCHED))
            }
            Err(source) => Err(source),
        };
        let unblocking = PendingMergeCleanupScope { named: true, ..Default::default() };
        recovery.record(repo, &snapshot, unblocking, swept);
    }
    for record in paths {
        let path = &record.path;
        let intent_path = match &record.intent {
            Some(intent) => intent,
            None => path,
        };
        let mut scope = PendingMergeCleanupScope::default();
        let mut replay = (|| {
            if !replay_records {
                return Err(invalid_cleanup(path, cleanup_check::REPLAY));
            }
            if merge_cleanup_metadata(path)?.is_none() {
                return Ok(false);
            }
            match &record.intent {
                None => replay_merge_cleanup_staging_intent(repo, &common, path),
                Some(_) => replay_merge_cleanup_pointer(
                    repo,
                    &common,
                    path,
                    &mut scope,
                    &mut recovery.outcomes,
                ),
            }
        })();
        if replay.is_err() && !scope.validated {
            match discover_merge_cleanup_scope(repo, &common, intent_path) {
                Ok(DiscoveredCleanup::Unpublished) => {
                    if !replay_records {
                        continue;
                    }
                }
                Ok(DiscoveredCleanup::Scope(discovered)) => scope = discovered,
                Ok(DiscoveredCleanup::Blocked(discovered, source)) => {
                    scope = discovered;
                    if !replay_records {
                        replay = Err(source);
                    }
                }
                Ok(DiscoveredCleanup::Orphaned(record)) => {
                    replay = if replay_records {
                        discard_orphaned_cleanup(&common, &record).map(|()| true)
                    } else {
                        scope.named = true;
                        Err(invalid_cleanup(path, CHECK_ORPHAN_JOURNAL))
                    };
                }
                Err(source) if !replay_records => {
                    replay = Err(cleanup_step(intent_path, cleanup_check::SCOPE_DISCOVERY, source));
                }
                Err(source) => {
                    replay = replay.map_err(|replay| {
                        std::io::Error::new(
                            replay.kind(),
                            Error::MergeCleanupDiscovery {
                                replay: replay.into(),
                                discovery: cleanup_step(
                                    intent_path,
                                    cleanup_check::SCOPE_DISCOVERY,
                                    source,
                                )
                                .into(),
                            },
                        )
                    });
                }
            }
        }
        recovery.record(repo, path, scope, replay);
    }
    Ok(recovery)
}

fn remove_backup_checkout(backup: &std::path::Path) -> Result<(), Error> {
    let directory = backup
        .parent()
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() })?;
    std::fs::remove_dir_all(directory)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    #[cfg(unix)]
    remove_merge_cleanup_staging_root_if_empty(
        directory.parent().ok_or_else(|| Error::Git {
            operation: OPERATION,
            detail: OPERATION_ACTIVE.to_owned(),
        })?,
    )
    .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(())
}

fn restore_recovery_checkout(
    linked: &Repository,
    path: &str,
    recovery: &std::path::Path,
    branch_ref: &str,
) -> Result<(), Error> {
    clear_finder_metadata_destination(std::path::Path::new(path))
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    std::fs::rename(recovery, path)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    linked.set_head(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let directory = recovery
        .parent()
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() })?;
    std::fs::remove_dir(directory)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

struct PruneRecovery {
    registration: git2::Worktree,
    admin: std::path::PathBuf,
    snapshot: tempfile::TempDir,
}

fn registered_worktree(repo: &Repository, path: &str) -> Result<git2::Worktree, Error> {
    find_registration(repo, std::path::Path::new(path))?.ok_or_else(|| {
        Error::MergeCleanupValidation {
            path: std::path::PathBuf::from(path),
            check: REGISTRATION_MISSING,
        }
    })
}

fn find_registration(
    repo: &Repository,
    checkout: &std::path::Path,
) -> Result<Option<git2::Worktree>, Error> {
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    let mut aliases = Vec::new();
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let registration = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        if registration.path() == checkout {
            return Ok(Some(registration));
        }
        aliases.push(registration);
    }
    for registration in aliases {
        if names_same_checkout(registration.path(), checkout)? {
            return Ok(Some(registration));
        }
    }
    Ok(None)
}

fn names_same_checkout(
    registered: &std::path::Path,
    checkout: &std::path::Path,
) -> Result<bool, Error> {
    if registered.file_name() != checkout.file_name() {
        return Ok(false);
    }
    let (Some(registered), Some(checkout)) = (registered.parent(), checkout.parent()) else {
        return Ok(false);
    };
    Ok(match (resolved_directory(registered)?, resolved_directory(checkout)?) {
        (Some(registered), Some(checkout)) => registered == checkout,
        _ => false,
    })
}

fn resolved_directory(path: &std::path::Path) -> Result<Option<std::path::PathBuf>, Error> {
    match path.canonicalize() {
        Ok(resolved) => Ok(Some(resolved)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
}

fn preflight_admin_directory(admin: &std::path::Path, branch_name: &str) -> Result<(), Error> {
    let parent = admin.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let mut directories = vec![parent.to_path_buf(), admin.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let metadata = std::fs::symlink_metadata(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        if !metadata.is_dir() || metadata.permissions().readonly() || path_is_immutable(&metadata) {
            return Err(refused(branch_name, READ_ONLY_ADMIN));
        }
        if directory == parent {
            continue;
        }
        for entry in std::fs::read_dir(&directory)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        {
            let entry = entry
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            if path_is_immutable(&metadata) {
                return Err(refused(branch_name, READ_ONLY_ADMIN));
            }
            if metadata.is_dir() {
                directories.push(entry.path());
            }
        }
    }
    Ok(())
}

fn prepare_prune_recovery(
    repo: &Repository,
    registration: git2::Worktree,
    path: &str,
    branch_name: &str,
) -> Result<PruneRecovery, Error> {
    if registration.is_locked().map_err(|error| git_err(OPERATION, error))?
        != WorktreeLockStatus::Unlocked
    {
        return Err(Error::WorktreeRemoveLocked { worktree_path: path.to_owned() });
    }
    let name = registration
        .name()
        .map_err(|error| git_err(OPERATION, error))?
        .ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    if std::path::Path::new(name).components().count() != 1
        || !matches!(
            std::path::Path::new(name).components().next(),
            Some(std::path::Component::Normal(_))
        )
    {
        return Err(refused(branch_name, OPERATION_ACTIVE));
    }
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
    preflight_admin_directory(&admin, branch_name)?;
    let snapshot = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(repo.commondir())
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    link_checkout(&admin, &snapshot.path().join(ADMIN_SNAPSHOT))?;
    Ok(PruneRecovery { registration, admin, snapshot })
}

fn restore_pruned_admin(recovery: &PruneRecovery) -> Result<(), Error> {
    let partial = recovery.snapshot.path().join(PARTIAL_ADMIN);
    match std::fs::symlink_metadata(&recovery.admin) {
        Ok(_) => std::fs::rename(&recovery.admin, &partial)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
        }
    }
    link_checkout(&recovery.snapshot.path().join(ADMIN_SNAPSHOT), &recovery.admin)?;
    Ok(())
}

fn recreate_branch(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    branch_ref: &str,
    tip: Oid,
) -> Result<(), Error> {
    let zero =
        crate::validation::repository_zero_oid(repo).map_err(|error| git_err(OPERATION, error))?;
    let output = command(repo, environment)?
        .arg(UPDATE_REF)
        .arg(NO_DEREF)
        .arg(branch_ref)
        .arg(tip.to_string())
        .arg(zero.to_string())
        .output()
        .map_err(|error| spawn_error(OPERATION, &error))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(Error::Git {
            operation: OPERATION,
            detail: full_failure_detail(&output.stdout, &output.stderr),
        })
    }
}

pub fn validate_merge_cleanup_branch(
    repo_path: &str,
    revision: &str,
) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let name = match revision.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(name) => name,
        None => revision,
    };
    if name.is_empty() || name.starts_with("refs/") {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    let branch = repo.find_branch(name, BranchType::Local).map_err(|error| {
        if error.code() == ErrorCode::NotFound || error.code() == ErrorCode::InvalidSpec {
            refused(revision, NOT_LOCAL_BRANCH)
        } else {
            git_err(OPERATION, error)
        }
    })?;
    let branch_ref = branch.get().name().map_err(|error| git_err(OPERATION, error))?;
    if branch_ref != format!("{LOCAL_BRANCH_REF_PREFIX}{name}") {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    if head.name().map_err(|error| git_err(OPERATION, error))? == branch_ref {
        return Err(refused(name, CURRENT_BRANCH));
    }
    let tip = branch.get().peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
    if branch.get().target() != Some(tip.id()) {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    Ok(MergeCleanupCandidate { branch_name: name.to_owned(), tip_oid: tip.id().to_string() })
}

pub fn merge_cleanup_candidate(repo_path: &str) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let mut merge_head_text = String::new();
    std::fs::File::open(repo.path().join(MERGE_HEAD))
        .map_err(|error| Error::Validation { reason: error.to_string() })?
        .take(MAX_MERGE_HEAD_BYTES + 1)
        .read_to_string(&mut merge_head_text)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    if merge_head_text.len() as u64 > MAX_MERGE_HEAD_BYTES {
        return Err(Error::Validation { reason: MERGE_HEAD_TOO_LARGE.to_owned() });
    }
    let merge_head_text = match merge_head_text.strip_suffix('\n') {
        Some(text) => text,
        None => &merge_head_text,
    };
    let merge_head = crate::validation::parse_repository_oid(&repo, merge_head_text)
        .map_err(|error| git_err(OPERATION, error))?;
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|error| git_err(OPERATION, error))?;
    let mut candidate = None;
    for branch in branches {
        let (branch, _) = branch.map_err(|error| git_err(OPERATION, error))?;
        if branch.get().target() != Some(merge_head) {
            continue;
        }
        let name = branch.name().map_err(|_| refused(MERGE_HEAD, NOT_LOCAL_BRANCH))?;
        if candidate.is_some() {
            return Err(refused(MERGE_HEAD, MULTIPLE_BRANCHES));
        }
        candidate = Some(validate_merge_cleanup_branch(repo_path, name)?);
    }
    candidate.ok_or_else(|| refused(MERGE_HEAD, NO_BRANCH))
}

fn record_path(repo: &Repository) -> std::path::PathBuf {
    repo.path().join(RECORD)
}

pub fn record_merge_cleanup(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let data = serde_json::to_vec(candidate)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    if data.len() as u64 > MAX_RECORD_BYTES {
        return Err(Error::Validation { reason: RECORD_TOO_LARGE.to_owned() });
    }
    std::fs::write(record_path(&repo), data)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn read_merge_cleanup_record(repo_path: &str) -> Result<Option<MergeCleanupCandidate>, Error> {
    let repo = open_repository(repo_path)?;
    let file = match std::fs::File::open(record_path(&repo)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Validation { reason: error.to_string() }),
    };
    let mut data = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    if data.len() as u64 > MAX_RECORD_BYTES {
        return Err(Error::Validation { reason: RECORD_TOO_LARGE.to_owned() });
    }
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn clear_merge_cleanup_record(repo_path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    match std::fs::remove_file(record_path(&repo)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::Validation { reason: error.to_string() }),
    }
}

pub fn cleanup_merged_branch(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    environment: GitEnvironmentPolicy,
) -> Result<MergeCleanup, Error> {
    cleanup_branch(repo_path, candidate, &BranchCleanupCondition::Head, environment)
}

pub fn cleanup_branch(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
) -> Result<MergeCleanup, Error> {
    cleanup_branch_inner(repo_path, candidate, condition, environment, |_, _| Ok(()))
}

pub struct BranchCleanupPreflight {
    #[cfg(unix)]
    repo: Repository,
    worktrees: Vec<shared_types::Worktree>,
    recovery: MergeCleanupRecovery,
}

impl BranchCleanupPreflight {
    pub fn prepare(repo_path: &str) -> Result<Self, Error> {
        #[cfg(unix)]
        let repo = open_repository(repo_path)?;
        let worktrees = list_worktrees(repo_path)?;
        #[cfg(unix)]
        let mut recovery = collect_merge_cleanup_recovery(&repo, false)?;
        #[cfg(unix)]
        recovery.pending.retain(|(scope, _)| !scope.validated);
        #[cfg(not(unix))]
        let recovery = MergeCleanupRecovery::default();
        Ok(Self {
            #[cfg(unix)]
            repo,
            worktrees,
            recovery,
        })
    }

    pub fn into_cleanup_recovery(self) -> Vec<shared_types::MergeCleanupRecoveryOutcome> {
        self.recovery.outcomes
    }

    pub fn check(&self, branch_name: &str, include_ignored: bool) -> Result<Option<String>, Error> {
        let bound = self
            .worktrees
            .iter()
            .find(|worktree| worktree.branch_name.as_deref() == Some(branch_name));
        #[cfg(unix)]
        self.recovery.check_target(
            &self.repo,
            bound.map(|worktree| std::path::Path::new(&worktree.path)),
            Some(branch_name),
        )?;
        let Some(worktree) = bound else {
            return Ok(None);
        };
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            return Ok(Some(worktree.path.clone()));
        }
        let linked = open_repository(&worktree.path)?;
        for submodules in [SubmoduleStatus::Include, SubmoduleStatus::Ignore] {
            check_cleanup_worktree(
                &linked,
                &worktree.path,
                GitEnvironmentPolicy::HonourCaller,
                include_ignored,
                submodules,
            )?;
        }
        Ok(Some(worktree.path.clone()))
    }
}

pub fn cleanup_branch_with_recovery_move(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
    after_move_phase: impl FnMut(MergeCleanupMovePhase, &std::path::Path) -> std::io::Result<()>,
) -> Result<MergeCleanup, Error> {
    cleanup_branch_inner(repo_path, candidate, condition, environment, after_move_phase)
}

fn cleanup_branch_inner(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
    after_move_phase: impl FnMut(MergeCleanupMovePhase, &std::path::Path) -> std::io::Result<()>,
) -> Result<MergeCleanup, Error> {
    let mut repo = open_repository(repo_path)?;
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    #[cfg(unix)]
    let recovery = replay_merge_cleanup_quarantines(&repo)?;
    #[cfg(unix)]
    if let Err(error) = recovery.check_target(&repo, None, Some(&candidate.branch_name)) {
        return Ok(recovery.skipped(error));
    }
    if repo.state() != RepositoryState::Clean
        && (matches!(condition, BranchCleanupCondition::Head)
            || operation_holds_branch(&mut repo, candidate)?)
    {
        return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
    }
    let current = validate_merge_cleanup_branch(repo_path, &candidate.branch_name)?;
    if current.tip_oid != candidate.tip_oid {
        return Err(refused(&candidate.branch_name, TIP_MOVED));
    }
    let tip = crate::validation::parse_repository_oid(&repo, &candidate.tip_oid)
        .map_err(|error| git_err(OPERATION, error))?;
    match condition {
        BranchCleanupCondition::Head => {
            let head = repo
                .head()
                .map_err(|error| git_err(OPERATION, error))?
                .peel_to_commit()
                .map_err(|error| git_err(OPERATION, error))?;
            if head.id() != tip
                && !repo
                    .graph_descendant_of(head.id(), tip)
                    .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, NOT_MERGED));
            }
        }
        BranchCleanupCondition::Hygiene { base_ref, base_tip_oid, verdict, .. } => {
            let base_reference = repo
                .resolve_reference_from_short_name(base_ref)
                .map_err(|error| git_err(OPERATION, error))?;
            let resolved_base =
                base_reference.resolve().map_err(|error| git_err(OPERATION, error))?;
            if resolved_base.name().map_err(|error| git_err(OPERATION, error))?
                == format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name)
            {
                return Err(refused(&candidate.branch_name, BASE_BRANCH));
            }
            let base =
                base_reference.peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
            let reported_base = crate::validation::parse_repository_oid(&repo, base_tip_oid)
                .map_err(|error| git_err(OPERATION, error))?;
            let base_unchanged = base.id() == reported_base;
            if !base_unchanged
                && !repo
                    .graph_descendant_of(base.id(), reported_base)
                    .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, BASE_MOVED));
            }
            let classified = crate::branch_hygiene::classify_local_branch(
                repo_path,
                base_ref,
                &candidate.branch_name,
                crate::branch_hygiene::BranchHygieneLimits::standard(),
            )?;
            let classification_kept = if base_unchanged {
                &classified == verdict.as_ref()
            } else {
                std::mem::discriminant(&classified) == std::mem::discriminant(verdict.as_ref())
            };
            if !classification_kept {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
            if !matches!(
                &classified,
                BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. }
            ) {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
            if crate::branch_hygiene::protected_worktree_base_branches(repo_path)?
                .contains(&candidate.branch_name)
            {
                return Err(refused(&candidate.branch_name, BASE_BRANCH));
            }
        }
    }
    let allow_ignored =
        matches!(condition, BranchCleanupCondition::Hygiene { include_ignored: true, .. });
    let worktrees = list_worktrees(repo_path)?;
    let mut bound = None;
    for worktree in &worktrees {
        let missing = match std::fs::symlink_metadata(&worktree.path) {
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
            }
        };
        if worktree.branch_name.as_deref() == Some(candidate.branch_name.as_str()) {
            #[cfg(unix)]
            if let Err(error) = recovery.check_target(
                &repo,
                Some(std::path::Path::new(&worktree.path)),
                Some(&candidate.branch_name),
            ) {
                return Ok(recovery.skipped(error));
            }
            if missing {
                if worktree.locked {
                    return Err(Error::WorktreeRemoveLocked {
                        worktree_path: worktree.path.clone(),
                    });
                }
                if !worktree.prunable {
                    return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
                }
                if bound.is_some() {
                    return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
                }
                bound = Some((worktree.path.clone(), true));
                continue;
            }
            let state = get_worktree_state(repo_path, &worktree.path)?;
            let linked = open_repository(&worktree.path)?;
            if state.worktree.is_current || !linked.is_worktree() {
                return Err(refused(&candidate.branch_name, CURRENT_BRANCH));
            }
            if state.worktree.locked {
                return Err(Error::WorktreeRemoveLocked { worktree_path: worktree.path.clone() });
            }
            if linked.state() != RepositoryState::Clean {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            check_cleanup_worktree(
                &linked,
                &worktree.path,
                environment,
                allow_ignored,
                SubmoduleStatus::Include,
            )?;
            if bound.is_some() {
                return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
            }
            bound = Some((worktree.path.clone(), false));
        } else if worktree.path != repo_path && !missing {
            let mut other = open_repository(&worktree.path)?;
            if other.state() != RepositoryState::Clean
                && operation_holds_branch(&mut other, candidate)?
            {
                return Err(Error::BranchMutationRefused {
                    branch_name: candidate.branch_name.clone(),
                    detail: format!("{OPERATION_ACTIVE}: {}", worktree.path),
                });
            }
        }
    }
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name);
    let mut delete = command(&repo, environment)?;
    let mut prune_recovery = if let Some((path, missing)) = &bound {
        if reference_transaction_hook_exists(&repo, environment)? {
            return Err(refused(&candidate.branch_name, HOOK_ACTIVE));
        }
        let registration = registered_worktree(&repo, path)?;
        if *missing && !registration.is_prunable(None).map_err(|error| git_err(OPERATION, error))? {
            return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
        }
        Some(prepare_prune_recovery(&repo, registration, path, &candidate.branch_name)?)
    } else {
        None
    };
    let staged = if let Some((path, false)) = &bound {
        let mut linked = open_repository(path)?;
        #[cfg(unix)]
        let staging = stage_merge_cleanup_worktree_with(
            &repo,
            path,
            &candidate.branch_name,
            &branch_ref,
            |_, _| Ok(()),
        )?;
        #[cfg(not(unix))]
        let staging = stage_linked_worktree(path, &candidate.branch_name)?;
        let preparation = (|| -> Result<(), Error> {
            linked.set_workdir(&staging, false).map_err(|error| git_err(OPERATION, error))?;
            if linked.state() != RepositoryState::Clean {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            check_cleanup_worktree(
                &linked,
                path,
                environment,
                allow_ignored,
                SubmoduleStatus::Ignore,
            )?;
            linked.set_head_detached(tip).map_err(|error| git_err(OPERATION, error))
        })();
        if let Err(error) = preparation {
            restore_staged_worktree(&linked, path, &staging, &branch_ref).map_err(
                |restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                },
            )?;
            return Err(error);
        }
        let (backup, entries) = match recovery_checkout_with(&staging, |_| Ok(())) {
            Ok(recovery) => recovery,
            Err(error) => {
                restore_staged_worktree(&linked, path, &staging, &branch_ref).map_err(
                    |restore_error| {
                        partial_failure(
                            path,
                            &candidate.branch_name,
                            format!("{error}; checkout restoration failed: {restore_error}"),
                        )
                    },
                )?;
                return Err(error);
            }
        };
        let recovery = staging
            .parent()
            .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
            .join(RECOVERY_CHECKOUT);
        #[cfg(unix)]
        let move_result = move_merge_cleanup_recovery_with(&staging, &backup, after_move_phase);
        #[cfg(not(unix))]
        let move_result = std::fs::rename(&staging, &recovery).map(|()| recovery.clone());
        if let Err(error) = move_result {
            #[cfg(unix)]
            {
                linked.set_head(&branch_ref).map_err(|error| git_err(OPERATION, error))?;
                let restored = replay_merge_cleanup_quarantines(&repo)?;
                restored.check_target(
                    &repo,
                    Some(std::path::Path::new(path)),
                    Some(&candidate.branch_name),
                )?;
            }
            #[cfg(not(unix))]
            {
                restore_staged_worktree(&linked, path, &staging, &branch_ref).map_err(
                    |restore_error| {
                        partial_failure(
                            path,
                            &candidate.branch_name,
                            format!("{error}; checkout restoration failed: {restore_error}"),
                        )
                    },
                )?;
                remove_backup_checkout(&backup).map_err(|cleanup_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; backup cleanup failed: {cleanup_error}"),
                    )
                })?;
            }
            return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
        }
        let removal = (|| -> Result<(), Error> {
            #[cfg(not(unix))]
            {
                let mut after_move_phase = after_move_phase;
                let directory = recovery
                    .parent()
                    .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?;
                after_move_phase(MergeCleanupMovePhase::RecoveryMoved, directory).map_err(
                    |error| Error::Git { operation: OPERATION, detail: error.to_string() },
                )?;
            }
            linked.set_workdir(&recovery, false).map_err(|error| git_err(OPERATION, error))?;
            if worktree_status_has_changes(
                &linked,
                environment,
                UNTRACKED_ALL,
                SubmoduleStatus::Ignore,
                IGNORE_CTIME,
            )? {
                return Err(Error::WorktreeRemoveDirty { worktree_path: path.to_owned() });
            }
            check_submodule_work(&linked, path, environment, &SUBMODULE_STATUS_IGNORING_CTIME)?;
            match std::fs::symlink_metadata(path) {
                Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
                }
            }
            verify_snapshot_checkout(
                &linked,
                &recovery,
                &backup,
                &entries,
                &candidate.branch_name,
                allow_ignored,
            )?;
            Ok(())
        })();
        if let Err(error) = removal {
            restore_recovery_checkout(&linked, path, &recovery, &branch_ref).map_err(
                |restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                },
            )?;
            remove_backup_checkout(&backup).map_err(|cleanup_error| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; backup cleanup failed: {cleanup_error}"),
                )
            })?;
            #[cfg(unix)]
            finish_merge_cleanup_stage(
                &repo,
                recovery
                    .parent()
                    .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?,
            )
            .map_err(|cleanup_error| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; staging cleanup failed: {cleanup_error}"),
                )
            })?;
            return Err(error);
        }
        let removal = (|| -> Result<(), Error> {
            let deletion_entries =
                if allow_ignored {
                    #[cfg(unix)]
                    let current =
                        {
                            use std::os::unix::fs::MetadataExt;

                            let directory = recovery
                                .parent()
                                .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?;
                            let directory_metadata =
                                std::fs::symlink_metadata(directory).map_err(|error| {
                                    Error::Git { operation: OPERATION, detail: error.to_string() }
                                })?;
                            let recovery_metadata =
                                std::fs::symlink_metadata(&recovery).map_err(|error| {
                                    Error::Git { operation: OPERATION, detail: error.to_string() }
                                })?;
                            record_staged_checkout_snapshot(
                                directory,
                                RECOVERY_CHECKOUT,
                                (directory_metadata.dev(), directory_metadata.ino()),
                                (recovery_metadata.dev(), recovery_metadata.ino()),
                            )
                            .map_err(|error| Error::Git {
                                operation: OPERATION,
                                detail: error.to_string(),
                            })?
                        };
                    #[cfg(not(unix))]
                    let current = record_snapshot_directory(&recovery).map_err(|error| {
                        Error::Git { operation: OPERATION, detail: error.to_string() }
                    })?;
                    verify_snapshot_checkout(
                        &linked,
                        &recovery,
                        &backup,
                        &entries,
                        &candidate.branch_name,
                        allow_ignored,
                    )?;
                    current
                } else {
                    entries.clone()
                };
            #[cfg(unix)]
            let removed = remove_merge_cleanup_snapshot_with(
                &recovery,
                Some(&backup),
                &deletion_entries,
                |_, _| Ok(()),
            );
            #[cfg(not(unix))]
            let removed = remove_snapshot_directory(&recovery, &deletion_entries);
            removed.map_err(|error| {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    refused(&candidate.branch_name, SNAPSHOT_CHANGED)
                } else {
                    Error::Git { operation: OPERATION, detail: error.to_string() }
                }
            })?;
            #[cfg(not(unix))]
            {
                let directory = recovery.parent().ok_or_else(|| Error::Git {
                    operation: OPERATION,
                    detail: OPERATION_ACTIVE.to_owned(),
                })?;
                std::fs::remove_dir(directory).map_err(|error| Error::Git {
                    operation: OPERATION,
                    detail: error.to_string(),
                })?;
            }
            Ok(())
        })();
        if let Err(error) = removal {
            restore_recovery_checkout(&linked, path, &backup, &branch_ref).map_err(
                |restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                },
            )?;
            return Err(partial_failure(
                path,
                &candidate.branch_name,
                format!(
                    "{error}; checkout restored; partial recovery may remain at {}",
                    recovery.display()
                ),
            ));
        }
        Some((
            linked,
            backup,
            recovery
                .parent()
                .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
                .to_path_buf(),
        ))
    } else {
        None
    };
    let deletion = delete
        .arg(UPDATE_REF)
        .arg(NO_DEREF)
        .arg(DELETE_REF)
        .arg(&branch_ref)
        .arg(&candidate.tip_oid)
        .output()
        .map_err(|error| spawn_error(OPERATION, &error))
        .and_then(|output| {
            if output.status.success() {
                Ok(())
            } else {
                match repo.find_reference(&branch_ref) {
                    Ok(reference) if reference.target() != Some(tip) => {
                        return Err(refused(&candidate.branch_name, TIP_MOVED));
                    }
                    Err(error) if error.code() == ErrorCode::NotFound => {
                        return Err(refused(&candidate.branch_name, TIP_MOVED));
                    }
                    Err(error) => return Err(git_err(OPERATION, error)),
                    Ok(_) => {}
                }
                Err(Error::Git {
                    operation: OPERATION,
                    detail: format!(
                        "{UPDATE_REF} exited {}: {}",
                        output.status,
                        full_failure_detail(&output.stdout, &output.stderr)
                    ),
                })
            }
        });
    if let Err(error) = deletion {
        if let (Some((path, false)), Some((linked, backup, stage_dir))) = (&bound, &staged) {
            restore_recovery_checkout(linked, path, backup, &branch_ref).map_err(
                |restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                },
            )?;
            #[cfg(unix)]
            finish_merge_cleanup_stage(&repo, stage_dir).map_err(|cleanup_error| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; staging cleanup failed: {cleanup_error}"),
                )
            })?;
            #[cfg(not(unix))]
            let _ = stage_dir;
        }
        return Err(error);
    }
    if let (Some((path, missing)), Some(recovery)) = (&bound, &prune_recovery) {
        let mut prune_attempted = false;
        let pruning = (|| -> Result<(), Error> {
            if !missing {
                match std::fs::symlink_metadata(path) {
                    Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
                    }
                }
            }
            if recovery.registration.is_locked().map_err(|error| git_err(OPERATION, error))?
                != WorktreeLockStatus::Unlocked
            {
                return Err(Error::WorktreeRemoveLocked { worktree_path: path.to_owned() });
            }
            if !recovery
                .registration
                .is_prunable(None)
                .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            prune_attempted = true;
            recovery.registration.prune(None).map_err(|error| git_err(OPERATION, error))
        })();
        if let Err(error) = pruning {
            let mut restoration_errors = Vec::new();
            if prune_attempted && let Err(restore_error) = restore_pruned_admin(recovery) {
                restoration_errors
                    .push(format!("registration restoration failed: {restore_error}"));
            }
            if let Err(restore_error) = recreate_branch(&repo, environment, &branch_ref, tip) {
                restoration_errors.push(format!("branch restoration failed: {restore_error}"));
            }
            if let Some((linked, backup, stage_dir)) = &staged {
                match restore_recovery_checkout(linked, path, backup, &branch_ref) {
                    Ok(()) => {
                        #[cfg(unix)]
                        if let Err(cleanup_error) = finish_merge_cleanup_stage(&repo, stage_dir) {
                            restoration_errors
                                .push(format!("staging cleanup failed: {cleanup_error}"));
                        }
                        #[cfg(not(unix))]
                        let _ = stage_dir;
                    }
                    Err(restore_error) => restoration_errors.push(format!(
                        "checkout restoration failed: {restore_error}; backup at {}",
                        backup.display()
                    )),
                }
            }
            if !restoration_errors.is_empty() {
                let snapshot = prune_recovery
                    .take()
                    .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
                    .snapshot
                    .keep();
                return Err(partial_failure(
                    path,
                    &candidate.branch_name,
                    format!(
                        "{error}; {}; registration snapshot at {}",
                        restoration_errors.join("; "),
                        snapshot.display()
                    ),
                ));
            }
            return Err(error);
        }
        if let Some((_, backup, stage_dir)) = &staged {
            remove_backup_checkout(backup).map_err(|error| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; backup retained at {}", backup.display()),
                )
            })?;
            #[cfg(unix)]
            finish_merge_cleanup_stage(&repo, stage_dir).map_err(|error| {
                partial_failure(path, &candidate.branch_name, error.to_string())
            })?;
            #[cfg(not(unix))]
            let _ = stage_dir;
        }
    }
    Ok(MergeCleanup {
        #[cfg(unix)]
        cleanup_recovery: recovery.outcomes,
        #[cfg(not(unix))]
        cleanup_recovery: Vec::new(),
        branch_deleted: true,
        worktree_removed: bound.map(|(path, _)| path),
        skipped_reason: None,
    })
}

pub fn abandon_merge_cleanup(
    repo_path: &str,
    pointer: &std::path::Path,
) -> Result<shared_types::MergeCleanupRecoveryOutcome, Error> {
    #[cfg(unix)]
    {
        let repo = open_repository(repo_path)?;
        let _lease = crate::checkout_reservations::lock(repo_path)?;
        abandon_merge_cleanup_record(&repo, pointer)
            .map_err(|source| cleanup_recovery_error(pointer, source))
    }
    #[cfg(not(unix))]
    {
        let _ = (repo_path, pointer);
        Err(Error::MergeCleanupAbandonUnsupported)
    }
}

#[cfg(unix)]
fn abandon_merge_cleanup_record(
    repo: &Repository,
    pointer_path: &std::path::Path,
) -> std::io::Result<shared_types::MergeCleanupRecoveryOutcome> {
    let common = merge_cleanup_identity(repo)?;
    let pointer = read_merge_cleanup_pointer(pointer_path)?;
    let staging = &pointer.staging;
    let root = validate_merge_cleanup_pointer(repo, &common, pointer_path, &pointer)?;
    let metadata = std::fs::symlink_metadata(root)
        .map_err(|error| cleanup_step(root, cleanup_check::METADATA, error))?;
    validate_cleanup(metadata.is_dir(), root, cleanup_check::DIRECTORY)?;
    let journal = merge_cleanup_journal_path(staging)?;
    let archive = journal.with_extension(ABANDONED_EXTENSION);
    let source = if merge_cleanup_metadata(&archive)?.is_some() { &archive } else { &journal };
    let record = read_merge_cleanup_journal(source)?;
    validate_cleanup(record.version == QUARANTINE_RECORD_VERSION, source, cleanup_check::VERSION)?;
    validate_merge_cleanup_scope(repo, root, &journal, &pointer, &record)?;
    if source == &journal {
        std::fs::hard_link(&journal, &archive)
            .map_err(|error| cleanup_step(&archive, cleanup_check::RECORD_PUBLISH, error))?;
        sync_cleanup_directory(root)?;
    }
    if merge_cleanup_metadata(&journal)?.is_some() {
        use std::os::unix::fs::MetadataExt;
        let active = std::fs::symlink_metadata(&journal)?;
        let archived = std::fs::symlink_metadata(&archive)?;
        validate_cleanup(
            active.is_file() && (active.dev(), active.ino()) == (archived.dev(), archived.ino()),
            &archive,
            cleanup_check::ARCHIVE_IDENTITY,
        )?;
        std::fs::remove_file(&journal)
            .map_err(|error| cleanup_step(&journal, cleanup_check::FILE_REMOVAL, error))?;
        sync_cleanup_directory(root)?;
    }
    remove_merge_cleanup_intent(&common, staging)?;
    std::fs::remove_file(pointer_path)
        .map_err(|error| cleanup_step(pointer_path, cleanup_check::FILE_REMOVAL, error))?;
    sync_cleanup_directory(&common)?;
    let mut detail = format!(
        "{RECOVERY_RETAINED}: {}; {}; {}",
        staging.display(),
        record.checkout.display(),
        archive.display()
    );
    if let Some(backup) = &record.backup {
        detail.push_str(&format!("; {}", backup.path.display()));
    }
    Ok(shared_types::MergeCleanupRecoveryOutcome {
        path: pointer_path.to_string_lossy().into_owned(),
        status: shared_types::StagedPathStatus::Completed,
        error_code: None,
        detail: Some(detail),
        recovery_command: Vec::new(),
    })
}
