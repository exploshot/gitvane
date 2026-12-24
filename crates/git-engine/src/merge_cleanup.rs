use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};

use git2::{
    BranchType, Delta, DiffDelta, DiffOptions, ErrorCode, Index, IndexEntry,
    IndexEntryExtendedFlag, IndexEntryFlag, Oid, Repository, RepositoryState, WorktreeLockStatus,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, MergeCleanupCheck as CleanupCheck};
use shared_types::{BranchHygieneVerdict, MergeCleanup};

use crate::diff::head_tree;
use crate::external_filter::with_clean_filters;
use crate::git_environment::{GitEnvironmentPolicy, optional_config};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository, open_repository_path};
use crate::staged_directory_removal::{FINDER_FILE, SnapshotEntry, SnapshotKind, VerifiedCheckout};
#[cfg(unix)]
use crate::staged_directory_removal::{
    MAX_STAGED_TREE_DEPTH, QuarantineReconciliation, SNAPSHOT_ROOT_QUARANTINE_NAME,
    StagedQuarantineIdentity, reconcile_recorded_snapshot_quarantine,
    record_staged_checkout_snapshot, remove_recorded_snapshot_directory,
    remove_staged_directory_until_done, remove_staged_directory_without_checkout,
};
use crate::status::worktree_ignored_path_count;
use crate::submodule_removal::submodule_history_block;
#[cfg(unix)]
use crate::worktrees::{RemovalIdentity, move_to_removal_staging, removal_identity};
use crate::worktrees::{
    StagedWorktreeRemoval, finish_staged_worktree_removal, get_worktree_state, list_worktrees,
    refuse_nested_worktree,
};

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
const REBASE_BRANCH_FILES: [&str; 3] =
    ["rebase-merge/head-name", "rebase-merge/update-refs", "rebase-apply/head-name"];
const BISECT_START: &str = "BISECT_START";
const MAX_OPERATION_CLAIM_LINE_BYTES: u64 = 4096;
const OPERATION_CLAIM_LINE_TOO_LONG: &str = "operation claim file line exceeds its bound";
const REF_OPERATION: &str = "find checked out branches";
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubmoduleStatus {
    Include,
    Ignore,
}

const MODULES_DIRECTORY: &str = "modules";
const GITLINK_MODE: u32 = 0o160000;
const GITDIR_FILE_PREFIX: &str = "gitdir: ";
const GITDIR_FILE_INVALID: &str = "initialized submodule has an unreadable gitdir file";
const CHECKOUT_REQUIRED: &str = "linked worktree has no checkout directory";
const SUBMODULE_GIT_ENTRY: &str = ".git";
const TRUST_CTIME: &str = "[core]\ntrustctime = true\n";
const SPARSE_CHECKOUT_KEY: &str = "core.sparseCheckout";
const DIRECTORY_SUFFIX: &[u8] = b"/";
const HOOK_NAME: &str = "reference-transaction";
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
const HEAD_REFERENCE: &str = "HEAD";
#[cfg(unix)]
const HEAD_DETACH_REFLOG_PREFIX: &str = "checkout: moving from ";
#[cfg(unix)]
const HEAD_DETACH_REFLOG_SEPARATOR: &str = " to ";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
#[cfg(unix)]
const WORKTREE_ADMIN_GITDIR: &str = "gitdir";
#[cfg(unix)]
const ADMIN_INDEX: &str = "index";
#[cfg(unix)]
const ADMIN_COMMONDIR: &str = "commondir";
#[cfg(unix)]
const ADMIN_LOGS: &str = "logs";
#[cfg(unix)]
const MAX_HEAD_LOG_BYTES: u64 = 16 * 1024 * 1024;
#[cfg(unix)]
const ADMIN_HEAD_LOG: &str = "logs/HEAD";
#[cfg(unix)]
const ADMIN_REFS: &str = "refs";
#[cfg(unix)]
const ADMIN_LOCKED: &str = "locked";
#[cfg(unix)]
const ADMIN_DISPOSABLE_FILES: [&str; 4] =
    ["COMMIT_EDITMSG", "FETCH_HEAD", "ORIG_HEAD", "gitvane-status-refresh"];
#[cfg(unix)]
const SYMBOLIC_HEAD_PREFIX: &str = "ref: ";
const ADMIN_SNAPSHOT: &str = "admin";
const PARTIAL_ADMIN: &str = "partial-admin";
const READ_ONLY_ADMIN: &str = "linked worktree registration cannot be removed";

fn cleanup_git_error(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn cleanup_operation_active() -> Error {
    Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() }
}

pub(crate) fn invalid_cleanup(path: &Path, check: CleanupCheck) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        Error::MergeCleanupValidation { path: path.to_path_buf(), check },
    )
}

#[cfg(unix)]
pub(crate) fn staged_tree_depth_path(error: &io::Error) -> Option<&Path> {
    match error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) {
        Some(Error::MergeCleanupValidation { path, check })
            if *check == CleanupCheck::StagedTreeDepth =>
        {
            Some(path)
        }
        _ => None,
    }
}

#[cfg(unix)]
pub(crate) fn is_staged_tree_depth_error(error: &io::Error) -> bool {
    staged_tree_depth_path(error).is_some()
}

#[cfg(unix)]
fn cleanup_step(path: &Path, check: CleanupCheck, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        Error::MergeCleanupRecovery { path: path.to_path_buf(), check, source: source.into() },
    )
}

#[cfg(unix)]
fn restore_checkout_head(record: &MergeCleanupQuarantineRecord) -> io::Result<()> {
    let linked = open_repository_path(&record.checkout).map_err(|error| {
        cleanup_step(&record.checkout, CleanupCheck::RepositoryOpen, io::Error::other(error))
    })?;
    linked.set_head(&record.branch_ref).map_err(|error| {
        cleanup_step(&record.checkout, CleanupCheck::HeadRestore, io::Error::other(error))
    })?;
    Ok(())
}

#[cfg(unix)]
fn sync_cleanup_directory(path: &Path) -> io::Result<()> {
    let directory = std::fs::File::open(path)
        .map_err(|error| cleanup_step(path, CleanupCheck::DirectoryOpen, error))?;
    directory.sync_all().map_err(|error| cleanup_step(path, CleanupCheck::DirectorySync, error))
}

#[cfg(unix)]
fn rename_cleanup_checkout(source: &Path, target: &Path) -> io::Result<()> {
    clear_finder_metadata_destination(target)?;
    std::fs::rename(source, target).map_err(|error| {
        cleanup_step(
            target,
            CleanupCheck::CheckoutRestore,
            cleanup_step(source, CleanupCheck::CheckoutRestore, error),
        )
    })
}

#[cfg(unix)]
fn validate_cleanup(valid: bool, path: &Path, check: CleanupCheck) -> io::Result<()> {
    if valid { Ok(()) } else { Err(invalid_cleanup(path, check)) }
}

#[cfg(unix)]
fn read_merge_cleanup_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let bytes = read_merge_cleanup_bytes(path, MAX_QUARANTINE_RECORD_BYTES)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| cleanup_step(path, CleanupCheck::JsonDecode, io::Error::other(error)))
}

#[cfg(unix)]
fn read_merge_cleanup_bytes(path: &Path, bound: u64) -> io::Result<Vec<u8>> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|error| cleanup_step(path, CleanupCheck::RecordOpen, io::Error::from(error)))?;
    let file = std::fs::File::from(descriptor);
    validate_cleanup(
        file.metadata()
            .map_err(|error| cleanup_step(path, CleanupCheck::Metadata, error))?
            .is_file(),
        path,
        CleanupCheck::RegularFile,
    )?;
    let mut bytes = Vec::new();
    file.take(bound + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| cleanup_step(path, CleanupCheck::RecordRead, error))?;
    validate_cleanup(bytes.len() as u64 <= bound, path, CleanupCheck::RecordBound)?;
    Ok(bytes)
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupQuarantineRecord {
    version: u8,
    repository_identity: PathBuf,
    staging: PathBuf,
    staging_identity: (u64, u64),
    checkout: PathBuf,
    checkout_identity: (u64, u64),
    branch_ref: String,
    backup: Option<MergeCleanupBackupRecord>,
    quarantine: Option<MergeCleanupQuarantine>,
    #[serde(default)]
    snapshot: Option<Vec<SnapshotEntry>>,
}

#[cfg(unix)]
impl MergeCleanupQuarantineRecord {
    fn checkout_candidates(&self) -> impl Iterator<Item = PathBuf> + '_ {
        [
            self.checkout.clone(),
            self.staging.join(STAGED_CHECKOUT),
            self.staging.join(RECOVERY_CHECKOUT),
        ]
        .into_iter()
        .chain(self.backup.iter().map(|backup| backup.path.clone()))
    }
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupJournalPointer {
    version: u8,
    repository_identity: PathBuf,
    staging: PathBuf,
    staging_identity: (u64, u64),
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupStagingIntent {
    version: u8,
    repository_identity: PathBuf,
    staging: PathBuf,
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupQuarantine {
    path: PathBuf,
    staged: (u64, u64),
    quarantine: (u64, u64),
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupBackupRecord {
    path: PathBuf,
    identity: Option<(u64, u64)>,
    directory_identity: Option<(u64, u64)>,
    #[serde(default)]
    snapshot: Option<Vec<SnapshotEntry>>,
}

#[cfg(unix)]
fn merge_cleanup_identity(repo: &Repository) -> io::Result<PathBuf> {
    repo.commondir()
        .canonicalize()
        .map_err(|error| cleanup_step(repo.commondir(), CleanupCheck::Canonicalize, error))
}

#[cfg(unix)]
fn merge_cleanup_staging_root(repo: &Repository, parent: &Path) -> io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;

    let parent = parent
        .canonicalize()
        .map_err(|error| cleanup_step(parent, CleanupCheck::Canonicalize, error))?;
    let identity = merge_cleanup_identity(repo)?;
    let digest = Sha256::digest(identity.as_os_str().as_bytes());
    Ok(parent.join(format!("{STAGING_ROOT_PREFIX}{digest:x}")))
}

#[cfg(unix)]
fn create_merge_cleanup_staging_root(root: &Path) -> io::Result<()> {
    match std::fs::create_dir(root) {
        Ok(()) => {
            let parent =
                root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?;
            sync_cleanup_directory(parent)?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(cleanup_step(root, CleanupCheck::DirectoryCreate, error)),
    }
    validate_cleanup(
        std::fs::symlink_metadata(root)
            .map_err(|error| cleanup_step(root, CleanupCheck::Metadata, error))?
            .is_dir(),
        root,
        CleanupCheck::Directory,
    )?;
    Ok(())
}

#[cfg(unix)]
pub fn merge_cleanup_journal_path(staging: &Path) -> io::Result<PathBuf> {
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Name))?;
    let mut journal_name = name.to_os_string();
    journal_name.push(JOURNAL_SUFFIX);
    Ok(root.join(journal_name))
}

#[cfg(unix)]
fn merge_cleanup_pointer_path(common: &Path, staging: &Path) -> io::Result<PathBuf> {
    merge_cleanup_owner_path(common, staging, JOURNAL_POINTER_PREFIX)
}

#[cfg(unix)]
fn merge_cleanup_intent_path(common: &Path, staging: &Path) -> io::Result<PathBuf> {
    merge_cleanup_owner_path(common, staging, STAGING_INTENT_PREFIX)
}

#[cfg(unix)]
fn merge_cleanup_owner_path(common: &Path, staging: &Path, prefix: &str) -> io::Result<PathBuf> {
    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Name))?;
    validate_cleanup(
        name.as_encoded_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        staging,
        CleanupCheck::StagingPrefix,
    )?;
    let mut name_with_prefix = std::ffi::OsString::from(prefix);
    name_with_prefix.push(name);
    name_with_prefix.push(JOURNAL_SUFFIX);
    Ok(common.join(name_with_prefix))
}

#[cfg(unix)]
fn write_merge_cleanup_intent(intent: &MergeCleanupStagingIntent) -> io::Result<()> {
    let path = merge_cleanup_intent_path(&intent.repository_identity, &intent.staging)?;
    let bytes = serde_json::to_vec(intent)
        .map_err(|error| cleanup_step(&path, CleanupCheck::JsonEncode, io::Error::other(error)))?;
    crate::atomic_write::publish(&path, &bytes, true)
        .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error))
}

#[cfg(unix)]
fn read_merge_cleanup_intent(path: &Path) -> io::Result<MergeCleanupStagingIntent> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
fn remove_merge_cleanup_intent(common: &Path, staging: &Path) -> io::Result<()> {
    let path = merge_cleanup_intent_path(common, staging)?;
    if merge_cleanup_metadata(&path)?.is_none() {
        return Ok(());
    }
    let intent = read_merge_cleanup_intent(&path)?;
    validate_cleanup(intent.version == QUARANTINE_RECORD_VERSION, &path, CleanupCheck::Version)?;
    validate_cleanup(
        intent.repository_identity.as_path() == common,
        &path,
        CleanupCheck::Repository,
    )?;
    validate_cleanup(intent.staging.as_path() == staging, &path, CleanupCheck::Staging)?;
    std::fs::remove_file(&path)
        .map_err(|error| cleanup_step(&path, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(common)
}

#[cfg(unix)]
struct ForeignEntrySearch<'a> {
    roots: &'a [&'a Path],
    snapshot: &'a [SnapshotEntry],
    quarantine: Option<&'a Path>,
}

