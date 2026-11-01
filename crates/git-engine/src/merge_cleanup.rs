use std::io::Read;

use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState, WorktreeLockStatus};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{BranchHygieneVerdict, MergeCleanup};

use crate::command_failure::full_failure_detail;
use crate::git_environment::{GitEnvironmentPolicy, configured_hooks_path};
use crate::merge::command;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
#[cfg(unix)]
use crate::repository::open_repository_path;
use crate::repository::{git_err, open_repository};
#[cfg(unix)]
use crate::staged_directory_removal::{
    QuarantineReconciliation, SnapshotRemovalPhase, StagedQuarantineIdentity,
    reconcile_recorded_snapshot_quarantine, record_staged_checkout_snapshot,
    remove_empty_directory_identity_bound, remove_recorded_snapshot_directory,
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
const MERGE_HEAD_OID_HEX_BYTES: u64 = 40;
const MERGE_HEAD_LINE_FEED_BYTES: u64 = 1;
const MAX_MERGE_HEAD_BYTES: u64 = MERGE_HEAD_OID_HEX_BYTES + MERGE_HEAD_LINE_FEED_BYTES;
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
const UPDATE_REF: &str = "update-ref";
const NO_DEREF: &str = "--no-deref";
const DELETE_REF: &str = "-d";
const STATUS: &str = "status";
const PORCELAIN: &str = "--porcelain=v1";
const UNTRACKED_ALL: &str = "--untracked-files=all";
const INCLUDE_SUBMODULES: &str = "--ignore-submodules=none";
const STATUS_CONFIG: &str = "status.showUntrackedFiles=all";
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
const STAGING_NONCE_BYTES: usize = 16;
#[cfg(unix)]
const FINDER_FILE: &str = ".DS_Store";
const STAGED_CHECKOUT: &str = "checkout";
const RECOVERY_CHECKOUT: &str = "recovery";
const WORKTREE_GIT_METADATA: &str = ".git";
const INDEX_STAGE_NORMAL: i32 = 0;
#[cfg(unix)]
const GIT_PATH_SEPARATOR: u8 = b'/';
#[cfg(unix)]
const QUARANTINE_RECORD_VERSION: u8 = 2;
#[cfg(unix)]
const MAX_QUARANTINE_RECORD_BYTES: u64 = 64 * 1024 * 1024;
const SNAPSHOT_CHANGED: &str = "linked worktree changed after its clean snapshot";
const COMPARE_BUFFER_BYTES: usize = 8192;
const READ_ONLY_CHECKOUT: &str = "linked worktree contains a read-only directory";
const IMMUTABLE_CHECKOUT: &str = "linked worktree contains an immutable path";
const UNSUPPORTED_CHECKOUT_ENTRY: &str = "linked worktree contains an unsupported file type";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const ADMIN_SNAPSHOT: &str = "admin";
const PARTIAL_ADMIN: &str = "partial-admin";
const READ_ONLY_ADMIN: &str = "linked worktree registration cannot be removed";
#[cfg(unix)]
const EXECUTABLE_PERMISSION_BITS: u32 = 0o111;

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
    repo.commondir().canonicalize()
}

#[cfg(unix)]
fn merge_cleanup_staging_root(
    repo: &Repository,
    parent: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;

    let parent = parent.canonicalize()?;
    let identity = merge_cleanup_identity(repo)?;
    let digest = Sha256::digest(identity.as_os_str().as_bytes());
    Ok(parent.join(format!("{STAGING_ROOT_PREFIX}{digest:x}")))
}

