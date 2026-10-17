use std::io::Read;

use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState, WorktreeLockStatus};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{BranchHygieneVerdict, MergeCleanup};

use crate::command_failure::bounded_failure_detail;
use crate::git_environment::{GitEnvironmentPolicy, configured_hooks_path};
use crate::merge::command;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};
#[cfg(not(unix))]
use crate::staged_directory_removal::remove_snapshot_directory;
#[cfg(unix)]
use crate::staged_directory_removal::{
    QuarantineReconciliation, SnapshotRemovalPhase, StagedQuarantineIdentity,
    reconcile_snapshot_quarantine, remove_snapshot_directory_identity_bound,
    remove_snapshot_directory_recorded_with,
};
use crate::staged_directory_removal::{SnapshotEntry, SnapshotKind};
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
const STAGED_CHECKOUT: &str = "checkout";
const RECOVERY_CHECKOUT: &str = "recovery";
#[cfg(unix)]
pub const MERGE_CLEANUP_QUARANTINE_RECORD: &str = "gitvane-merge-cleanup-quarantine.json";
#[cfg(unix)]
const QUARANTINE_RECORD_VERSION: u8 = 1;
#[cfg(unix)]
const MAX_QUARANTINE_RECORD_BYTES: u64 = 64 * 1024;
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
    path: std::path::PathBuf,
    staged: (u64, u64),
    quarantine: (u64, u64),
    #[serde(default)]
    backup: Option<MergeCleanupBackupRecord>,
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupBackupRecord {
    path: std::path::PathBuf,
    identity: (u64, u64),
    directory_identity: (u64, u64),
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
            detail: bounded_failure_detail(&output.stdout, &output.stderr),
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
    Error::WorktreeRemovalPartiallySucceeded {
        worktree_path: path.to_owned(),
        branch_name: branch_name.to_owned(),
        detail,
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

fn stage_linked_worktree(path: &str, branch_name: &str) -> Result<std::path::PathBuf, Error> {
    let checkout = std::path::Path::new(path);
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
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        .keep();
    let staged = staging.join(STAGED_CHECKOUT);
    if let Err(error) = std::fs::rename(checkout, &staged) {
        std::fs::remove_dir(&staging).map_err(|cleanup_error| {
            partial_failure(path, branch_name, format!("{error}; {cleanup_error}"))
        })?;
        return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
    }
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
    recovery: &std::path::Path,
    snapshot: &std::path::Path,
    entries: &[SnapshotEntry],
    branch_name: &str,
) -> Result<(), Error> {
    let expected: std::collections::BTreeMap<_, _> =
        entries.iter().map(|entry| (entry.relative.as_path(), entry.kind)).collect();
    if expected.len() != entries.len() {
        return Err(refused(branch_name, SNAPSHOT_CHANGED));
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
            let recorded = expected
                .get(relative.as_path())
                .ok_or_else(|| refused(branch_name, SNAPSHOT_CHANGED))?;
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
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
    std::fs::remove_dir(staging)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

fn recovery_checkout(
    staged: &std::path::Path,
) -> Result<(std::path::PathBuf, Vec<SnapshotEntry>), Error> {
    let parent = staged
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() })?;
    let directory = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        .keep();
    let recovery = directory.join(RECOVERY_CHECKOUT);
    match copy_checkout(staged, &recovery) {
        Ok(entries) => Ok((recovery, entries)),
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
pub fn remove_merge_cleanup_snapshot_with(
    recovery: &std::path::Path,
    entries: &[SnapshotEntry],
    after_phase: impl FnMut(SnapshotRemovalPhase, &std::path::Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    remove_merge_cleanup_snapshot_with_backup(recovery, None, entries, after_phase)
}

#[cfg(unix)]
fn remove_merge_cleanup_snapshot_with_backup(
    recovery: &std::path::Path,
    backup: Option<&std::path::Path>,
    entries: &[SnapshotEntry],
    after_phase: impl FnMut(SnapshotRemovalPhase, &std::path::Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;

    let directory = recovery.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let record = directory.join(MERGE_CLEANUP_QUARANTINE_RECORD);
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
                identity: (metadata.dev(), metadata.ino()),
                directory_identity: (staging_metadata.dev(), staging_metadata.ino()),
            })
        })
        .transpose()?;
    remove_snapshot_directory_recorded_with(
        recovery,
        entries,
        |path, identity: StagedQuarantineIdentity| {
            let bytes = serde_json::to_vec(&MergeCleanupQuarantineRecord {
                version: QUARANTINE_RECORD_VERSION,
                path: path.to_path_buf(),
                staged: identity.staged,
                quarantine: identity.quarantine,
                backup: backup.clone(),
            })
            .map_err(std::io::Error::other)?;
            let mut file =
                std::fs::OpenOptions::new().write(true).create_new(true).open(&record)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            std::fs::File::open(directory)?.sync_all()
        },
        after_phase,
    )?;
    std::fs::remove_file(record)?;
    std::fs::File::open(directory)?.sync_all()
}

#[cfg(unix)]
fn replay_merge_cleanup_record(staging: &std::path::Path) -> std::io::Result<()> {
    use std::ffi::OsStr;

    let record_path = staging.join(MERGE_CLEANUP_QUARANTINE_RECORD);
    let descriptor = match rustix::fs::open(
        &record_path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    ) {
        Ok(descriptor) => descriptor,
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let file = std::fs::File::from(descriptor);
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_QUARANTINE_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_QUARANTINE_RECORD_BYTES {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let record: MergeCleanupQuarantineRecord =
        serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    let parent = staging.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    if record.version != QUARANTINE_RECORD_VERSION
        || record.path.parent() != Some(parent)
        || record.path.file_name().is_none_or(|name| {
            !name.as_encoded_bytes().starts_with(
                crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX.as_bytes(),
            )
        })
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let recovery = staging.join(RECOVERY_CHECKOUT);
    let identity = StagedQuarantineIdentity {
        staged: record.staged,
        quarantine: record.quarantine,
        stage_token: None,
        sidecar: None,
        holder: None,
    };
    match reconcile_snapshot_quarantine(&recovery, &record.path, &identity, None, false)? {
        QuarantineReconciliation::Removed => {}
        QuarantineReconciliation::Staged => {
            remove_snapshot_directory_identity_bound(&recovery, record.staged)?;
        }
        QuarantineReconciliation::Unrecovered => {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    if let Some(backup) = record.backup {
        let backup_staging = backup.path.parent().ok_or(std::io::ErrorKind::InvalidData)?;
        if backup.path.file_name() != Some(OsStr::new(RECOVERY_CHECKOUT))
            || backup_staging.parent() != Some(parent)
            || backup_staging
                .file_name()
                .is_none_or(|name| !name.as_encoded_bytes().starts_with(STAGING_PREFIX.as_bytes()))
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        match std::fs::symlink_metadata(backup_staging) {
            Ok(metadata) => {
                use std::os::unix::fs::MetadataExt;
                if !metadata.is_dir()
                    || (metadata.dev(), metadata.ino()) != backup.directory_identity
                {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                remove_snapshot_directory_identity_bound(&backup.path, backup.identity)?;
                std::fs::remove_dir(backup_staging)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    std::fs::remove_file(record_path)?;
    std::fs::remove_dir(staging)?;
    std::fs::File::open(parent)?.sync_all()
}

#[cfg(unix)]
pub(crate) fn replay_merge_cleanup_quarantines(repo: &Repository) -> Result<(), Error> {
    use std::os::unix::ffi::OsStrExt;

    let mut parents = std::collections::BTreeSet::new();
    if let Some(workdir) = repo.workdir()
        && let Some(parent) = workdir.parent()
    {
        parents.insert(parent.to_path_buf());
    }
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?.ok_or_else(|| Error::Git {
            operation: OPERATION,
            detail: OPERATION_ACTIVE.to_owned(),
        })?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        let parent = worktree.path().parent().ok_or_else(|| Error::Git {
            operation: OPERATION,
            detail: OPERATION_ACTIVE.to_owned(),
        })?;
        parents.insert(parent.to_path_buf());
    }
    for parent in parents {
        let entries = match std::fs::read_dir(&parent) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(Error::Git {
                    operation: OPERATION,
                    detail: format!("{}: {error}", parent.display()),
                });
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| Error::Git {
                operation: OPERATION,
                detail: format!("{}: {error}", parent.display()),
            })?;
            if !entry.file_name().as_bytes().starts_with(STAGING_PREFIX.as_bytes()) {
                continue;
            }
            let staging = entry.path();
            let metadata = std::fs::symlink_metadata(&staging).map_err(|error| Error::Git {
                operation: OPERATION,
                detail: format!("{}: {error}", staging.display()),
            })?;
            if !metadata.is_dir() {
                continue;
            }
            replay_merge_cleanup_record(&staging).map_err(|error| Error::Git {
                operation: OPERATION,
                detail: format!("{}: {error}", staging.display()),
            })?;
        }
    }
    Ok(())
}

fn remove_backup_checkout(backup: &std::path::Path) -> Result<(), Error> {
    let directory = backup
        .parent()
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() })?;
    std::fs::remove_dir_all(directory)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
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
            detail: bounded_failure_detail(&output.stdout, &output.stderr),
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
    let repo = open_repository(repo_path)?;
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
        let (backup, entries) = match recovery_checkout(&staging) {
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
        if let Err(error) = std::fs::rename(&staging, &recovery) {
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
            return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
        }
        let removal = (|| -> Result<(), Error> {
            linked.set_workdir(&recovery, false).map_err(|error| git_err(OPERATION, error))?;
            check_cleanup_worktree(&linked, path, environment, allow_ignored)?;
            match std::fs::symlink_metadata(path) {
                Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
                }
            }
            verify_snapshot_checkout(&recovery, &backup, &entries, &candidate.branch_name)?;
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
            return Err(error);
        }
        let removal = (|| -> Result<(), Error> {
            #[cfg(unix)]
            let removed = remove_merge_cleanup_snapshot_with_backup(
                &recovery,
                Some(&backup),
                &entries,
                |_, _| Ok(()),
            );
            #[cfg(not(unix))]
            let removed = remove_snapshot_directory(&recovery, &entries);
            removed.map_err(|error| {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    refused(&candidate.branch_name, SNAPSHOT_CHANGED)
                } else {
                    Error::Git { operation: OPERATION, detail: error.to_string() }
                }
            })?;
            let directory = recovery.parent().ok_or_else(|| Error::Git {
                operation: OPERATION,
                detail: OPERATION_ACTIVE.to_owned(),
            })?;
            std::fs::remove_dir(directory)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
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
        Some((linked, backup))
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
                    detail: bounded_failure_detail(&output.stdout, &output.stderr),
                })
            }
        });
    if let Err(error) = deletion {
        if let (Some((path, false)), Some((linked, backup))) = (&bound, &staged) {
            restore_recovery_checkout(linked, path, backup, &branch_ref).map_err(
                |restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                },
            )?;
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
            if let Some((linked, backup)) = &staged
                && let Err(restore_error) =
                    restore_recovery_checkout(linked, path, backup, &branch_ref)
            {
                restoration_errors.push(format!(
                    "checkout restoration failed: {restore_error}; backup at {}",
                    backup.display()
                ));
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
        if let Some((_, backup)) = &staged {
            remove_backup_checkout(backup).map_err(|error| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; backup retained at {}", backup.display()),
                )
            })?;
        }
    }
    Ok(MergeCleanup {
        branch_deleted: true,
        worktree_removed: bound.map(|(path, _)| path),
        skipped_reason: None,
    })
}