fn unrecorded_entry_requires_attention(
    name: &std::ffi::OsStr,
    regular: bool,
    metadata_only: bool,
) -> bool {
    if regular && name == FINDER_FILE {
        return false;
    }
    !metadata_only
        || name == FINDER_FILE
        || name.as_encoded_bytes().starts_with(APPLEDOUBLE_PREFIX.as_bytes())
}

fn finder_metadata_only_tree(directory: &Path) -> io::Result<bool> {
    let mut finder_only = true;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if unrecorded_entry_requires_attention(&entry.file_name(), kind.is_file(), true) {
            return Err(invalid_cleanup(&entry.path(), CleanupCheck::ForeignEntry));
        }
        finder_only &= if kind.is_dir() {
            finder_metadata_only_tree(&entry.path())?
        } else {
            kind.is_file() && entry.file_name() == FINDER_FILE
        };
    }
    Ok(finder_only)
}

fn clear_finder_metadata_destination(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
        Ok(metadata) if !metadata.is_dir() || !finder_metadata_only_tree(path)? => Ok(false),
        Ok(_) => std::fs::remove_dir_all(path).map(|()| true),
    }
}

#[cfg(unix)]
fn sorted_directory_names(directory: &Path) -> io::Result<Option<Vec<std::ffi::OsString>>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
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
    directory: &Path,
    relative: &Path,
    recorded: &std::collections::BTreeSet<&Path>,
    depth: usize,
    metadata_only: bool,
) -> io::Result<Option<PathBuf>> {
    if depth >= MAX_STAGED_TREE_DEPTH {
        return Err(invalid_cleanup(directory, CleanupCheck::StagedTreeDepth));
    }
    let Some(names) = sorted_directory_names(directory)? else {
        return Ok(None);
    };
    for name in names {
        let path = directory.join(&name);
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| cleanup_step(&path, CleanupCheck::Metadata, error))?;
        let name_relative = relative.join(&name);
        let unrecorded = !recorded.contains(name_relative.as_path());
        if unrecorded
            && unrecorded_entry_requires_attention(&name, metadata.is_file(), metadata_only)
        {
            return Ok(Some(path));
        }
        if metadata.is_dir()
            && let Some(found) =
                first_unrecorded_entry(&path, &name_relative, recorded, depth + 1, metadata_only)?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn first_unrecorded_quarantine_entry(
    quarantine: &Path,
    snapshot: &[SnapshotEntry],
    recorded: &std::collections::BTreeSet<&Path>,
    metadata_only: bool,
) -> io::Result<Option<io::Error>> {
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
                    metadata_only,
                )?
            {
                let suffix = found.strip_prefix(&path).map_err(io::Error::other)?;
                return Ok(Some(io::Error::other(Error::MergeCleanupQuarantinedEntry {
                    path: found.clone(),
                    relative: entry.relative.join(suffix),
                    check: CleanupCheck::ForeignEntry,
                })));
            }
        } else if name.to_str() != Some(SNAPSHOT_ROOT_QUARANTINE_NAME) {
            let regular = std::fs::symlink_metadata(&path)?.is_file();
            if unrecorded_entry_requires_attention(&name, regular, metadata_only) {
                return Ok(Some(invalid_cleanup(&path, CleanupCheck::ForeignEntry)));
            }
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn first_foreign_entry(
    search: &ForeignEntrySearch,
    metadata_only: bool,
) -> io::Result<Option<io::Error>> {
    let recorded = search
        .snapshot
        .iter()
        .map(|entry| entry.relative.as_path())
        .collect::<std::collections::BTreeSet<_>>();
    for root in search.roots {
        if let Some(found) =
            first_unrecorded_entry(root, Path::new(""), &recorded, 0, metadata_only)?
        {
            return Ok(Some(invalid_cleanup(&found, CleanupCheck::ForeignEntry)));
        }
    }
    match search.quarantine {
        Some(quarantine) => {
            first_unrecorded_quarantine_entry(quarantine, search.snapshot, &recorded, metadata_only)
        }
        None => Ok(None),
    }
}

#[cfg(unix)]
fn validate_cleanup_metadata(search: &ForeignEntrySearch) -> io::Result<()> {
    match first_foreign_entry(search, true)? {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(unix)]
fn blocked_by_foreign_entry(
    search: &ForeignEntrySearch,
    path: &Path,
    check: CleanupCheck,
    source: io::Error,
) -> io::Error {
    if !matches!(source.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::PermissionDenied)
    {
        return cleanup_step(path, check, source);
    }
    match first_foreign_entry(search, false) {
        Ok(Some(error)) => error,
        Ok(None) => cleanup_step(path, check, source),
        Err(enumeration) => cleanup_step(path, CleanupCheck::DirectoryRead, enumeration),
    }
}

#[cfg(unix)]
fn remove_unrecorded_merge_cleanup_staging(staging: &Path, identity: (u64, u64)) -> io::Result<()> {
    let roots = [staging];
    let search = ForeignEntrySearch { roots: &roots, snapshot: &[], quarantine: None };
    validate_cleanup_metadata(&search)?;
    if remove_staged_directory_until_done(|| {
        remove_staged_directory_without_checkout(staging, None, FINDER_FILE, identity)
    })
    .map_err(|error| {
        blocked_by_foreign_entry(&search, staging, CleanupCheck::StagingRemoval, error)
    })? {
        Ok(())
    } else {
        Err(blocked_by_foreign_entry(
            &search,
            staging,
            CleanupCheck::StagingRemoval,
            io::ErrorKind::DirectoryNotEmpty.into(),
        ))
    }
}

#[cfg(unix)]
fn write_merge_cleanup_pointer(record: &MergeCleanupQuarantineRecord) -> io::Result<()> {
    let path = merge_cleanup_pointer_path(&record.repository_identity, &record.staging)?;
    let pointer = MergeCleanupJournalPointer {
        version: record.version,
        repository_identity: record.repository_identity.clone(),
        staging: record.staging.clone(),
        staging_identity: record.staging_identity,
    };
    let bytes = serde_json::to_vec(&pointer)
        .map_err(|error| cleanup_step(&path, CleanupCheck::JsonEncode, io::Error::other(error)))?;
    crate::atomic_write::publish(&path, &bytes, true)
        .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error))
}

#[cfg(unix)]
fn read_merge_cleanup_pointer(path: &Path) -> io::Result<MergeCleanupJournalPointer> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
fn write_merge_cleanup_journal(
    staging: &Path,
    record: &MergeCleanupQuarantineRecord,
    replace: bool,
) -> io::Result<()> {
    use io::Write;

    let path = merge_cleanup_journal_path(staging)?;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let temporary_prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    let bytes = serde_json::to_vec(record)
        .map_err(|error| cleanup_step(&path, CleanupCheck::JsonEncode, io::Error::other(error)))?;
    validate_cleanup(
        bytes.len() as u64 <= MAX_QUARANTINE_RECORD_BYTES,
        &path,
        CleanupCheck::RecordBound,
    )?;
    if replace {
        let mut file = tempfile::Builder::new()
            .prefix(&temporary_prefix)
            .tempfile_in(root)
            .map_err(|error| cleanup_step(root, CleanupCheck::TemporaryCreate, error))?;
        file.write_all(&bytes)
            .map_err(|error| cleanup_step(file.path(), CleanupCheck::RecordWrite, error))?;
        file.as_file()
            .sync_all()
            .map_err(|error| cleanup_step(file.path(), CleanupCheck::RecordSync, error))?;
        file.persist(&path)
            .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error.error))?;
        sync_cleanup_directory(root)
    } else {
        crate::atomic_write::publish_prefixed(&path, &bytes, true, &temporary_prefix)
            .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error))
    }
}

#[cfg(unix)]
fn merge_cleanup_journal_temporary_prefix(staging: &Path) -> io::Result<String> {
    let name = staging
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Utf8Name))?;
    let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
    validate_cleanup(
        nonce.is_some_and(|bytes| {
            bytes.len() == STAGING_NONCE_BYTES * 2
                && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
        }),
        staging,
        CleanupCheck::StagingNonce,
    )?;
    Ok(format!(".{name}.tmp-"))
}

#[cfg(unix)]
fn remove_merge_cleanup_journal_temporaries(staging: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    for entry in std::fs::read_dir(root)
        .map_err(|error| cleanup_step(root, CleanupCheck::DirectoryRead, error))?
    {
        let entry =
            entry.map_err(|error| cleanup_step(root, CleanupCheck::DirectoryRead, error))?;
        let name = entry.file_name();
        let temporary_suffix = name.as_bytes().strip_prefix(prefix.as_bytes());
        let temporary = temporary_suffix.is_some_and(|suffix| {
            !suffix.is_empty() && suffix.iter().all(|byte| byte.is_ascii_alphanumeric())
        });
        if !temporary && name != FINDER_FILE {
            continue;
        }
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| cleanup_step(&entry.path(), CleanupCheck::Metadata, error))?;
        validate_cleanup(metadata.is_file(), &entry.path(), CleanupCheck::RegularFile)?;
        validate_cleanup(metadata.nlink() == 1, &entry.path(), CleanupCheck::SingleLink)?;
        std::fs::remove_file(entry.path())
            .map_err(|error| cleanup_step(&entry.path(), CleanupCheck::FileRemoval, error))?;
    }
    sync_cleanup_directory(root)
}

#[cfg(unix)]
fn read_merge_cleanup_journal(path: &Path) -> io::Result<MergeCleanupQuarantineRecord> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
fn merge_cleanup_metadata(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(cleanup_step(path, CleanupCheck::Metadata, error)),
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
            Ok(merge_heads.contains(&tip)
                || operation_claims_branch(repo.path(), &candidate.branch_name)?)
        }
        _ => operation_claims_branch(repo.path(), &candidate.branch_name),
    }
}

pub(crate) fn operation_claims_branch(admin: &Path, branch_name: &str) -> Result<bool, Error> {
    match std::fs::symlink_metadata(admin) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(operation_file_error(error)),
    }
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    for (path, expected) in REBASE_BRANCH_FILES
        .iter()
        .map(|path| (*path, branch_ref.as_bytes()))
        .chain(std::iter::once((BISECT_START, branch_name.as_bytes())))
    {
        let path = admin.join(path);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(operation_file_error(error)),
        };
        if operation_claim_file_matches(file, &path, expected, branch_name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn operation_claim_file_matches(
    file: std::fs::File,
    path: &Path,
    expected: &[u8],
    branch_name: &str,
) -> Result<bool, Error> {
    let mut reader = io::BufReader::new(file);
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take(MAX_OPERATION_CLAIM_LINE_BYTES + 1)
            .read_until(b'\n', &mut line)
            .map_err(operation_file_error)?;
        if read == 0 {
            return Ok(false);
        }
        if line.len() as u64 > MAX_OPERATION_CLAIM_LINE_BYTES {
            let detail = format!("{}: {OPERATION_CLAIM_LINE_TOO_LONG}", path.display());
            return Err(refused(branch_name, &detail));
        }
        if line.trim_ascii_end() == expected {
            return Ok(true);
        }
    }
}

fn operation_file_error(error: io::Error) -> Error {
    Error::Git { operation: REF_OPERATION, detail: error.to_string() }
}

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_owned(), detail: detail.to_owned() }
}

pub(crate) fn linked_worktree_has_changes(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    let repo = open_repository_path(linked.path())?;
    checkout_has_changes(repo, checkout_directory(linked)?, environment, untracked, submodules)
}

fn checkout_directory(linked: &Repository) -> Result<&Path, Error> {
    linked.workdir().ok_or_else(|| Error::Validation { reason: CHECKOUT_REQUIRED.to_owned() })
}

fn checkout_has_changes(
    mut repo: Repository,
    checkout: &Path,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    let git_error = |error| git_err(OPERATION, error);
    repo.set_workdir(checkout, false).map_err(git_error)?;
    let config = crate::caller_config::load_with(Some(&repo), environment, TRUST_CTIME)?;
    repo.set_config(&config).map_err(git_error)?;
    let mut index = repo.index().map_err(git_error)?;
    let mut options = DiffOptions::new();
    options.ignore_submodules(submodules == SubmoduleStatus::Ignore);
    let staged = repo
        .diff_tree_to_index(head_tree(&repo)?.as_ref(), Some(&index), Some(&mut options))
        .map_err(git_error)?;
    if staged.deltas().len() > 0 {
        return Ok(true);
    }
    if optional_config(config.get_bool(SPARSE_CHECKOUT_KEY), OPERATION)? == Some(true) {
        track_present_sparse_files(&mut index, checkout)?;
    }
    options
        .ignore_submodules(true)
        .include_untracked(untracked)
        .recurse_untracked_dirs(untracked)
        .include_ignored(untracked);
    let changed = with_clean_filters(&repo, environment, || {
        repo.diff_index_to_workdir(Some(&index), Some(&mut options)).map_err(git_error)
    })?;
    for delta in changed.deltas() {
        if is_worktree_change(&repo, &index, checkout, &delta)? {
            return Ok(true);
        }
    }
    submodules_have_changes(&index, checkout, environment, untracked, submodules)
}