#[cfg(unix)]
fn create_merge_cleanup_staging_root(root: &std::path::Path) -> std::io::Result<()> {
    match std::fs::create_dir(root) {
        Ok(()) => {
            let parent = root.parent().ok_or(std::io::ErrorKind::InvalidData)?;
            std::fs::File::open(parent)?.sync_all()?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !std::fs::symlink_metadata(root)?.is_dir() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(unix)]
pub fn merge_cleanup_journal_path(
    staging: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let root = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let name = staging.file_name().ok_or(std::io::ErrorKind::InvalidData)?;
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

    let name = staging.file_name().ok_or(std::io::ErrorKind::InvalidData)?;
    if !name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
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

    let name = staging.file_name().ok_or(std::io::ErrorKind::InvalidData)?;
    if !name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut intent_name = std::ffi::OsString::from(STAGING_INTENT_PREFIX);
    intent_name.push(name);
    intent_name.push(JOURNAL_SUFFIX);
    Ok(common.join(intent_name))
}

#[cfg(unix)]
fn write_merge_cleanup_intent(intent: &MergeCleanupStagingIntent) -> std::io::Result<()> {
    let path = merge_cleanup_intent_path(&intent.repository_identity, &intent.staging)?;
    let bytes = serde_json::to_vec(intent).map_err(std::io::Error::other)?;
    crate::atomic_write::publish(&path, &bytes, true)
}

#[cfg(unix)]
fn read_merge_cleanup_intent(path: &std::path::Path) -> std::io::Result<MergeCleanupStagingIntent> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(std::io::Error::from)?;
    let file = std::fs::File::from(descriptor);
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_QUARANTINE_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_QUARANTINE_RECORD_BYTES {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(std::io::Error::other)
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
    if intent.version != QUARANTINE_RECORD_VERSION
        || intent.repository_identity.as_path() != common
        || intent.staging.as_path() != staging
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    std::fs::remove_file(path)?;
    std::fs::File::open(common)?.sync_all()
}

#[cfg(unix)]
fn remove_unrecorded_merge_cleanup_staging(
    staging: &std::path::Path,
    identity: (u64, u64),
) -> std::io::Result<()> {
    if remove_staged_directory_until_done(|| {
        remove_staged_directory_without_checkout(staging, None, FINDER_FILE, identity)
    })? {
        Ok(())
    } else {
        Err(std::io::ErrorKind::DirectoryNotEmpty.into())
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
    let bytes = serde_json::to_vec(&pointer).map_err(std::io::Error::other)?;
    crate::atomic_write::publish(&path, &bytes, true)
}

#[cfg(unix)]
fn read_merge_cleanup_pointer(
    path: &std::path::Path,
) -> std::io::Result<MergeCleanupJournalPointer> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(std::io::Error::from)?;
    let file = std::fs::File::from(descriptor);
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_QUARANTINE_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_QUARANTINE_RECORD_BYTES {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(std::io::Error::other)
}

#[cfg(unix)]
fn write_merge_cleanup_journal(
    staging: &std::path::Path,
    record: &MergeCleanupQuarantineRecord,
    replace: bool,
) -> std::io::Result<()> {
    use std::io::Write;

    let path = merge_cleanup_journal_path(staging)?;
    let root = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let temporary_prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    let bytes = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    if bytes.len() as u64 > MAX_QUARANTINE_RECORD_BYTES {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    if replace {
        let mut file = tempfile::Builder::new().prefix(&temporary_prefix).tempfile_in(root)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&path).map_err(|error| error.error)?;
        std::fs::File::open(root)?.sync_all()
    } else {
        crate::atomic_write::publish_prefixed(&path, &bytes, true, &temporary_prefix, |_| {})
    }
}

#[cfg(unix)]
fn merge_cleanup_journal_temporary_prefix(staging: &std::path::Path) -> std::io::Result<String> {
    let name = staging
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or(std::io::ErrorKind::InvalidData)?;
    let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
    if !nonce.is_some_and(|bytes| {
        bytes.len() == STAGING_NONCE_BYTES * 2 && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
    }) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(format!(".{name}.tmp-"))
}

#[cfg(unix)]
fn remove_merge_cleanup_journal_temporaries(staging: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let temporary_suffix = name.as_bytes().strip_prefix(prefix.as_bytes());
        let temporary = temporary_suffix.is_some_and(|suffix| {
            !suffix.is_empty() && suffix.iter().all(|byte| byte.is_ascii_alphanumeric())
        });
        if !temporary && name.as_bytes() != FINDER_FILE.as_bytes() {
            continue;
        }
        let metadata = std::fs::symlink_metadata(entry.path())?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        std::fs::remove_file(entry.path())?;
    }
    std::fs::File::open(root)?.sync_all()
}

#[cfg(unix)]
fn read_merge_cleanup_journal(
    path: &std::path::Path,
) -> std::io::Result<MergeCleanupQuarantineRecord> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(std::io::Error::from)?;
    let file = std::fs::File::from(descriptor);
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_QUARANTINE_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_QUARANTINE_RECORD_BYTES {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(std::io::Error::other)
}

#[cfg(unix)]
fn merge_cleanup_metadata(path: &std::path::Path) -> std::io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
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

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_owned(), detail: detail.to_owned() }
}