fn track_present_sparse_files(index: &mut Index, checkout: &Path) -> Result<(), Error> {
    let skipped = IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
    let entries: Vec<_> =
        index.iter().filter(|entry| entry.flags_extended & skipped != 0).collect();
    for mut entry in entries {
        let path = std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?;
        match std::fs::symlink_metadata(checkout.join(path)) {
            Ok(_) => {
                entry.flags_extended &= !skipped;
                index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(cleanup_git_error(error)),
        }
    }
    Ok(())
}

fn is_worktree_change(
    repo: &Repository,
    index: &Index,
    checkout: &Path,
    delta: &DiffDelta<'_>,
) -> Result<bool, Error> {
    match (delta.status(), delta.old_file().path(), delta.new_file().path()) {
        (Delta::Deleted, Some(path), _) => {
            Ok(index.get_path(path, INDEX_STAGE_NORMAL).is_none_or(|entry| !is_hidden(&entry)))
        }
        (Delta::Ignored, _, Some(path)) => {
            let directory = delta
                .new_file()
                .path_bytes()
                .is_some_and(|bytes| bytes.ends_with(DIRECTORY_SUFFIX));
            Ok(directory
                && std::fs::exists(checkout.join(path).join(SUBMODULE_GIT_ENTRY))
                    .map_err(cleanup_git_error)?
                && !repo.is_path_ignored(path).map_err(|error| git_err(OPERATION, error))?)
        }
        (Delta::Ignored, _, None) => Ok(false),
        _ => Ok(true),
    }
}

pub(crate) fn is_hidden(entry: &IndexEntry) -> bool {
    entry.flags & IndexEntryFlag::VALID.bits() != 0
        || entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
}

fn submodules_have_changes(
    index: &Index,
    checkout: &Path,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    Ok(dirty_submodule_path(index, checkout, environment, untracked, submodules)?.is_some())
}

fn dirty_submodule_path(
    index: &Index,
    checkout: &Path,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<Option<String>, Error> {
    if submodules == SubmoduleStatus::Ignore {
        return Ok(None);
    }
    for entry in index.iter().filter(|entry| entry.mode == GITLINK_MODE && !is_hidden(entry)) {
        let relative = std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?;
        let work_tree = checkout.join(relative);
        let Some(git_dir) = submodule_git_dir(&work_tree, &work_tree)? else {
            if std::fs::exists(&work_tree).map_err(cleanup_git_error)? {
                continue;
            }
            return Ok(Some(relative.to_owned()));
        };
        let module = open_module(&git_dir)?;
        if module_head(&module)? != Some(entry.id)
            || checkout_has_changes(module, &work_tree, environment, untracked, submodules)?
        {
            return Ok(Some(relative.to_owned()));
        }
    }
    Ok(None)
}

// see NGG-4366
pub(crate) fn first_dirty_submodule(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let checkout = checkout_directory(&repo)?;
    let index = repo.index().map_err(|err| git_err(OPERATION, err))?;
    dirty_submodule_path(&index, checkout, environment, true, SubmoduleStatus::Include)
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
    if linked_worktree_has_changes(linked, environment, true, submodules)? {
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
    refuse_nested_worktree(linked, Path::new(path))?;
    match cleanup_worktree_blocker(linked, environment, submodules)? {
        Some(CleanupWorktreeBlocker::Ignored { .. }) if allow_ignored => {}
        Some(blocker) => return Err(refuse_worktree_cleanup_blocker(path, blocker)),
        None => {}
    }
    check_submodule_work(linked, path, environment)
}

fn normalized_join(base: &Path, relative: &str) -> PathBuf {
    let mut joined = PathBuf::new();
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
    work_tree: &Path,
    original_work_tree: &Path,
) -> Result<Option<PathBuf>, Error> {
    let dot_git = work_tree.join(SUBMODULE_GIT_ENTRY);
    match std::fs::symlink_metadata(&dot_git) {
        Ok(metadata) if metadata.is_dir() => return Ok(Some(dot_git)),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
    let content = std::fs::read_to_string(&dot_git).map_err(cleanup_git_error)?;
    let relative = content
        .strip_prefix(GITDIR_FILE_PREFIX)
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: GITDIR_FILE_INVALID.to_owned() })?
        .trim_end();
    Ok(Some(normalized_join(original_work_tree, relative)))
}

fn open_module(git_dir: &Path) -> Result<Repository, Error> {
    Repository::open_bare(git_dir).map_err(|error| git_err(OPERATION, error))
}

fn module_head(module: &Repository) -> Result<Option<Oid>, Error> {
    match module.refname_to_id(HEAD_REFERENCE) {
        Ok(head) => Ok(Some(head)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn check_submodule_work(
    linked: &Repository,
    original_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let checkout = checkout_directory(linked)?;
    let unsaved = |module: &Repository| {
        submodule_history_block(module, linked.path(), checkout).map(|block| block.is_some())
    };
    let index = linked.index().map_err(|error| git_err(OPERATION, error))?;
    for entry in index.iter().filter(|entry| entry.mode == GITLINK_MODE) {
        let relative = std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?;
        let work_tree = checkout.join(relative);
        let original = Path::new(original_path).join(relative);
        let Some(git_dir) = submodule_git_dir(&work_tree, &original)? else {
            let admin = linked.path().join(MODULES_DIRECTORY).join(relative);
            let present = std::fs::exists(&admin).map_err(cleanup_git_error)?;
            if present && unsaved(&open_module(&admin)?)? {
                return Err(Error::WorktreeRemoveDirty { worktree_path: original_path.to_owned() });
            }
            continue;
        };
        let module = open_module(&git_dir)?;
        if checkout_has_changes(
            open_module(&git_dir)?,
            &work_tree,
            environment,
            true,
            SubmoduleStatus::Ignore,
        )? || module_head(&module)? != Some(entry.id)
            || unsaved(&module)?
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

#[cfg(unix)]
pub fn stage_merge_cleanup_worktree_with(
    repo: &Repository,
    path: &str,
    branch_name: &str,
    branch_ref: &str,
) -> Result<PathBuf, Error> {
    let checkout = Path::new(path);
    validate_linked_worktree_for_stage(checkout, branch_name)?;
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let root = merge_cleanup_staging_root(repo, parent).map_err(cleanup_git_error)?;
    let common = merge_cleanup_identity(repo).map_err(cleanup_git_error)?;
    let mut nonce = [0_u8; STAGING_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(cleanup_git_error)?;
    let staging = root.join(format!("{STAGING_PREFIX}{:032x}", u128::from_ne_bytes(nonce)));
    let intent = MergeCleanupStagingIntent {
        version: QUARANTINE_RECORD_VERSION,
        repository_identity: common.clone(),
        staging: staging.clone(),
    };
    write_merge_cleanup_intent(&intent).map_err(cleanup_git_error)?;
    create_merge_cleanup_staging_root(&root).map_err(cleanup_git_error)?;
    std::fs::create_dir(&staging)
        .and_then(|()| std::fs::File::open(&root)?.sync_all())
        .map_err(cleanup_git_error)?;
    let checkout_metadata = std::fs::symlink_metadata(checkout).map_err(cleanup_git_error)?;
    let staging_metadata = std::fs::symlink_metadata(&staging).map_err(cleanup_git_error)?;
    use std::os::unix::fs::MetadataExt;
    let checkout_name =
        checkout.file_name().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let record = MergeCleanupQuarantineRecord {
        version: QUARANTINE_RECORD_VERSION,
        repository_identity: common,
        staging: staging.clone(),
        staging_identity: (staging_metadata.dev(), staging_metadata.ino()),
        checkout: parent.canonicalize().map_err(cleanup_git_error)?.join(checkout_name),
        checkout_identity: (checkout_metadata.dev(), checkout_metadata.ino()),
        branch_ref: branch_ref.to_owned(),
        backup: None,
        quarantine: None,
        snapshot: None,
    };
    write_merge_cleanup_pointer(&record).map_err(cleanup_git_error)?;
    write_merge_cleanup_journal(&staging, &record, false).map_err(cleanup_git_error)?;
    std::fs::File::open(&root)
        .and_then(|directory| directory.sync_all())
        .map_err(cleanup_git_error)?;
    let staged = staging.join(STAGED_CHECKOUT);
    std::fs::rename(checkout, &staged).map_err(cleanup_git_error)?;
    Ok(staged)
}

fn validate_linked_worktree_for_stage(checkout: &Path, branch_name: &str) -> Result<(), Error> {
    let mut directories = vec![checkout.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let metadata = std::fs::symlink_metadata(&directory).map_err(cleanup_git_error)?;
        if metadata.permissions().readonly() {
            return Err(refused(branch_name, READ_ONLY_CHECKOUT));
        }
        if path_is_immutable(&metadata) {
            return Err(refused(branch_name, IMMUTABLE_CHECKOUT));
        }
        for entry in std::fs::read_dir(&directory).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let metadata = std::fs::symlink_metadata(entry.path()).map_err(cleanup_git_error)?;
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
fn stage_linked_worktree(path: &str, branch_name: &str) -> Result<PathBuf, Error> {
    let checkout = Path::new(path);
    validate_linked_worktree_for_stage(checkout, branch_name)?;
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(cleanup_git_error)?
        .keep();
    let staged = staging.join(STAGED_CHECKOUT);
    std::fs::rename(checkout, &staged).map_err(cleanup_git_error)?;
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

fn link_checkout(source: &Path, target: &Path) -> Result<Vec<SnapshotEntry>, Error> {
    std::fs::create_dir(target).map_err(cleanup_git_error)?;
    let root = source.to_path_buf();
    let mut directories = vec![(source.to_path_buf(), target.to_path_buf())];
    let mut permissions = Vec::new();
    let mut entries = Vec::new();
    while let Some((source, target)) = directories.pop() {
        let metadata = std::fs::metadata(&source).map_err(cleanup_git_error)?;
        permissions.push((target.clone(), metadata.permissions()));
        for entry in std::fs::read_dir(&source).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let input = entry.path();
            let output = target.join(entry.file_name());
            let relative = input.strip_prefix(&root).map_err(cleanup_git_error)?;
            let metadata = std::fs::symlink_metadata(&input).map_err(cleanup_git_error)?;
            if metadata.is_dir() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::Directory));
                std::fs::create_dir(&output).map_err(cleanup_git_error)?;
                directories.push((input, output));
            } else if metadata.is_file() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::File));
                std::fs::hard_link(&input, &output).map_err(cleanup_git_error)?;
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
        std::fs::set_permissions(directory, permissions).map_err(cleanup_git_error)?;
    }
    for entry in &mut entries {
        entry.record(source).map_err(cleanup_git_error)?;
    }
    Ok(entries)
}

#[cfg(unix)]
fn backing_files_match(left: &Path, right: &Path) -> Result<bool, Error> {
    use std::os::unix::fs::MetadataExt;
    let left = std::fs::symlink_metadata(left).map_err(cleanup_git_error)?;
    let right = std::fs::symlink_metadata(right).map_err(cleanup_git_error)?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

#[cfg(not(unix))]
fn backing_files_match(left: &Path, right: &Path) -> Result<bool, Error> {
    let left = std::fs::symlink_metadata(left).map_err(cleanup_git_error)?;
    let right = std::fs::symlink_metadata(right).map_err(cleanup_git_error)?;
    let modified = |metadata: &std::fs::Metadata| metadata.modified().map_err(cleanup_git_error);
    Ok(left.len() == right.len() && modified(&left)? == modified(&right)?)
}

fn tracked_directory_paths(
    index: &git2::Index,
) -> Result<std::collections::BTreeSet<PathBuf>, Error> {
    let mut directories = std::collections::BTreeSet::new();
    for entry in index.iter() {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;

            PathBuf::from(std::ffi::OsStr::from_bytes(&entry.path))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?);
        directories.extend(path.ancestors().map(Path::to_path_buf));
    }
    Ok(directories)
}

fn verify_snapshot_checkout(
    linked: &Repository,
    recovery: &Path,
    snapshot: &Path,
    entries: &[SnapshotEntry],
    branch_name: &str,
    allow_ignored: bool,
) -> Result<VerifiedCheckout, Error> {
    let index = linked.index().map_err(|error| git_err(OPERATION, error))?;
    let tracked_directories =
        if allow_ignored { tracked_directory_paths(&index)? } else { Default::default() };
    let cache = std::cell::RefCell::new(std::collections::BTreeMap::new());
    let ignored = |relative: &Path, kind: SnapshotKind| -> Result<bool, Error> {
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
    let mut expected: std::collections::BTreeMap<&Path, &SnapshotEntry> =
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
        for entry in std::fs::read_dir(&directory).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let path = entry.path();
            let relative = path.strip_prefix(recovery).map_err(cleanup_git_error)?.to_path_buf();
            let metadata = std::fs::symlink_metadata(&path).map_err(cleanup_git_error)?;
            let kind = if metadata.is_dir() {
                SnapshotKind::Directory
            } else if metadata.is_file() {
                SnapshotKind::File
            } else if metadata.file_type().is_symlink() {
                SnapshotKind::Symlink
            } else {
                return Err(refused(branch_name, SNAPSHOT_CHANGED));
            };
            if !recorded_paths.contains(relative.as_path())
                && unrecorded_entry_requires_attention(&entry.file_name(), metadata.is_file(), true)
            {
                return Err(cleanup_git_error(invalid_cleanup(&path, CleanupCheck::ForeignEntry)));
            }
            if allow_ignored && ignored(&relative, kind)? {
                continue;
            }
            if matches!(kind, SnapshotKind::File)
                && entry.file_name() == FINDER_FILE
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
                    recorded.unchanged_under(recovery).map_err(cleanup_git_error)?
                        && backing_files_match(&path, &snapshot_path)?
                }
                SnapshotKind::Symlink if metadata.file_type().is_symlink() => {
                    std::fs::read_link(&path).map_err(cleanup_git_error)?
                        == std::fs::read_link(&snapshot_path).map_err(cleanup_git_error)?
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
    let verified = expected.into_values().cloned().collect();
    let discardable =
        cache.take().into_iter().filter_map(|(path, ignored)| ignored.then_some(path)).collect();
    Ok(VerifiedCheckout::new(verified, discardable))
}

#[cfg(unix)]
fn recreate_checkout_symlink(source: &Path, target: &Path) -> Result<(), Error> {
    use std::os::unix::fs::symlink;
    let destination = std::fs::read_link(source).map_err(cleanup_git_error)?;
    symlink(destination, target).map_err(cleanup_git_error)
}

#[cfg(windows)]
fn recreate_checkout_symlink(source: &Path, target: &Path) -> Result<(), Error> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let destination = std::fs::read_link(source).map_err(cleanup_git_error)?;
    let result = if source.is_dir() {
        symlink_dir(destination, target)
    } else {
        symlink_file(destination, target)
    };
    result.map_err(cleanup_git_error)
}

fn restore_staged_worktree(
    linked: &Repository,
    path: &str,
    staged: &Path,
    branch_ref: &str,
) -> Result<(), Error> {
    clear_finder_metadata_destination(Path::new(path)).map_err(cleanup_git_error)?;
    std::fs::rename(staged, path).map_err(cleanup_git_error)?;
    linked.set_head(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let staging = staged.parent().ok_or_else(cleanup_operation_active)?;
    #[cfg(unix)]
    {
        finish_merge_cleanup_stage(linked, staging).map_err(cleanup_git_error)
    }
    #[cfg(not(unix))]
    {
        std::fs::remove_dir(staging).map_err(cleanup_git_error)
    }
}

pub fn recovery_checkout_with(staged: &Path) -> Result<(PathBuf, Vec<SnapshotEntry>), Error> {
    let parent = staged.parent().and_then(Path::parent).ok_or_else(cleanup_operation_active)?;
    #[cfg(unix)]
    let directory = {
        use std::os::unix::fs::MetadataExt;

        let mut nonce = [0_u8; STAGING_NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(cleanup_git_error)?;
        let directory = parent.join(format!("{STAGING_PREFIX}{:032x}", u128::from_ne_bytes(nonce)));
        if merge_cleanup_metadata(&directory).map_err(cleanup_git_error)?.is_some() {
            return Err(Error::Git {
                operation: OPERATION,
                detail: io::Error::from(io::ErrorKind::AlreadyExists).to_string(),
            });
        }
        let staging = staged.parent().ok_or_else(cleanup_operation_active)?;
        let journal_path = merge_cleanup_journal_path(staging).map_err(cleanup_git_error)?;
        let mut record = read_merge_cleanup_journal(&journal_path).map_err(cleanup_git_error)?;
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
            .map_err(cleanup_git_error)?,
        );
        record.backup = Some(MergeCleanupBackupRecord {
            path: directory.join(RECOVERY_CHECKOUT),
            identity: None,
            directory_identity: None,
            snapshot: None,
        });
        write_merge_cleanup_journal(staging, &record, true).map_err(cleanup_git_error)?;
        std::fs::create_dir(&directory)
            .and_then(|()| sync_cleanup_directory(parent))
            .map_err(cleanup_git_error)?;
        let metadata = std::fs::symlink_metadata(&directory).map_err(cleanup_git_error)?;
        let backup = record.backup.as_mut().ok_or_else(cleanup_operation_active)?;
        backup.directory_identity = Some((metadata.dev(), metadata.ino()));
        write_merge_cleanup_journal(staging, &record, true).map_err(cleanup_git_error)?;
        directory
    };
    #[cfg(not(unix))]
    let directory = {
        let directory = tempfile::Builder::new()
            .prefix(STAGING_PREFIX)
            .tempdir_in(parent)
            .map_err(cleanup_git_error)?
            .keep();
        directory
    };
    let recovery = directory.join(RECOVERY_CHECKOUT);
    match link_checkout(staged, &recovery) {
        Ok(entries) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;

                let staging = staged.parent().ok_or_else(cleanup_operation_active)?;
                let journal_path =
                    merge_cleanup_journal_path(staging).map_err(cleanup_git_error)?;
                let mut record =
                    read_merge_cleanup_journal(&journal_path).map_err(cleanup_git_error)?;
                let backup = record.backup.as_mut().ok_or_else(cleanup_operation_active)?;
                let metadata = std::fs::symlink_metadata(&recovery).map_err(cleanup_git_error)?;
                backup.identity = Some((metadata.dev(), metadata.ino()));
                backup.snapshot = Some(
                    record_staged_checkout_snapshot(
                        &directory,
                        RECOVERY_CHECKOUT,
                        backup.directory_identity.ok_or_else(cleanup_operation_active)?,
                        (metadata.dev(), metadata.ino()),
                    )
                    .map_err(cleanup_git_error)?,
                );
                write_merge_cleanup_journal(staging, &record, true).map_err(cleanup_git_error)?;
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
pub fn move_merge_cleanup_recovery_with(staged: &Path, backup: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;

    let staging = staged.parent().ok_or_else(|| invalid_cleanup(staged, CleanupCheck::Parent))?;
    let record_path = merge_cleanup_journal_path(staging)?;
    let mut record = read_merge_cleanup_journal(&record_path)?;
    let backup_staging =
        backup.parent().ok_or_else(|| invalid_cleanup(backup, CleanupCheck::Parent))?;
    let backup_metadata = std::fs::symlink_metadata(backup)
        .map_err(|error| cleanup_step(backup, CleanupCheck::Metadata, error))?;
    let backup_staging_metadata = std::fs::symlink_metadata(backup_staging)
        .map_err(|error| cleanup_step(backup_staging, CleanupCheck::Metadata, error))?;
    validate_cleanup(record.staging == staging, &record_path, CleanupCheck::Staging)?;
    validate_cleanup(backup_metadata.is_dir(), backup, CleanupCheck::Directory)?;
    validate_cleanup(backup_staging_metadata.is_dir(), backup_staging, CleanupCheck::Directory)?;
    validate_cleanup(
        backup_staging.parent() == staging.parent(),
        backup_staging,
        CleanupCheck::Root,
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
    let recovery = staging.join(RECOVERY_CHECKOUT);
    rename_cleanup_checkout(staged, &recovery)?;
    Ok(recovery)
}

#[cfg(unix)]
fn finish_merge_cleanup_stage(repo: &Repository, staging: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let journal = merge_cleanup_journal_path(staging)?;
    let record = read_merge_cleanup_journal(&journal)?;
    let common = merge_cleanup_identity(repo)?;
    validate_cleanup(record.repository_identity == common, &journal, CleanupCheck::Repository)?;
    validate_cleanup(record.staging == staging, &journal, CleanupCheck::Staging)?;
    if let Some(backup) = &record.backup
        && backup.directory_identity.is_none()
    {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
        let name = backup_staging
            .file_name()
            .ok_or_else(|| invalid_cleanup(backup_staging, CleanupCheck::Name))?;
        let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
        validate_cleanup(
            backup.identity.is_none(),
            &backup.path,
            CleanupCheck::BackupIdentityAbsent,
        )?;
        validate_cleanup(
            backup.snapshot.is_none(),
            &backup.path,
            CleanupCheck::BackupSnapshotAbsent,
        )?;
        validate_cleanup(
            backup.path.file_name() == Some(std::ffi::OsStr::new(RECOVERY_CHECKOUT)),
            &backup.path,
            CleanupCheck::BackupName,
        )?;
        validate_cleanup(
            backup_staging.parent() == Some(root),
            backup_staging,
            CleanupCheck::Root,
        )?;
        validate_cleanup(backup_staging != staging, backup_staging, CleanupCheck::BackupSeparate)?;
        validate_cleanup(
            nonce.is_some_and(|bytes| {
                bytes.len() == STAGING_NONCE_BYTES * 2
                    && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
            }),
            backup_staging,
            CleanupCheck::StagingNonce,
        )?;
        validate_cleanup(
            merge_cleanup_metadata(&backup.path)?.is_none(),
            &backup.path,
            CleanupCheck::BackupAbsent,
        )?;
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            validate_cleanup(metadata.is_dir(), backup_staging, CleanupCheck::Directory)?;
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
        .map_err(|error| cleanup_step(&journal, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(root)?;
    remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    std::fs::remove_file(&pointer)
        .map_err(|error| cleanup_step(&pointer, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(&common)?;
    remove_merge_cleanup_intent(&common, staging)
}

#[cfg(unix)]
fn remove_merge_cleanup_staging_root_if_empty(root: &Path) -> io::Result<()> {
    match std::fs::remove_dir(root) {
        Ok(()) => sync_cleanup_directory(
            root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?,
        ),
        Err(error)
            if error.kind() == io::ErrorKind::DirectoryNotEmpty
                || error.kind() == io::ErrorKind::NotFound =>
        {
            Ok(())
        }
        Err(error) => Err(cleanup_step(root, CleanupCheck::DirectoryRemoval, error)),
    }
}

#[cfg(unix)]
fn remove_merge_cleanup_staging_root_after_replay(root: &Path, staging: &Path) -> io::Result<()> {
    remove_merge_cleanup_journal_temporaries(staging)?;
    remove_merge_cleanup_staging_root_if_empty(root)
}

#[cfg(unix)]
fn record_incomplete_merge_cleanup_backup(
    record: &mut MergeCleanupQuarantineRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(backup) = &record.backup else {
        return Ok(());
    };
    match (backup.identity, backup.snapshot.as_ref()) {
        (Some(_), Some(_)) => return Ok(()),
        (None, None) => {}
        _ => return Err(invalid_cleanup(&backup.path, CleanupCheck::BackupState)),
    }
    let Some(backup_metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    validate_cleanup(backup_metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
    let source = match &record.snapshot {
        Some(source) => std::borrow::Cow::Borrowed(source),
        None => {
            let checkout_parent = record
                .checkout
                .parent()
                .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Parent))?;
            let checkout_name = record
                .checkout
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Utf8Name))?;
            let parent_metadata = std::fs::symlink_metadata(checkout_parent)
                .map_err(|error| cleanup_step(checkout_parent, CleanupCheck::Metadata, error))?;
            validate_cleanup(parent_metadata.is_dir(), checkout_parent, CleanupCheck::Directory)?;
            std::borrow::Cow::Owned(
                record_staged_checkout_snapshot(
                    checkout_parent,
                    checkout_name,
                    (parent_metadata.dev(), parent_metadata.ino()),
                    record.checkout_identity,
                )
                .map_err(|error| {
                    cleanup_step(&record.checkout, CleanupCheck::SnapshotRecording, error)
                })?,
            )
        }
    };
    let backup_staging =
        backup.path.parent().ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
    let snapshot = record_staged_checkout_snapshot(
        backup_staging,
        RECOVERY_CHECKOUT,
        backup
            .directory_identity
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupDirectoryIdentity))?,
        (backup_metadata.dev(), backup_metadata.ino()),
    )
    .map_err(|error| cleanup_step(&backup.path, CleanupCheck::SnapshotRecording, error))?;
    let source_entries = source
        .iter()
        .map(|entry| (entry.relative.clone(), std::mem::discriminant(&entry.kind)))
        .collect::<std::collections::BTreeMap<_, _>>();
    for entry in &snapshot {
        validate_cleanup(
            source_entries.get(&entry.relative) == Some(&std::mem::discriminant(&entry.kind)),
            &backup.path.join(&entry.relative),
            CleanupCheck::BackupSnapshotEntry,
        )?;
    }
    let backup = record
        .backup
        .as_mut()
        .ok_or_else(|| invalid_cleanup(&record.staging, CleanupCheck::BackupPresent))?;
    backup.identity = Some((backup_metadata.dev(), backup_metadata.ino()));
    backup.snapshot = Some(snapshot);
    write_merge_cleanup_journal(&record.staging, record, true)
}

#[cfg(unix)]
fn validate_merge_cleanup_scope(
    repo: &Repository,
    root: &Path,
    journal: &Path,
    pointer: &MergeCleanupJournalPointer,
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<PendingMergeCleanupScope> {
    use std::os::unix::ffi::OsStrExt;

    let staging = record.staging.clone();
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?;
    let staging_name =
        staging.file_name().ok_or_else(|| invalid_cleanup(&staging, CleanupCheck::Name))?;
    validate_cleanup(
        record.repository_identity == merge_cleanup_identity(repo)?,
        journal,
        CleanupCheck::Repository,
    )?;
    validate_cleanup(record.staging == pointer.staging, journal, CleanupCheck::Staging)?;
    validate_cleanup(
        record.staging_identity == pointer.staging_identity,
        journal,
        CleanupCheck::PointerJournalIdentity,
    )?;
    validate_cleanup(staging.parent() == Some(root), &staging, CleanupCheck::Root)?;
    validate_cleanup(
        staging_name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        &staging,
        CleanupCheck::StagingPrefix,
    )?;
    validate_cleanup(
        merge_cleanup_journal_path(&staging)? == journal,
        journal,
        CleanupCheck::JournalPath,
    )?;
    validate_cleanup(
        record.checkout.parent() == Some(parent),
        &record.checkout,
        CleanupCheck::CheckoutParent,
    )?;
    validate_cleanup(record.checkout.file_name().is_some(), &record.checkout, CleanupCheck::Name)?;
    validate_cleanup(
        record.branch_ref.starts_with(LOCAL_BRANCH_REF_PREFIX)
            && git2::Reference::is_valid_name(&record.branch_ref),
        journal,
        CleanupCheck::LocalBranch,
    )?;
    Ok(PendingMergeCleanupScope {
        validated: true,
        checkout: Some(record.checkout.clone()),
        branch_ref: Some(record.branch_ref.clone()),
        ..Default::default()
    })
}

#[cfg(unix)]
fn validate_merge_cleanup_directories(record: &MergeCleanupQuarantineRecord) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    if let Some(metadata) = merge_cleanup_metadata(&record.staging)? {
        validate_cleanup(metadata.is_dir(), &record.staging, CleanupCheck::Directory)?;
        validate_cleanup(
            (metadata.dev(), metadata.ino()) == record.staging_identity,
            &record.staging,
            CleanupCheck::StagingIdentity,
        )?;
    }
    if let Some(metadata) = merge_cleanup_metadata(&record.checkout)? {
        validate_cleanup(metadata.is_dir(), &record.checkout, CleanupCheck::Directory)?;
        let identity = (metadata.dev(), metadata.ino());
        validate_cleanup(
            identity == record.checkout_identity
                || record.backup.as_ref().is_some_and(|backup| backup.identity == Some(identity)),
            &record.checkout,
            CleanupCheck::CheckoutIdentity,
        )?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_guarded_checkout(
    path: &Path,
    identity: (u64, u64),
    snapshot: &[SnapshotEntry],
) -> io::Result<()> {
    validate_cleanup_metadata(&ForeignEntrySearch { roots: &[path], snapshot, quarantine: None })?;
    let mut ordered = snapshot.to_vec();
    ordered.sort_by_key(|entry| entry.relative == Path::new(CHECKOUT_GITLINK));
    remove_recorded_snapshot_directory(path, identity, &ordered)
        .map_err(|error| cleanup_step(path, CleanupCheck::SnapshotRemoval, error))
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
    checkout: &Path,
) -> io::Result<ReplayDestination> {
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
    root: &Path,
    journal: &Path,
    pointer: &MergeCleanupJournalPointer,
    scope: &mut PendingMergeCleanupScope,
) -> io::Result<()> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let mut record = read_merge_cleanup_journal(journal)?;
    validate_cleanup(record.version == QUARANTINE_RECORD_VERSION, journal, CleanupCheck::Version)?;
    let mut validated_scope = validate_merge_cleanup_scope(repo, root, journal, pointer, &record)?;
    validate_merge_cleanup_directories(&record)?;
    let staging = record.staging.clone();
    if let Some(backup) = &record.backup {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
        validate_cleanup(
            backup.path.file_name() == Some(OsStr::new(RECOVERY_CHECKOUT)),
            &backup.path,
            CleanupCheck::BackupName,
        )?;
        validate_cleanup(
            backup_staging.parent() == Some(root),
            backup_staging,
            CleanupCheck::Root,
        )?;
        validate_cleanup(
            backup_staging != staging.as_path(),
            backup_staging,
            CleanupCheck::BackupSeparate,
        )?;
        validate_cleanup(
            backup_staging
                .file_name()
                .is_some_and(|name| name.as_bytes().starts_with(STAGING_PREFIX.as_bytes())),
            backup_staging,
            CleanupCheck::StagingPrefix,
        )?;
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            validate_cleanup(metadata.is_dir(), backup_staging, CleanupCheck::Directory)?;
            if let Some(identity) = backup.directory_identity {
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    backup_staging,
                    CleanupCheck::BackupDirectoryMatch,
                )?;
            }
        }
        if backup.directory_identity.is_none() {
            validate_cleanup(
                backup.identity.is_none(),
                &backup.path,
                CleanupCheck::BackupIdentityAbsent,
            )?;
            validate_cleanup(
                backup.snapshot.is_none(),
                &backup.path,
                CleanupCheck::BackupSnapshotAbsent,
            )?;
            validate_cleanup(
                merge_cleanup_metadata(&backup.path)?.is_none(),
                &backup.path,
                CleanupCheck::BackupAbsent,
            )?;
        } else if let Some(metadata) = merge_cleanup_metadata(&backup.path)? {
            validate_cleanup(metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
            if let Some(identity) = backup.identity {
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &backup.path,
                    CleanupCheck::CheckoutIdentity,
                )?;
            }
        }
    }
    if let Some(quarantine) = &record.quarantine {
        validate_cleanup(
            quarantine.path.parent() == Some(staging.as_path()),
            &quarantine.path,
            CleanupCheck::QuarantineParent,
        )?;
        validate_cleanup(
            quarantine.path.file_name().is_some_and(|name| {
                name.as_bytes().starts_with(
                    crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX.as_bytes(),
                )
            }),
            &quarantine.path,
            CleanupCheck::QuarantinePrefix,
        )?;
        validate_cleanup(
            quarantine.staged == record.checkout_identity,
            &quarantine.path,
            CleanupCheck::QuarantineIdentity,
        )?;
    }
    let staged = staging.join(STAGED_CHECKOUT);
    let recovery = staging.join(RECOVERY_CHECKOUT);
    let branch_exists = match repo.find_reference(&record.branch_ref) {
        Ok(_) => true,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => {
            return Err(cleanup_step(journal, CleanupCheck::BranchLookup, io::Error::other(error)));
        }
    };
    if let Some(quarantine) = &record.quarantine {
        let moved_root = quarantine.path.join(SNAPSHOT_ROOT_QUARANTINE_NAME);
        let snapshot = record
            .snapshot
            .as_deref()
            .ok_or_else(|| invalid_cleanup(journal, CleanupCheck::SnapshotPresent))?;
        validate_cleanup_metadata(&ForeignEntrySearch {
            roots: &[&recovery, &moved_root],
            snapshot,
            quarantine: Some(&quarantine.path),
        })?;
    }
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
            CleanupCheck::BranchIdentity,
        )?;
    } else if let Some(backup) = &record.backup {
        validate_cleanup(
            clear_finder_metadata_destination(&record.checkout)?,
            &record.checkout,
            CleanupCheck::CheckoutAbsent,
        )?;
        validate_pruned_merge_cleanup_backup(repo, backup)?;
    }
    if let Some(quarantine) = &record.quarantine
        && quarantine.quarantine == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
    {
        validate_cleanup(record.snapshot.is_some(), journal, CleanupCheck::SnapshotPresent)?;
        let reconciled = crate::staged_directory_removal::reconcile_pending_quarantine(
            &recovery,
            &quarantine.path,
            record.checkout_identity,
            false,
        )
        .map_err(|error| cleanup_step(&quarantine.path, CleanupCheck::QuarantineStaged, error))?;
        validate_cleanup(
            matches!(reconciled, QuarantineReconciliation::Staged),
            &quarantine.path,
            CleanupCheck::QuarantineStaged,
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
            CleanupCheck::CheckoutIdentity,
        )?;
    }
    if branch_exists && let (Some(backup), Some(_)) = (&record.backup, &record.quarantine) {
        let identity = backup
            .identity
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupIdentity))?;
        match merge_cleanup_metadata(&record.checkout)? {
            Some(metadata) => {
                validate_cleanup(metadata.is_dir(), &record.checkout, CleanupCheck::Directory)?;
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &record.checkout,
                    CleanupCheck::CheckoutIdentity,
                )?;
            }
            None => {
                let metadata = merge_cleanup_metadata(&backup.path)?
                    .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::CheckoutPresent))?;
                validate_cleanup(metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &backup.path,
                    CleanupCheck::CheckoutIdentity,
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
            CleanupCheck::StagedAbsent,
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
            .ok_or_else(|| invalid_cleanup(&record.staging, CleanupCheck::SnapshotPresent))?;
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
                CleanupCheck::QuarantineRemoved,
                error,
            )
        })? {
            QuarantineReconciliation::Removed => {}
            QuarantineReconciliation::Staged | QuarantineReconciliation::Unrecovered => {
                return Err(invalid_cleanup(&quarantine.path, CleanupCheck::QuarantineRemoved));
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
            CleanupCheck::SingleCheckout,
        )?;
        let destination = replay_destination(record.backup.as_ref(), &record.checkout)?;
        let finished =
            !restores_checkout || matches!(destination, ReplayDestination::RestoredBackup(_));
        if let (Some(moved), true) = (moved, finished) {
            let snapshot = record
                .snapshot
                .as_deref()
                .ok_or_else(|| invalid_cleanup(&record.staging, CleanupCheck::SnapshotPresent))?;
            remove_guarded_checkout(moved, record.checkout_identity, snapshot)?;
        } else if let Some(moved) = moved {
            let metadata = std::fs::symlink_metadata(moved)
                .map_err(|error| cleanup_step(moved, CleanupCheck::Metadata, error))?;
            validate_cleanup(metadata.is_dir(), moved, CleanupCheck::Directory)?;
            validate_cleanup(
                (metadata.dev(), metadata.ino()) == record.checkout_identity,
                moved,
                CleanupCheck::CheckoutIdentity,
            )?;
            validate_cleanup(
                clear_finder_metadata_destination(&record.checkout)?,
                &record.checkout,
                CleanupCheck::CheckoutAbsent,
            )?;
            rename_cleanup_checkout(moved, &record.checkout)?;
        }
        if branch_exists {
            let metadata = merge_cleanup_metadata(&record.checkout)?
                .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::CheckoutPresent))?;
            validate_cleanup(metadata.is_dir(), &record.checkout, CleanupCheck::Directory)?;
            validate_cleanup(
                (metadata.dev(), metadata.ino())
                    == destination.expected_identity(record.checkout_identity),
                &record.checkout,
                CleanupCheck::CheckoutIdentity,
            )?;
            restore_checkout_head(&record)?;
        }
    }
    record_incomplete_merge_cleanup_backup(&mut record)?;
    if let Some(backup) = &record.backup {
        remove_recorded_merge_cleanup_backup(backup, &record.checkout)?;
    }
    finish_merge_cleanup_stage(repo, &staging)
}

#[cfg(unix)]
fn remove_recorded_merge_cleanup_backup(
    backup: &MergeCleanupBackupRecord,
    retained: &Path,
) -> io::Result<()> {
    let backup_staging =
        backup.path.parent().ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
    if merge_cleanup_metadata(backup_staging)?.is_some()
        && let Some(directory_identity) = backup.directory_identity
    {
        if merge_cleanup_metadata(&backup.path)?.is_some() {
            let snapshot = backup
                .snapshot
                .as_ref()
                .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupSnapshot))?;
            let mut snapshot = snapshot.clone();
            for entry in &mut snapshot {
                entry.refresh_retained_file(&backup.path, retained)?;
            }
            remove_guarded_checkout(
                &backup.path,
                backup
                    .identity
                    .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupIdentity))?,
                &snapshot,
            )?;
        }
        remove_unrecorded_merge_cleanup_staging(backup_staging, directory_identity)?;
    }
    Ok(())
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
    checkout: Option<PathBuf>,
    branch_ref: Option<String>,
    claimed_branch_ref: Option<String>,
}

#[cfg(unix)]
impl PendingMergeCleanupScope {
    fn names_only(&self) -> bool {
        !self.validated && !self.named
    }

    fn is_leftover_snapshot(&self) -> bool {
        self.named
            && self.checkout.is_none()
            && self.branch_ref.is_none()
            && self.claimed_branch_ref.is_none()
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

    pub(crate) fn reserves_checkout(&self, checkout: &Path) -> Result<bool, Error> {
        for (scope, _) in &self.pending {
            if scope.names_only() {
                return Ok(true);
            }
            if let Some(reserved) = &scope.checkout
                && (reserved == checkout || names_same_checkout(reserved, checkout)?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn permits_unrelated_missing_detached_checkout(
        &self,
        repo: &Repository,
        checkout: &Path,
        branch_name: &str,
        head_available: bool,
    ) -> Result<bool, Error> {
        let mut matched = false;
        for (scope, _) in &self.pending {
            if scope.checkout.as_deref().is_some_and(|path| path != checkout)
                || scope.is_leftover_snapshot()
            {
                continue;
            }
            if !scope.validated || scope.checkout.is_none() {
                return Ok(false);
            }
            let Some(claimed) = scope
                .claimed_branch_ref
                .as_deref()
                .and_then(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
            else {
                return Ok(false);
            };
            if claimed == branch_name {
                return Ok(false);
            }
            matched = true;
        }
        for name in repo.worktrees().map_err(|error| git_err(OPERATION, error))?.iter() {
            let name = name.map_err(|error| git_err(OPERATION, error))?;
            let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
            let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
            if (worktree.path() == checkout || names_same_checkout(worktree.path(), checkout)?)
                && operation_claims_branch(&admin, branch_name)?
            {
                return Ok(false);
            }
        }
        Ok(matched || head_available)
    }

    pub(crate) fn check_target(
        &self,
        repo: &Repository,
        checkout: Option<&Path>,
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
        checkout: &Path,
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
        path: &Path,
        scope: PendingMergeCleanupScope,
        replay: io::Result<bool>,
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

#[cfg(unix)]
fn cleanup_replay_requires_abandonment(source: &io::Error) -> bool {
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
                    check: CleanupCheck::RegistrationMissing
                        | CleanupCheck::CheckoutIdentity
                        | CleanupCheck::BackupDirectoryMatch
                        | CleanupCheck::StagingIdentity,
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
fn cleanup_recovery_error(path: &Path, source: io::Error) -> Error {
    Error::MergeCleanupRecovery {
        path: path.to_path_buf(),
        check: CleanupCheck::Replay,
        source: source.into(),
    }
}

#[cfg(unix)]
fn read_validated_merge_cleanup_intent(
    repo: &Repository,
    common: &Path,
    path: &Path,
) -> io::Result<MergeCleanupStagingIntent> {
    let intent = read_merge_cleanup_intent(path)?;
    let root = validate_merge_cleanup_owner(
        repo,
        common,
        path,
        intent.version,
        &intent.repository_identity,
        &intent.staging,
        true,
    )?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    }
    Ok(intent)
}

#[cfg(unix)]
fn replay_merge_cleanup_staging_intent(
    repo: &Repository,
    common: &Path,
    path: &Path,
    outcomes: &mut Vec<shared_types::MergeCleanupRecoveryOutcome>,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let intent = read_validated_merge_cleanup_intent(repo, common, path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    if merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_some() {
        return Ok(false);
    }
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal.with_extension(ABANDONED_EXTENSION))?.is_some() {
        outcomes.push(abandon_merge_cleanup_record(repo, path)?);
        return Ok(false);
    }
    validate_cleanup(
        merge_cleanup_metadata(&journal)?.is_none(),
        &journal,
        CleanupCheck::CheckOrphanJournal,
    )?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    }
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, CleanupCheck::Directory)?;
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
fn validate_merge_cleanup_owner<'a>(
    repo: &Repository,
    common: &Path,
    path: &Path,
    version: u8,
    repository_identity: &Path,
    staging: &'a Path,
    intent: bool,
) -> io::Result<&'a Path> {
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?;
    validate_cleanup(version == QUARANTINE_RECORD_VERSION, path, CleanupCheck::Version)?;
    validate_cleanup(repository_identity == common, path, CleanupCheck::Repository)?;
    let (expected, check) = if intent {
        (merge_cleanup_intent_path(common, staging)?, CleanupCheck::CheckIntentPath)
    } else {
        (merge_cleanup_pointer_path(common, staging)?, CleanupCheck::CheckPointerPath)
    };
    validate_cleanup(expected == path, path, check)?;
    validate_cleanup(
        merge_cleanup_staging_root(repo, parent)? == root,
        root,
        CleanupCheck::CheckStagingRoot,
    )?;
    merge_cleanup_journal_temporary_prefix(staging)?;
    Ok(root)
}

#[cfg(unix)]
fn replay_merge_cleanup_pointer(
    repo: &Repository,
    common: &Path,
    path: &Path,
    scope: &mut PendingMergeCleanupScope,
    outcomes: &mut Vec<shared_types::MergeCleanupRecoveryOutcome>,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let pointer = read_merge_cleanup_pointer(path)?;
    let staging = &pointer.staging;
    let root = validate_merge_cleanup_owner(
        repo,
        common,
        path,
        pointer.version,
        &pointer.repository_identity,
        staging,
        false,
    )?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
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
        validate_cleanup(metadata.is_dir(), staging, CleanupCheck::Directory)?;
        validate_cleanup(
            (metadata.dev(), metadata.ino()) == pointer.staging_identity,
            staging,
            CleanupCheck::JournallessStagingIdentity,
        )?;
        remove_unrecorded_merge_cleanup_staging(staging, pointer.staging_identity)?;
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    std::fs::remove_file(path)
        .map_err(|error| cleanup_step(path, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(common)?;
    remove_merge_cleanup_intent(common, staging)?;
    Ok(true)
}

#[cfg(unix)]
fn checkout_registered(repo: &Repository, checkout: &Path) -> io::Result<bool> {
    Ok(find_registration(repo, checkout).map_err(io::Error::other)?.is_some())
}

#[cfg(unix)]
fn bind_merge_cleanup_scope(
    repo: &Repository,
    record: &MergeCleanupQuarantineRecord,
    scope: &mut PendingMergeCleanupScope,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let checkout = record
        .checkout
        .to_str()
        .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Registration))?;
    if cleanup_record_orphaned(repo, record)? {
        return Err(invalid_cleanup(&record.checkout, CleanupCheck::Orphaned));
    }
    let registration = registered_worktree(repo, checkout).map_err(|error| {
        cleanup_step(&record.checkout, CleanupCheck::Registration, io::Error::other(error))
    })?;
    let name = registration
        .name()
        .map_err(|error| {
            cleanup_step(&record.checkout, CleanupCheck::Registration, io::Error::other(error))
        })?
        .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Registration))?;
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
    let metadata = merge_cleanup_metadata(&admin)?
        .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::Registration))?;
    validate_cleanup(metadata.is_dir(), &admin, CleanupCheck::Registration)?;
    let admin_link = admin.join(WORKTREE_ADMIN_GITDIR);
    let metadata = merge_cleanup_metadata(&admin_link)?
        .ok_or_else(|| invalid_cleanup(&admin_link, CleanupCheck::Registration))?;
    validate_cleanup(metadata.is_file(), &admin_link, CleanupCheck::Registration)?;
    let reservation_reference =
        crate::checkout_reservations::head_reference(repo.commondir(), name).map_err(|error| {
            cleanup_step(
                &admin.join(HEAD_REFERENCE),
                CleanupCheck::BranchIdentity,
                io::Error::other(error),
            )
        })?;
    for candidate in record.checkout_candidates() {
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
            .ok_or_else(|| invalid_cleanup(&gitlink, CleanupCheck::Gitlink))?;
        validate_cleanup(metadata.is_file(), &gitlink, CleanupCheck::Gitlink)?;
        let linked = open_repository_path(&candidate).map_err(|error| {
            cleanup_step(&gitlink, CleanupCheck::Gitlink, io::Error::other(error))
        })?;
        let actual_admin = linked
            .path()
            .canonicalize()
            .map_err(|error| cleanup_step(linked.path(), CleanupCheck::Canonicalize, error))?;
        let expected_admin = admin
            .canonicalize()
            .map_err(|error| cleanup_step(&admin, CleanupCheck::Canonicalize, error))?;
        validate_cleanup(actual_admin == expected_admin, &gitlink, CleanupCheck::Gitlink)?;
        validate_cleanup(
            merge_cleanup_identity(&linked)? == merge_cleanup_identity(repo)?,
            &gitlink,
            CleanupCheck::Repository,
        )?;
        let head = linked.head().map_err(|error| {
            cleanup_step(&admin, CleanupCheck::BranchIdentity, io::Error::other(error))
        })?;
        scope.branch_ref = if head.is_branch() {
            let branch = head.name().map_err(|error| {
                cleanup_step(&admin, CleanupCheck::BranchIdentity, io::Error::other(error))
            })?;
            validate_cleanup(
                branch == record.branch_ref && reservation_reference.as_deref() == Some(branch),
                &admin,
                CleanupCheck::BranchIdentity,
            )?;
            Some(branch.to_owned())
        } else {
            validate_cleanup(
                reservation_reference.is_none(),
                &admin,
                CleanupCheck::BranchIdentity,
            )?;
            let branch = repo.find_reference(&record.branch_ref).map_err(|error| {
                cleanup_step(&admin, CleanupCheck::BranchLookup, io::Error::other(error))
            })?;
            let target = head
                .target()
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::BranchIdentity))?;
            validate_cleanup(
                branch.target() == Some(target),
                &admin,
                CleanupCheck::BranchIdentity,
            )?;
            let branch_name = record
                .branch_ref
                .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::DetachProvenance))?;
            let reflog = linked.reflog(HEAD_REFERENCE).map_err(|error| {
                cleanup_step(&admin, CleanupCheck::DetachProvenance, io::Error::other(error))
            })?;
            let detach = reflog
                .get(0)
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::DetachProvenance))?;
            let expected = format!(
                "{HEAD_DETACH_REFLOG_PREFIX}{branch_name}{HEAD_DETACH_REFLOG_SEPARATOR}{target}"
            );
            validate_cleanup(
                detach.id_old() == target
                    && detach.id_new() == target
                    && detach.message_bytes() == Some(expected.as_bytes()),
                &admin,
                CleanupCheck::DetachProvenance,
            )?;
            scope.claimed_branch_ref = Some(record.branch_ref.clone());
            None
        };
        return Ok(());
    }
    Err(invalid_cleanup(&record.checkout, CleanupCheck::CheckoutIdentity))
}