fn linked_worktree_is_dirty(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let output = command(linked, environment)?
        .arg(CONFIG)
        .arg(STATUS_CONFIG)
        .arg(STATUS)
        .arg(PORCELAIN)
        .arg(UNTRACKED_ALL)
        .arg(INCLUDE_SUBMODULES)
        .output()
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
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
) -> Result<Option<CleanupWorktreeBlocker>, Error> {
    if linked_worktree_is_dirty(linked, environment)? {
        return Ok(Some(CleanupWorktreeBlocker::Dirty));
    }
    let count = worktree_ignored_path_count(linked)?;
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
) -> Result<(), Error> {
    match cleanup_worktree_blocker(linked, environment)? {
        Some(CleanupWorktreeBlocker::Ignored { .. }) if allow_ignored => Ok(()),
        Some(blocker) => Err(refuse_worktree_cleanup_blocker(path, blocker)),
        None => Ok(()),
    }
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

fn copy_checkout(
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
                std::fs::copy(&input, &output).map_err(|error| Error::Git {
                    operation: OPERATION,
                    detail: error.to_string(),
                })?;
            } else if metadata.file_type().is_symlink() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::Symlink));
                copy_checkout_symlink(&input, &output)?;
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

fn files_equal(left: &std::path::Path, right: &std::path::Path) -> Result<bool, Error> {
    use std::io::Read;
    let mut left = std::fs::File::open(left)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let mut right = std::fs::File::open(right)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let mut left_bytes = [0; COMPARE_BUFFER_BYTES];
    let mut right_bytes = [0; COMPARE_BUFFER_BYTES];
    loop {
        let left_count = left
            .read(&mut left_bytes)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let right_count = right
            .read(&mut right_bytes)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        if left_count != right_count || left_bytes[..left_count] != right_bytes[..right_count] {
            return Ok(false);
        }
        if left_count == 0 {
            return Ok(true);
        }
    }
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
    let ignored = |relative: &std::path::Path, kind: SnapshotKind| -> Result<bool, Error> {
        if !allow_ignored || relative == std::path::Path::new(WORKTREE_GIT_METADATA) {
            return Ok(false);
        }
        let tracked = if matches!(kind, SnapshotKind::Directory) {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;

                let bytes = relative.as_os_str().as_bytes();
                index.iter().any(|entry| {
                    entry.path.as_slice() == bytes
                        || (entry.path.starts_with(bytes)
                            && entry.path.get(bytes.len()) == Some(&GIT_PATH_SEPARATOR))
                })
            }
            #[cfg(not(unix))]
            {
                index.iter().any(|entry| match std::str::from_utf8(&entry.path) {
                    Ok(path) => std::path::Path::new(path).starts_with(relative),
                    Err(_) => true,
                })
            }
        } else {
            index.get_path(relative, INDEX_STAGE_NORMAL).is_some()
        };
        if tracked {
            return Ok(false);
        }
        linked.status_should_ignore(relative).map_err(|error| git_err(OPERATION, error))
    };
    let mut expected = std::collections::BTreeMap::new();
    let mut recorded_paths = std::collections::BTreeSet::new();
    for entry in entries {
        if !recorded_paths.insert(entry.relative.as_path()) {
            return Err(refused(branch_name, SNAPSHOT_CHANGED));
        }
        if !ignored(&entry.relative, entry.kind)? {
            expected.insert(entry.relative.as_path(), entry.kind);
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
            if ignored(&relative, kind)? {
                continue;
            }
            let recorded = expected
                .get(relative.as_path())
                .ok_or_else(|| refused(branch_name, SNAPSHOT_CHANGED))?;
            let snapshot_path = snapshot.join(&relative);
            let equal = match *recorded {
                SnapshotKind::Directory if metadata.is_dir() => {
                    directories.push(path);
                    true
                }
                SnapshotKind::File if metadata.is_file() => files_equal(&path, &snapshot_path)?,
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
fn copy_checkout_symlink(source: &std::path::Path, target: &std::path::Path) -> Result<(), Error> {
    use std::os::unix::fs::symlink;
    let destination = std::fs::read_link(source)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    symlink(destination, target)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

#[cfg(windows)]
fn copy_checkout_symlink(source: &std::path::Path, target: &std::path::Path) -> Result<(), Error> {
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
            .and_then(|()| std::fs::File::open(parent)?.sync_all())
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
    match copy_checkout(staged, &recovery) {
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

    let staging = staged.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let record_path = merge_cleanup_journal_path(staging)?;
    let mut record = read_merge_cleanup_journal(&record_path)?;
    let backup_staging = backup.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let backup_metadata = std::fs::symlink_metadata(backup)?;
    let backup_staging_metadata = std::fs::symlink_metadata(backup_staging)?;
    if record.staging != staging
        || !backup_metadata.is_dir()
        || !backup_staging_metadata.is_dir()
        || backup_staging.parent() != staging.parent()
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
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
    std::fs::File::open(staging)?.sync_all()?;
    after_phase(MergeCleanupMovePhase::RecoveryRecorded, staging)?;
    let recovery = staging.join(RECOVERY_CHECKOUT);
    std::fs::rename(staged, &recovery)?;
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
            let metadata = std::fs::symlink_metadata(path)?;
            let staging_metadata = std::fs::symlink_metadata(staging)?;
            if !metadata.is_dir() || !staging_metadata.is_dir() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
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
    if record.staging != directory
        || record.backup.as_ref().map(|value| &value.path)
            != backup.as_ref().map(|value| &value.path)
        || record.quarantine.is_some()
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    record.snapshot = Some(entries.to_vec());
    write_merge_cleanup_journal(directory, &record, true)?;
    remove_snapshot_directory_recorded_with(
        recovery,
        entries,
        |path, identity: StagedQuarantineIdentity| {
            let mut record = read_merge_cleanup_journal(&merge_cleanup_journal_path(directory)?)?;
            if record.staging != directory
                || record.backup.as_ref().map(|value| &value.path)
                    != backup.as_ref().map(|value| &value.path)
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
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

    let root = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let journal = merge_cleanup_journal_path(staging)?;
    let record = read_merge_cleanup_journal(&journal)?;
    let common = merge_cleanup_identity(repo)?;
    if record.repository_identity != common || record.staging != staging {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    if let Some(backup) = &record.backup
        && backup.directory_identity.is_none()
    {
        let backup_staging = backup.path.parent().ok_or(std::io::ErrorKind::InvalidData)?;
        let name = backup_staging.file_name().ok_or(std::io::ErrorKind::InvalidData)?;
        let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
        if backup.identity.is_some()
            || backup.snapshot.is_some()
            || backup.path.file_name() != Some(std::ffi::OsStr::new(RECOVERY_CHECKOUT))
            || backup_staging.parent() != Some(root)
            || backup_staging == staging
            || !nonce.is_some_and(|bytes| {
                bytes.len() == STAGING_NONCE_BYTES * 2
                    && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
            })
            || merge_cleanup_metadata(&backup.path)?.is_some()
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            if !metadata.is_dir() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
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
    std::fs::File::open(root)?.sync_all()?;
    std::fs::remove_file(journal)?;
    std::fs::File::open(root)?.sync_all()?;
    remove_merge_cleanup_staging_root_after_replay(root, staging, &common)?;
    std::fs::remove_file(pointer)?;
    std::fs::File::open(&common)?.sync_all()?;
    remove_merge_cleanup_intent(&common, staging)
}

#[cfg(unix)]
fn remove_merge_cleanup_staging_root_if_empty(root: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_dir(root) {
        Ok(()) => {
            std::fs::File::open(root.parent().ok_or(std::io::ErrorKind::InvalidData)?)?.sync_all()
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                || error.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn remove_merge_cleanup_staging_root_after_replay(
    root: &std::path::Path,
    staging: &std::path::Path,
    common: &std::path::Path,
) -> std::io::Result<()> {
    remove_merge_cleanup_journal_temporaries(staging)?;
    match std::fs::remove_dir(root) {
        Ok(()) => {
            std::fs::File::open(root.parent().ok_or(std::io::ErrorKind::InvalidData)?)?.sync_all()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error)
            if error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                && merge_cleanup_root_has_other_record(root, staging, common)? =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn merge_cleanup_root_has_other_record(
    root: &std::path::Path,
    staging: &std::path::Path,
    common: &std::path::Path,
) -> std::io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;

    for entry in std::fs::read_dir(common)? {
        let entry = entry?;
        let name = entry.file_name();
        let bytes = name.as_bytes();
        let path = entry.path();
        let other = if bytes.starts_with(JOURNAL_POINTER_PREFIX.as_bytes())
            && bytes.ends_with(JOURNAL_SUFFIX.as_bytes())
        {
            let record = read_merge_cleanup_pointer(&path)?;
            if record.version != QUARANTINE_RECORD_VERSION
                || record.repository_identity.as_path() != common
                || merge_cleanup_pointer_path(common, &record.staging)? != path
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            record.staging
        } else if bytes.starts_with(STAGING_INTENT_PREFIX.as_bytes())
            && bytes.ends_with(JOURNAL_SUFFIX.as_bytes())
        {
            let record = read_merge_cleanup_intent(&path)?;
            if record.version != QUARANTINE_RECORD_VERSION
                || record.repository_identity.as_path() != common
                || merge_cleanup_intent_path(common, &record.staging)? != path
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            record.staging
        } else {
            continue;
        };
        if other != staging && other.parent() == Some(root) {
            merge_cleanup_journal_temporary_prefix(&other)?;
            return Ok(true);
        }
    }
    Ok(false)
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
        _ => return Err(std::io::ErrorKind::InvalidData.into()),
    }
    let Some(backup_metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    if !backup_metadata.is_dir() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let source = match &record.snapshot {
        Some(source) => std::borrow::Cow::Borrowed(source),
        None => {
            let checkout_parent =
                record.checkout.parent().ok_or(std::io::ErrorKind::InvalidData)?;
            let checkout_name = record
                .checkout
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .ok_or(std::io::ErrorKind::InvalidData)?;
            let parent_metadata = std::fs::symlink_metadata(checkout_parent)?;
            if !parent_metadata.is_dir() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            std::borrow::Cow::Owned(record_staged_checkout_snapshot(
                checkout_parent,
                checkout_name,
                (parent_metadata.dev(), parent_metadata.ino()),
                record.checkout_identity,
            )?)
        }
    };
    let backup_staging = backup.path.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let snapshot = record_staged_checkout_snapshot(
        backup_staging,
        RECOVERY_CHECKOUT,
        backup.directory_identity.ok_or(std::io::ErrorKind::InvalidData)?,
        (backup_metadata.dev(), backup_metadata.ino()),
    )?;
    let source_entries = source
        .iter()
        .map(|entry| (entry.relative.clone(), std::mem::discriminant(&entry.kind)))
        .collect::<std::collections::BTreeMap<_, _>>();
    if snapshot.iter().any(|entry| {
        source_entries.get(&entry.relative) != Some(&std::mem::discriminant(&entry.kind))
    }) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let backup = record.backup.as_mut().ok_or(std::io::ErrorKind::InvalidData)?;
    backup.identity = Some((backup_metadata.dev(), backup_metadata.ino()));
    backup.snapshot = Some(snapshot);
    write_merge_cleanup_journal(&record.staging, record, true)
}

#[cfg(unix)]
fn replay_merge_cleanup_record(
    repo: &Repository,
    root: &std::path::Path,
    journal: &std::path::Path,
    pointer: &MergeCleanupJournalPointer,
) -> std::io::Result<()> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let mut record = read_merge_cleanup_journal(journal)?;
    let staging = record.staging.clone();
    let parent = root.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let staging_name = staging.file_name().ok_or(std::io::ErrorKind::InvalidData)?;
    if record.version != QUARANTINE_RECORD_VERSION
        || record.repository_identity != merge_cleanup_identity(repo)?
        || record.staging != pointer.staging
        || record.staging_identity != pointer.staging_identity
        || staging.parent() != Some(root)
        || !staging_name.as_bytes().starts_with(STAGING_PREFIX.as_bytes())
        || merge_cleanup_journal_path(&staging)? != journal
        || record.checkout.parent() != Some(parent)
        || record.checkout.file_name().is_none()
        || !record.branch_ref.starts_with(LOCAL_BRANCH_REF_PREFIX)
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    match std::fs::symlink_metadata(&staging) {
        Ok(metadata)
            if metadata.is_dir() && (metadata.dev(), metadata.ino()) == record.staging_identity => {
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(std::io::ErrorKind::InvalidData.into()),
        Err(error) => return Err(error),
    }
    if let Some(backup) = &record.backup {
        let backup_staging = backup.path.parent().ok_or(std::io::ErrorKind::InvalidData)?;
        if backup.path.file_name() != Some(OsStr::new(RECOVERY_CHECKOUT))
            || backup_staging.parent() != Some(root)
            || backup_staging == staging.as_path()
            || backup_staging
                .file_name()
                .is_none_or(|name| !name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()))
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        match std::fs::symlink_metadata(backup_staging) {
            Ok(metadata)
                if metadata.is_dir()
                    && backup
                        .directory_identity
                        .is_none_or(|identity| (metadata.dev(), metadata.ino()) == identity) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err(std::io::ErrorKind::InvalidData.into()),
            Err(error) => return Err(error),
        }
        if backup.directory_identity.is_none() {
            if backup.identity.is_some()
                || backup.snapshot.is_some()
                || merge_cleanup_metadata(&backup.path)?.is_some()
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        } else if let Some(metadata) = merge_cleanup_metadata(&backup.path)?
            && (!metadata.is_dir()
                || backup
                    .identity
                    .is_some_and(|identity| (metadata.dev(), metadata.ino()) != identity))
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    if let Some(quarantine) = &record.quarantine
        && (quarantine.path.parent() != Some(staging.as_path())
            || quarantine.path.file_name().is_none_or(|name| {
                !name.as_bytes().starts_with(
                    crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX.as_bytes(),
                )
            })
            || quarantine.staged != record.checkout_identity)
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let staged = staging.join(STAGED_CHECKOUT);
    let recovery = staging.join(RECOVERY_CHECKOUT);
    if let Some(quarantine) = &record.quarantine
        && quarantine.quarantine == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
    {
        if record.snapshot.is_none()
            || !matches!(
                crate::staged_directory_removal::reconcile_pending_quarantine(
                    &recovery,
                    &quarantine.path,
                    record.checkout_identity,
                    false,
                )?,
                QuarantineReconciliation::Staged
            )
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        record.quarantine = None;
        write_merge_cleanup_journal(&staging, &record, true)?;
    }
    let branch_exists = match repo.find_reference(&record.branch_ref) {
        Ok(_) => true,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => return Err(std::io::Error::other(error)),
    };
    if branch_exists && let (Some(backup), Some(_)) = (&record.backup, &record.quarantine) {
        let identity = backup.identity.ok_or(std::io::ErrorKind::InvalidData)?;
        match merge_cleanup_metadata(&record.checkout)? {
            Some(metadata) if metadata.is_dir() && (metadata.dev(), metadata.ino()) == identity => {
            }
            Some(_) => return Err(std::io::ErrorKind::InvalidData.into()),
            None => {
                let metadata =
                    merge_cleanup_metadata(&backup.path)?.ok_or(std::io::ErrorKind::InvalidData)?;
                if !metadata.is_dir() || (metadata.dev(), metadata.ino()) != identity {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                std::fs::rename(&backup.path, &record.checkout)?;
            }
        }
        let linked = open_repository_path(&record.checkout).map_err(std::io::Error::other)?;
        linked.set_head(&record.branch_ref).map_err(std::io::Error::other)?;
    }
    if let Some(quarantine) = &record.quarantine {
        if merge_cleanup_metadata(&staged)?.is_some() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let identity = StagedQuarantineIdentity {
            staged: quarantine.staged,
            quarantine: quarantine.quarantine,
            stage_token: None,
            sidecar: None,
            holder: None,
        };
        let snapshot = record.snapshot.as_deref().ok_or(std::io::ErrorKind::InvalidData)?;
        match reconcile_recorded_snapshot_quarantine(
            &recovery,
            &quarantine.path,
            &identity,
            snapshot,
        )? {
            QuarantineReconciliation::Removed => {}
            QuarantineReconciliation::Staged | QuarantineReconciliation::Unrecovered => {
                return Err(std::io::ErrorKind::InvalidData.into());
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
        if staged_metadata.is_some() && recovery_metadata.is_some() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        if let Some(moved) = moved {
            let metadata = std::fs::symlink_metadata(moved)?;
            if !metadata.is_dir()
                || (metadata.dev(), metadata.ino()) != record.checkout_identity
                || merge_cleanup_metadata(&record.checkout)?.is_some()
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            std::fs::rename(moved, &record.checkout)?;
        }
        if branch_exists {
            let metadata =
                merge_cleanup_metadata(&record.checkout)?.ok_or(std::io::ErrorKind::InvalidData)?;
            if !metadata.is_dir() || (metadata.dev(), metadata.ino()) != record.checkout_identity {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            let linked = open_repository_path(&record.checkout).map_err(std::io::Error::other)?;
            linked.set_head(&record.branch_ref).map_err(std::io::Error::other)?;
        }
    }
    record_incomplete_merge_cleanup_backup(&mut record)?;
    if let Some(backup) = &record.backup {
        let backup_staging = backup.path.parent().ok_or(std::io::ErrorKind::InvalidData)?;
        if merge_cleanup_metadata(backup_staging)?.is_some()
            && let Some(directory_identity) = backup.directory_identity
        {
            if merge_cleanup_metadata(&backup.path)?.is_some() {
                remove_recorded_snapshot_directory(
                    &backup.path,
                    backup.identity.ok_or(std::io::ErrorKind::InvalidData)?,
                    backup.snapshot.as_deref().ok_or(std::io::ErrorKind::InvalidData)?,
                )?;
            }
            remove_empty_directory_identity_bound(backup_staging, directory_identity)?;
        }
    }
    finish_merge_cleanup_stage(repo, &staging)
}

#[cfg(unix)]
fn replay_merge_cleanup_staging_intents(
    repo: &Repository,
    common: &std::path::Path,
) -> Result<(), Error> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let entries = std::fs::read_dir(common)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let name = entry.file_name();
        if name.as_bytes().starts_with(STAGING_INTENT_PREFIX.as_bytes())
            && name.as_bytes().ends_with(JOURNAL_SUFFIX.as_bytes())
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    for path in paths {
        let replay = (|| -> std::io::Result<()> {
            let intent = read_merge_cleanup_intent(&path)?;
            let staging = &intent.staging;
            let root = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
            let parent = root.parent().ok_or(std::io::ErrorKind::InvalidData)?;
            let name = staging.file_name().ok_or(std::io::ErrorKind::InvalidData)?;
            let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
            if intent.version != QUARANTINE_RECORD_VERSION
                || intent.repository_identity.as_path() != common
                || merge_cleanup_intent_path(common, staging)? != path
                || merge_cleanup_staging_root(repo, parent)?.as_path() != root
                || !nonce.is_some_and(|bytes| {
                    bytes.len() == STAGING_NONCE_BYTES * 2
                        && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
                })
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            if merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_some() {
                return Ok(());
            }
            if merge_cleanup_metadata(&merge_cleanup_journal_path(staging)?)?.is_some() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            match merge_cleanup_metadata(root)? {
                Some(metadata) if metadata.is_dir() => {}
                None => {}
                Some(_) => return Err(std::io::ErrorKind::InvalidData.into()),
            }
            if let Some(metadata) = merge_cleanup_metadata(staging)? {
                if !metadata.is_dir() {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                remove_unrecorded_merge_cleanup_staging(staging, (metadata.dev(), metadata.ino()))?;
            }
            if merge_cleanup_metadata(root)?.is_some() {
                std::fs::File::open(root)?.sync_all()?;
                remove_merge_cleanup_staging_root_after_replay(root, staging, common)?;
            }
            remove_merge_cleanup_intent(common, staging)
        })();
        replay.map_err(|error| Error::Git {
            operation: OPERATION,
            detail: format!("{}: {error}", path.display()),
        })?;
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn replay_merge_cleanup_quarantines(repo: &Repository) -> Result<(), Error> {
    use std::os::unix::ffi::OsStrExt;

    let common = merge_cleanup_identity(repo)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let entries = std::fs::read_dir(&common)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let mut pointers = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let name = entry.file_name();
        if !name.as_bytes().starts_with(JOURNAL_POINTER_PREFIX.as_bytes())
            || !name.as_bytes().ends_with(JOURNAL_SUFFIX.as_bytes())
        {
            continue;
        }
        pointers.push(entry.path());
    }
    pointers.sort();
    for path in pointers {
        let replay = (|| -> std::io::Result<()> {
            let pointer = read_merge_cleanup_pointer(&path)?;
            let staging = &pointer.staging;
            let root = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
            let parent = root.parent().ok_or(std::io::ErrorKind::InvalidData)?;
            if pointer.version != QUARANTINE_RECORD_VERSION
                || pointer.repository_identity != common
                || merge_cleanup_pointer_path(&common, staging)? != path
                || merge_cleanup_staging_root(repo, parent)? != root
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            match merge_cleanup_metadata(root)? {
                Some(metadata) if metadata.is_dir() => {}
                None => {}
                Some(_) => return Err(std::io::ErrorKind::InvalidData.into()),
            }
            let journal = merge_cleanup_journal_path(staging)?;
            if merge_cleanup_metadata(&journal)?.is_some() {
                return replay_merge_cleanup_record(repo, root, &journal, &pointer);
            }
            if let Some(metadata) = merge_cleanup_metadata(staging)? {
                use std::os::unix::fs::MetadataExt;

                if !metadata.is_dir()
                    || (metadata.dev(), metadata.ino()) != pointer.staging_identity
                {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                remove_unrecorded_merge_cleanup_staging(staging, pointer.staging_identity)?;
            }
            if merge_cleanup_metadata(root)?.is_some() {
                std::fs::File::open(root)?.sync_all()?;
                remove_merge_cleanup_staging_root_after_replay(root, staging, &common)?;
            }
            std::fs::remove_file(&path)?;
            std::fs::File::open(&common)?.sync_all()?;
            remove_merge_cleanup_intent(&common, staging)
        })();
        replay.map_err(|error| Error::Git {
            operation: OPERATION,
            detail: format!("{}: {error}", path.display()),
        })?;
    }
    replay_merge_cleanup_staging_intents(repo, &common)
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

fn registered_worktree(
    repo: &Repository,
    path: &str,
    branch_name: &str,
) -> Result<git2::Worktree, Error> {
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name
            .map_err(|error| git_err(OPERATION, error))?
            .ok_or_else(|| refused(branch_name, MULTIPLE_WORKTREES))?;
        let registration = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        if registration.path().to_str() != Some(path) {
            continue;
        }
        return Ok(registration);
    }
    Err(refused(branch_name, OPERATION_ACTIVE))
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
    copy_checkout(&admin, &snapshot.path().join(ADMIN_SNAPSHOT))?;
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
    copy_checkout(&recovery.snapshot.path().join(ADMIN_SNAPSHOT), &recovery.admin)?;
    Ok(())
}

fn recreate_branch(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    branch_ref: &str,
    tip: Oid,
) -> Result<(), Error> {
    let output = command(repo, environment)?
        .arg(UPDATE_REF)
        .arg(NO_DEREF)
        .arg(branch_ref)
        .arg(tip.to_string())
        .arg(Oid::ZERO_SHA1.to_string())
        .output()
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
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
    let merge_head = Oid::from_str(merge_head_text).map_err(|error| git_err(OPERATION, error))?;
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|error| git_err(OPERATION, error))?;
    let mut candidate = None;
    for branch in branches {
        let (branch, _) = branch.map_err(|error| git_err(OPERATION, error))?;
        if branch.get().target() != Some(merge_head) {
            continue;
        }
        let name = branch
            .name()
            .map_err(|error| git_err(OPERATION, error))?
            .ok_or_else(|| refused(MERGE_HEAD, NOT_LOCAL_BRANCH))?;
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
    let repo = open_repository(repo_path)?;
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    #[cfg(unix)]
    replay_merge_cleanup_quarantines(&repo)?;
    if repo.state() != RepositoryState::Clean {
        return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
    }
    let current = validate_merge_cleanup_branch(repo_path, &candidate.branch_name)?;
    if current.tip_oid != candidate.tip_oid {
        return Err(refused(&candidate.branch_name, TIP_MOVED));
    }
    let tip = Oid::from_str(&candidate.tip_oid).map_err(|error| git_err(OPERATION, error))?;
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
            if base.id().to_string() != *base_tip_oid {
                return Err(refused(&candidate.branch_name, BASE_MOVED));
            }
            let classified = crate::branch_hygiene::classify_local_branch(
                repo_path,
                base_ref,
                &candidate.branch_name,
                crate::branch_hygiene::BranchHygieneLimits::standard(),
            )?;
            if &classified != verdict.as_ref() {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
            if !matches!(
                verdict.as_ref(),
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
            if state.is_current || !linked.is_worktree() {
                return Err(refused(&candidate.branch_name, CURRENT_BRANCH));
            }
            if state.worktree.locked {
                return Err(Error::WorktreeRemoveLocked { worktree_path: worktree.path.clone() });
            }
            check_cleanup_worktree(&linked, &worktree.path, environment, allow_ignored)?;
            if bound.is_some() {
                return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
            }
            bound = Some((worktree.path.clone(), false));
        } else if worktree.path != repo_path && !missing {
            let other = open_repository(&worktree.path)?;
            if other.state() != RepositoryState::Clean {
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
        let registration = registered_worktree(&repo, path, &candidate.branch_name)?;
        if *missing && !registration.is_prunable(None).map_err(|error| git_err(OPERATION, error))? {
            return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
        }
        Some(prepare_prune_recovery(&repo, registration, path, &candidate.branch_name)?)
    } else {
        None
    };
    let staged = if let Some((path, false)) = &bound {
        let linked = open_repository(path)?;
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
            check_cleanup_worktree(&linked, path, environment, allow_ignored)?;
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
                replay_merge_cleanup_quarantines(&repo).map_err(|restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                })?;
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
            check_cleanup_worktree(&linked, path, environment, allow_ignored)?;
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
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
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
        branch_deleted: true,
        worktree_removed: bound.map(|(path, _)| path),
        skipped_reason: None,
    })
}