#[cfg(unix)]
fn validate_pruned_merge_cleanup_backup(
    repo: &Repository,
    backup: &MergeCleanupBackupRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    validate_cleanup(metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
    validate_cleanup(
        backup.identity == Some((metadata.dev(), metadata.ino())),
        &backup.path,
        CleanupCheck::CheckoutIdentity,
    )?;
    validate_pruned_cleanup_gitlink(repo, &backup.path)
}

#[cfg(unix)]
fn validate_pruned_cleanup_gitlink(repo: &Repository, checkout: &Path) -> io::Result<()> {
    let gitlink = checkout.join(CHECKOUT_GITLINK);
    if merge_cleanup_metadata(&gitlink)?.is_none() {
        return Ok(());
    }
    let bytes = read_merge_cleanup_bytes(&gitlink, MAX_GITLINK_BYTES)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| cleanup_step(&gitlink, CleanupCheck::Gitlink, io::Error::other(error)))?;
    let target = text
        .trim_end_matches(['\r', '\n'])
        .strip_prefix(GITLINK_PREFIX)
        .ok_or_else(|| invalid_cleanup(&gitlink, CleanupCheck::Gitlink))?;
    let admin = Path::new(target);
    validate_cleanup(
        admin.is_absolute()
            && admin.components().all(|component| {
                matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
            }),
        &gitlink,
        CleanupCheck::Gitlink,
    )?;
    let parent = admin.parent().ok_or_else(|| invalid_cleanup(&gitlink, CleanupCheck::Gitlink))?;
    let expected_parent = merge_cleanup_identity(repo)?.join(WORKTREE_ADMIN_DIRECTORY);
    let parent = parent
        .canonicalize()
        .map_err(|error| cleanup_step(parent, CleanupCheck::Canonicalize, error))?;
    validate_cleanup(parent == expected_parent, &gitlink, CleanupCheck::Gitlink)?;
    validate_cleanup(
        merge_cleanup_metadata(admin)?.is_none(),
        admin,
        CleanupCheck::RegistrationAbsent,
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
fn directories_match(left: &Path, right: &Path) -> io::Result<bool> {
    let mut pending = vec![(left.to_path_buf(), right.to_path_buf())];
    while let Some((left, right)) = pending.pop() {
        let mut names = std::fs::read_dir(&left)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        let mut other = std::fs::read_dir(&right)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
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
fn restored_admin_matches(common: &Path, saved: &Path) -> io::Result<bool> {
    let admin_root = common.join(WORKTREE_ADMIN_DIRECTORY);
    let Some(names) = sorted_directory_names(&admin_root)
        .map_err(|error| cleanup_step(&admin_root, CleanupCheck::DirectoryRead, error))?
    else {
        return Ok(false);
    };
    for name in names {
        let admin = admin_root.join(name);
        let present = merge_cleanup_metadata(&admin)?.is_some_and(|metadata| metadata.is_dir());
        if present && directories_match(saved, &admin)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn snapshot_text(path: &Path, limit: u64) -> io::Result<String> {
    String::from_utf8(read_merge_cleanup_bytes(path, limit)?)
        .map_err(|error| cleanup_step(path, CleanupCheck::RecordRead, io::Error::other(error)))
}

#[cfg(unix)]
fn sweep_prune_snapshot(
    repo: &Repository,
    common: &Path,
    snapshot: &Path,
    recovery: &MergeCleanupRecovery,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(metadata) = merge_cleanup_metadata(snapshot)? else {
        return Ok(());
    };
    let saved = snapshot.join(ADMIN_SNAPSHOT);
    let names = sorted_directory_names(snapshot)?
        .ok_or_else(|| invalid_cleanup(snapshot, CleanupCheck::Directory))?;
    validate_cleanup(
        metadata.is_dir()
            && names == [std::ffi::OsString::from(ADMIN_SNAPSHOT)]
            && merge_cleanup_metadata(&saved)?.is_some_and(|saved| saved.is_dir()),
        snapshot,
        CleanupCheck::SnapshotUnmatched,
    )?;
    if restored_admin_matches(common, &saved)? {
        return std::fs::remove_dir_all(snapshot)
            .map_err(|error| cleanup_step(snapshot, CleanupCheck::StagingRemoval, error));
    }
    let parent_metadata = std::fs::symlink_metadata(common)?;
    let identity = (metadata.dev(), metadata.ino());
    let name = snapshot
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| invalid_cleanup(snapshot, CleanupCheck::Utf8Name))?;
    let entries = record_staged_checkout_snapshot(
        common,
        name,
        (parent_metadata.dev(), parent_metadata.ino()),
        identity,
    )?;
    for entry in &entries {
        let relative = entry.relative.strip_prefix(ADMIN_SNAPSHOT).map_err(|error| {
            cleanup_step(snapshot, CleanupCheck::SnapshotUnmatched, io::Error::other(error))
        })?;
        let allowed = match (relative.to_str(), &entry.kind) {
            (
                Some(
                    HEAD_REFERENCE
                    | ADMIN_INDEX
                    | ADMIN_COMMONDIR
                    | WORKTREE_ADMIN_GITDIR
                    | ADMIN_HEAD_LOG,
                ),
                SnapshotKind::File,
            )
            | (Some(ADMIN_LOGS | ADMIN_REFS), SnapshotKind::Directory) => true,
            (Some(name), SnapshotKind::File) => ADMIN_DISPOSABLE_FILES.contains(&name),
            _ => relative.as_os_str().is_empty() && matches!(entry.kind, SnapshotKind::Directory),
        };
        let check = if relative == Path::new(ADMIN_LOCKED) {
            CleanupCheck::SnapshotLocked
        } else {
            CleanupCheck::SnapshotMetadata
        };
        validate_cleanup(allowed, &snapshot.join(&entry.relative), check)?;
    }
    let common_link = saved.join(ADMIN_COMMONDIR);
    let linked_common =
        saved.join(snapshot_text(&common_link, MAX_RECORD_BYTES)?.trim_end_matches(['\r', '\n']));
    validate_cleanup(
        linked_common.canonicalize()? == common,
        &common_link,
        CleanupCheck::Repository,
    )?;
    let gitdir = saved.join(WORKTREE_ADMIN_GITDIR);
    let target = snapshot_text(&gitdir, MAX_RECORD_BYTES)?;
    let target = Path::new(target.trim_end_matches(['\r', '\n']));
    validate_cleanup(
        target.is_absolute()
            && target.file_name().is_some_and(|name| name == WORKTREE_GIT_METADATA)
            && target.components().all(|component| {
                matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
            }),
        &gitdir,
        CleanupCheck::Gitlink,
    )?;
    let checkout = target.parent().ok_or_else(|| invalid_cleanup(&gitdir, CleanupCheck::Parent))?;
    let reserved = recovery
        .reserves_checkout(checkout)
        .map_err(|error| cleanup_step(checkout, CleanupCheck::Replay, io::Error::other(error)))?;
    validate_cleanup(!reserved, checkout, CleanupCheck::Replay)?;
    validate_cleanup(
        merge_cleanup_metadata(checkout)?.is_none(),
        checkout,
        CleanupCheck::SnapshotCheckout,
    )?;
    let admin_root = common.join(WORKTREE_ADMIN_DIRECTORY);
    if let Some(names) = sorted_directory_names(&admin_root)? {
        for name in names {
            let admin = admin_root.join(name);
            validate_cleanup(
                merge_cleanup_metadata(&admin)?.is_some_and(|metadata| metadata.is_dir()),
                &admin,
                CleanupCheck::SnapshotRegistration,
            )?;
            let live_target = snapshot_text(&admin.join(WORKTREE_ADMIN_GITDIR), MAX_RECORD_BYTES)?;
            let live_target = admin.join(live_target.trim_end_matches(['\r', '\n']));
            validate_cleanup(
                live_target.file_name().is_some_and(|name| name == WORKTREE_GIT_METADATA),
                &admin,
                CleanupCheck::SnapshotRegistration,
            )?;
            let live_checkout = live_target
                .parent()
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::SnapshotRegistration))?;
            let aliases = names_same_checkout(live_checkout, checkout).map_err(|error| {
                cleanup_step(&admin, CleanupCheck::SnapshotRegistration, io::Error::other(error))
            })?;
            validate_cleanup(
                live_checkout != checkout && !aliases,
                &admin,
                CleanupCheck::SnapshotRegistration,
            )?;
        }
    }
    let head_path = saved.join(HEAD_REFERENCE);
    let head = snapshot_text(&head_path, MAX_RECORD_BYTES)?;
    let head = head.trim_end_matches(['\r', '\n']);
    let logged;
    let recorded = if let Some(reference) = head.strip_prefix(SYMBOLIC_HEAD_PREFIX) {
        validate_cleanup(
            reference.starts_with(LOCAL_BRANCH_REF_PREFIX),
            &head_path,
            CleanupCheck::LocalBranch,
        )?;
        logged = snapshot_text(&saved.join(ADMIN_HEAD_LOG), MAX_HEAD_LOG_BYTES)?;
        logged
            .lines()
            .last()
            .and_then(|line| line.split_whitespace().nth(1))
            .ok_or_else(|| invalid_cleanup(&head_path, CleanupCheck::SnapshotHead))?
    } else {
        head
    };
    let oid = Oid::from_str_ext(recorded, repo.object_format()).map_err(|error| {
        cleanup_step(&head_path, CleanupCheck::SnapshotHead, io::Error::other(error))
    })?;
    validate_cleanup(
        recorded.len() == oid.to_string().len(),
        &head_path,
        CleanupCheck::SnapshotHead,
    )?;
    let git_failure =
        |error| cleanup_step(&saved, CleanupCheck::SnapshotHead, io::Error::other(error));
    let tree = repo.find_commit(oid).map_err(git_failure)?.tree().map_err(git_failure)?;
    let index =
        Index::open_ext(&saved.join(ADMIN_INDEX), repo.object_format()).map_err(|error| {
            cleanup_step(
                &saved.join(ADMIN_INDEX),
                CleanupCheck::SnapshotIndex,
                io::Error::other(error),
            )
        })?;
    validate_cleanup(
        !index.has_conflicts()
            && index.iter().all(|entry| {
                entry.flags_extended & IndexEntryExtendedFlag::INTENT_TO_ADD.bits() == 0
            })
            && repo
                .diff_tree_to_index(Some(&tree), Some(&index), None)
                .map_err(git_failure)?
                .deltas()
                .len()
                == 0,
        &saved.join(ADMIN_INDEX),
        CleanupCheck::SnapshotIndex,
    )?;
    let mut reachable = false;
    for branch in repo.branches(None).map_err(git_failure)? {
        let (branch, _) = branch.map_err(git_failure)?;
        if branch.get().kind() != Some(git2::ReferenceType::Direct) {
            continue;
        }
        let tip = branch.get().peel_to_commit().map_err(git_failure)?.id();
        if tip == oid || repo.graph_descendant_of(tip, oid).map_err(git_failure)? {
            reachable = true;
            break;
        }
    }
    validate_cleanup(reachable, &head_path, CleanupCheck::SnapshotHeadUnreachable)?;
    remove_guarded_checkout(snapshot, identity, &entries)?;
    sync_cleanup_directory(common)?;
    Ok(())
}

#[cfg(unix)]
enum DiscoveredCleanup {
    Unpublished,
    Scope(PendingMergeCleanupScope),
    Orphaned(Box<MergeCleanupQuarantineRecord>),
    Blocked(PendingMergeCleanupScope, io::Error),
}

#[cfg(unix)]
fn cleanup_record_orphaned(
    repo: &Repository,
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<bool> {
    if checkout_registered(repo, &record.checkout)? {
        return Ok(false);
    }
    for candidate in record.checkout_candidates() {
        if merge_cleanup_metadata(&candidate)?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(unix)]
fn discard_orphaned_cleanup(
    common: &Path,
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let staging = &record.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, CleanupCheck::Directory)?;
        remove_unrecorded_merge_cleanup_staging(staging, (metadata.dev(), metadata.ino()))?;
    }
    for path in [merge_cleanup_journal_path(staging)?, merge_cleanup_pointer_path(common, staging)?]
    {
        if merge_cleanup_metadata(&path)?.is_some() {
            std::fs::remove_file(&path)
                .map_err(|error| cleanup_step(&path, CleanupCheck::FileRemoval, error))?;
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
    common: &Path,
    intent_path: &Path,
) -> io::Result<DiscoveredCleanup> {
    if merge_cleanup_metadata(intent_path)?.is_none() {
        return Ok(DiscoveredCleanup::Scope(PendingMergeCleanupScope::default()));
    }
    let intent = read_validated_merge_cleanup_intent(repo, common, intent_path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal)?.is_none()
        && merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_none()
        && merge_cleanup_metadata(&journal.with_extension(ABANDONED_EXTENSION))?.is_none()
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
        for checkout in record.checkout_candidates() {
            validate_pruned_cleanup_gitlink(repo, &checkout)?;
        }
    }
    Ok(DiscoveredCleanup::Scope(scope))
}

#[cfg(unix)]
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct CleanupRecordPath {
    path: PathBuf,
    intent: Option<PathBuf>,
}

#[cfg(unix)]
type CleanupRecordPaths = (Vec<CleanupRecordPath>, Vec<PathBuf>);

#[cfg(unix)]
fn scan_merge_cleanup_records(common: &Path) -> Result<CleanupRecordPaths, Error> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let entries = std::fs::read_dir(common).map_err(|source| {
        cleanup_recovery_error(common, cleanup_step(common, CleanupCheck::DirectoryRead, source))
    })?;
    let mut paths = Vec::new();
    let mut stale_snapshots = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| {
            cleanup_recovery_error(
                common,
                cleanup_step(common, CleanupCheck::DirectoryRead, source),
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
pub(crate) fn collect_merge_cleanup_recovery(
    repo: &Repository,
    replay_records: bool,
) -> Result<MergeCleanupRecovery, Error> {
    let common = merge_cleanup_identity(repo)
        .map_err(|source| cleanup_recovery_error(repo.commondir(), source))?;
    let (paths, stale_snapshots) = scan_merge_cleanup_records(&common)?;
    let mut recovery = MergeCleanupRecovery::default();
    for record in paths {
        let path = &record.path;
        let intent_path = match &record.intent {
            Some(intent) => intent,
            None => path,
        };
        let mut scope = PendingMergeCleanupScope::default();
        let mut replay = (|| {
            if !replay_records {
                return Err(invalid_cleanup(path, CleanupCheck::Replay));
            }
            if merge_cleanup_metadata(path)?.is_none() {
                return Ok(false);
            }
            match &record.intent {
                None => {
                    replay_merge_cleanup_staging_intent(repo, &common, path, &mut recovery.outcomes)
                }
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
                    replay = Err(source);
                }
                Ok(DiscoveredCleanup::Orphaned(record)) => {
                    replay = if replay_records {
                        discard_orphaned_cleanup(&common, &record).map(|()| true)
                    } else {
                        scope.named = true;
                        Err(invalid_cleanup(path, CleanupCheck::CheckOrphanJournal))
                    };
                }
                Err(source) if !replay_records => {
                    replay = Err(cleanup_step(intent_path, CleanupCheck::ScopeDiscovery, source));
                }
                Err(source) => {
                    replay = replay.map_err(|replay| {
                        io::Error::new(
                            replay.kind(),
                            Error::MergeCleanupDiscovery {
                                replay: replay.into(),
                                discovery: cleanup_step(
                                    intent_path,
                                    CleanupCheck::ScopeDiscovery,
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
    for snapshot in stale_snapshots {
        let swept = if replay_records {
            sweep_prune_snapshot(repo, &common, &snapshot, &recovery).map(|()| true)
        } else {
            Err(invalid_cleanup(&snapshot, CleanupCheck::Replay))
        };
        let unblocking = PendingMergeCleanupScope { named: true, ..Default::default() };
        recovery.record(repo, &snapshot, unblocking, swept);
    }
    Ok(recovery)
}

fn remove_backup_checkout(backup: &Path, staging: &Path) -> Result<(), Error> {
    let directory = backup.parent().ok_or_else(cleanup_operation_active)?;
    #[cfg(unix)]
    {
        let journal = merge_cleanup_journal_path(staging).map_err(cleanup_git_error)?;
        let record = read_merge_cleanup_journal(&journal).map_err(cleanup_git_error)?;
        let saved = record.backup.as_ref().ok_or_else(|| {
            cleanup_git_error(invalid_cleanup(backup, CleanupCheck::BackupPresent))
        })?;
        validate_cleanup(saved.path == backup, backup, CleanupCheck::BackupPath)
            .map_err(cleanup_git_error)?;
        remove_recorded_merge_cleanup_backup(saved, &record.checkout).map_err(cleanup_git_error)?;
    }
    #[cfg(not(unix))]
    {
        let _ = staging;
        std::fs::remove_dir_all(directory).map_err(cleanup_git_error)?;
    }
    #[cfg(unix)]
    remove_merge_cleanup_staging_root_if_empty(
        directory.parent().ok_or_else(cleanup_operation_active)?,
    )
    .map_err(cleanup_git_error)?;
    Ok(())
}

fn restore_recovery_checkout(
    linked: &Repository,
    path: &str,
    recovery: &Path,
    branch_ref: &str,
) -> Result<(), Error> {
    clear_finder_metadata_destination(Path::new(path)).map_err(cleanup_git_error)?;
    std::fs::rename(recovery, path).map_err(cleanup_git_error)?;
    linked.set_head(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let directory = recovery.parent().ok_or_else(cleanup_operation_active)?;
    std::fs::remove_dir(directory).map_err(cleanup_git_error)
}

struct PruneRecovery {
    registration: git2::Worktree,
    admin: PathBuf,
    #[cfg(unix)]
    admin_identity: RemovalIdentity,
    snapshot: tempfile::TempDir,
}

fn registered_worktree(repo: &Repository, path: &str) -> Result<git2::Worktree, Error> {
    find_registration(repo, Path::new(path))?.ok_or_else(|| Error::MergeCleanupValidation {
        path: PathBuf::from(path),
        check: CleanupCheck::RegistrationMissing,
    })
}

fn find_registration(repo: &Repository, checkout: &Path) -> Result<Option<git2::Worktree>, Error> {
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

fn names_same_checkout(registered: &Path, checkout: &Path) -> Result<bool, Error> {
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

fn resolved_directory(path: &Path) -> Result<Option<PathBuf>, Error> {
    match path.canonicalize() {
        Ok(resolved) => Ok(Some(resolved)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
}

fn preflight_admin_directory(admin: &Path, branch_name: &str) -> Result<(), Error> {
    let parent = admin.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let mut directories = vec![parent.to_path_buf(), admin.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let metadata = std::fs::symlink_metadata(&directory).map_err(cleanup_git_error)?;
        if !metadata.is_dir() || metadata.permissions().readonly() || path_is_immutable(&metadata) {
            return Err(refused(branch_name, READ_ONLY_ADMIN));
        }
        if directory == parent {
            continue;
        }
        for entry in std::fs::read_dir(&directory).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let metadata = std::fs::symlink_metadata(entry.path()).map_err(cleanup_git_error)?;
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
    if Path::new(name).components().count() != 1
        || !matches!(Path::new(name).components().next(), Some(std::path::Component::Normal(_)))
    {
        return Err(refused(branch_name, OPERATION_ACTIVE));
    }
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
    preflight_admin_directory(&admin, branch_name)?;
    let snapshot = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(repo.commondir())
        .map_err(cleanup_git_error)?;
    link_checkout(&admin, &snapshot.path().join(ADMIN_SNAPSHOT))?;
    Ok(PruneRecovery {
        registration,
        #[cfg(unix)]
        admin_identity: removal_identity(&admin, OPERATION)?,
        admin,
        snapshot,
    })
}

fn restore_pruned_admin(recovery: &PruneRecovery) -> Result<(), Error> {
    let partial = recovery.snapshot.path().join(PARTIAL_ADMIN);
    match std::fs::symlink_metadata(&recovery.admin) {
        Ok(_) => std::fs::rename(&recovery.admin, &partial).map_err(cleanup_git_error)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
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
    crate::ref_transaction::update(repo, environment, branch_ref, Some(tip), zero, OPERATION)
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

fn record_path(repo: &Repository) -> PathBuf {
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::Validation { reason: error.to_string() }),
    }
}

pub fn cleanup_branch(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
) -> Result<MergeCleanup, Error> {
    let mut staged = None;
    let cleaned = cleanup_branch_inner(repo_path, candidate, condition, environment, &mut staged);
    finish_staged_worktree_removal(cleaned, staged)
}

pub fn stage_branch_cleanup(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<MergeCleanup, Error> {
    cleanup_branch_inner(repo_path, candidate, condition, environment, staged)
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
            bound.map(|worktree| Path::new(&worktree.path)),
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

struct DetachedCheckout {
    linked: Repository,
    recovery: PathBuf,
    backup: PathBuf,
    stage_dir: PathBuf,
}

impl DetachedCheckout {
    fn restore(&self, _repo: &Repository, path: &str, branch_ref: &str) -> Result<(), Error> {
        restore_recovery_checkout(&self.linked, path, &self.recovery, branch_ref)?;
        remove_backup_checkout(&self.backup, &self.stage_dir)?;
        #[cfg(unix)]
        finish_merge_cleanup_stage(_repo, &self.stage_dir).map_err(cleanup_git_error)?;
        Ok(())
    }

    #[cfg(unix)]
    fn hand_over(
        &self,
        repo: &Repository,
        path: &str,
        pruned: &PruneRecovery,
        mut verified: VerifiedCheckout,
    ) -> Result<StagedWorktreeRemoval, Error> {
        let holder =
            self.backup.parent().and_then(Path::file_name).ok_or_else(cleanup_operation_active)?;
        verified.discard(holder);
        let removal = move_to_removal_staging(
            repo,
            Path::new(path),
            &self.recovery,
            &pruned.admin,
            pruned.admin_identity.clone(),
            Some(&verified),
        )?;
        std::fs::rename(&self.backup, removal.checkout().join(holder))
            .map_err(cleanup_git_error)?;
        remove_backup_checkout(&self.backup, &self.stage_dir)?;
        finish_merge_cleanup_stage(repo, &self.stage_dir).map_err(cleanup_git_error)?;
        Ok(removal)
    }

    #[cfg(not(unix))]
    fn discard_stage(&self) -> Result<(), Error> {
        std::fs::remove_dir_all(&self.stage_dir).map_err(cleanup_git_error)?;
        remove_backup_checkout(&self.backup, &self.stage_dir)
    }
}

fn cleanup_branch_inner(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
    removal: &mut Option<StagedWorktreeRemoval>,
) -> Result<MergeCleanup, Error> {
    let mut repo = crate::caller_config::open(repo_path, environment)?;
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
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
            }
        };
        if worktree.branch_name.as_deref() == Some(candidate.branch_name.as_str()) {
            #[cfg(unix)]
            if let Err(error) = recovery.check_target(
                &repo,
                Some(Path::new(&worktree.path)),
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
    if bound.is_some() && crate::pre_push_hook::hook_installed(&repo, HOOK_NAME)? {
        return Err(refused(&candidate.branch_name, HOOK_ACTIVE));
    }
    let mut prune_recovery = if let Some((path, missing)) = &bound {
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
        let staging =
            stage_merge_cleanup_worktree_with(&repo, path, &candidate.branch_name, &branch_ref)?;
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
        let (backup, entries) = match recovery_checkout_with(&staging) {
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
        let move_result = move_merge_cleanup_recovery_with(&staging, &backup);
        #[cfg(not(unix))]
        let move_result = std::fs::rename(&staging, &recovery).map(|()| recovery.clone());
        if let Err(error) = move_result {
            #[cfg(unix)]
            {
                linked.set_head(&branch_ref).map_err(|error| git_err(OPERATION, error))?;
                let restored = replay_merge_cleanup_quarantines(&repo)?;
                restored.check_target(
                    &repo,
                    Some(Path::new(path)),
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
                remove_backup_checkout(
                    &backup,
                    recovery
                        .parent()
                        .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?,
                )
                .map_err(|cleanup_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; backup cleanup failed: {cleanup_error}"),
                    )
                })?;
            }
            return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
        }
        let verified = (|| -> Result<VerifiedCheckout, Error> {
            linked.set_workdir(&recovery, false).map_err(|error| git_err(OPERATION, error))?;
            if linked_worktree_has_changes(&linked, environment, true, SubmoduleStatus::Ignore)? {
                return Err(Error::WorktreeRemoveDirty { worktree_path: path.to_owned() });
            }
            check_submodule_work(&linked, path, environment)?;
            match std::fs::symlink_metadata(path) {
                Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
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
            )
        })();
        let stage_dir = recovery
            .parent()
            .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
            .to_path_buf();
        let detached = DetachedCheckout { linked, recovery, backup, stage_dir };
        let verified = match verified {
            Ok(verified) => verified,
            Err(error) => {
                detached.restore(&repo, path, &branch_ref).map_err(|failure| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {failure}"),
                    )
                })?;
                return Err(error);
            }
        };
        Some((detached, verified))
    } else {
        None
    };
    let deletion =
        crate::ref_transaction::update(&repo, environment, &branch_ref, None, tip, OPERATION)
            .map_err(|error| match error {
                Error::RefOldValueMismatch { .. } => refused(&candidate.branch_name, TIP_MOVED),
                error => error,
            });
    if let Err(error) = deletion {
        if let (Some((path, _)), Some((detached, _))) = (&bound, &staged) {
            detached.restore(&repo, path, &branch_ref).map_err(|failure| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; checkout restoration failed: {failure}"),
                )
            })?;
        }
        return Err(error);
    }
    if let (Some((path, missing)), Some(recovery)) = (&bound, &prune_recovery) {
        let mut prune_attempted = false;
        let pruning = (|| -> Result<(), Error> {
            if !missing {
                match std::fs::symlink_metadata(path) {
                    Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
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
            if let Some((detached, _)) = &staged
                && let Err(failure) = detached.restore(&repo, path, &branch_ref)
            {
                restoration_errors.push(format!("checkout restoration failed: {failure}"));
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
        if let Some((detached, verified)) = staged {
            #[cfg(unix)]
            let released = detached.hand_over(&repo, path, recovery, verified).map(|files| {
                *removal = Some(files);
            });
            #[cfg(not(unix))]
            let released = {
                let _ = verified;
                detached.discard_stage()
            };
            released.map_err(|error| {
                partial_failure(path, &candidate.branch_name, error.to_string())
            })?;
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
    pointer: &Path,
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
    pointer_path: &Path,
) -> io::Result<shared_types::MergeCleanupRecoveryOutcome> {
    let common = merge_cleanup_identity(repo)?;
    let intent = pointer_path
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(STAGING_INTENT_PREFIX.as_bytes()));
    let pointer = if intent {
        let owner = read_validated_merge_cleanup_intent(repo, &common, pointer_path)?;
        let journal = merge_cleanup_journal_path(&owner.staging)?;
        let archive = journal.with_extension(ABANDONED_EXTENSION);
        let source = if merge_cleanup_metadata(&archive)?.is_some() { &archive } else { &journal };
        let record = read_merge_cleanup_journal(source)?;
        MergeCleanupJournalPointer {
            version: owner.version,
            repository_identity: owner.repository_identity,
            staging: owner.staging,
            staging_identity: record.staging_identity,
        }
    } else {
        read_merge_cleanup_pointer(pointer_path)?
    };
    let staging = &pointer.staging;
    let root = validate_merge_cleanup_owner(
        repo,
        &common,
        pointer_path,
        pointer.version,
        &pointer.repository_identity,
        staging,
        intent,
    )?;
    let metadata = std::fs::symlink_metadata(root)
        .map_err(|error| cleanup_step(root, CleanupCheck::Metadata, error))?;
    validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    let journal = merge_cleanup_journal_path(staging)?;
    let archive = journal.with_extension(ABANDONED_EXTENSION);
    let source = if merge_cleanup_metadata(&archive)?.is_some() { &archive } else { &journal };
    let record = read_merge_cleanup_journal(source)?;
    validate_cleanup(record.version == QUARANTINE_RECORD_VERSION, source, CleanupCheck::Version)?;
    validate_merge_cleanup_scope(repo, root, &journal, &pointer, &record)?;
    if source == &journal {
        std::fs::hard_link(&journal, &archive)
            .map_err(|error| cleanup_step(&archive, CleanupCheck::RecordPublish, error))?;
        sync_cleanup_directory(root)?;
    }
    if merge_cleanup_metadata(&journal)?.is_some() {
        use std::os::unix::fs::MetadataExt;
        let active = std::fs::symlink_metadata(&journal)?;
        let archived = std::fs::symlink_metadata(&archive)?;
        validate_cleanup(
            active.is_file() && (active.dev(), active.ino()) == (archived.dev(), archived.ino()),
            &archive,
            CleanupCheck::ArchiveIdentity,
        )?;
        std::fs::remove_file(&journal)
            .map_err(|error| cleanup_step(&journal, CleanupCheck::FileRemoval, error))?;
        sync_cleanup_directory(root)?;
    }
    remove_merge_cleanup_intent(&common, staging)?;
    if !intent {
        std::fs::remove_file(pointer_path)
            .map_err(|error| cleanup_step(pointer_path, CleanupCheck::FileRemoval, error))?;
    }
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

#[cfg(test)]
#[path = "../tests/unit/merge_cleanup.rs"]
mod tests;
