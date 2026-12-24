mod creation;

mod recovery;

mod removal;

mod staging;

mod state;

pub use creation::{
    add_detached_worktree, add_worktree, add_worktree_at_revision,
    add_worktree_at_revision_with_placement, add_worktree_from_start,
    add_worktree_from_start_with_placement, add_worktree_with_placement,
};

pub(crate) use creation::{
    add_detached_agent_worktree, prune_agent_worktree_registration, run_post_checkout_hook,
    with_rollback,
};

use creation::{canonicalize_missing_target, resolve_user_chosen_path};

pub use recovery::prune_worktrees;

use recovery::{
    absolute_normal_path, read_removal_record, staged_checkout_gitlink_matches,
    staging_contents_match, staging_repository_identity_matches,
};

pub use removal::{
    preview_worktree_removal_with_branch, remove_worktree_registration,
    remove_worktree_with_branch, set_worktree_lock, settle_staged_worktree_removal,
    stage_worktree_removal, stage_worktree_removal_with_branch,
};

pub(crate) use removal::{
    finish_staged_worktree_removal, move_to_removal_staging, nested_repository_at,
    refuse_nested_worktree, registered_worktree_below, removal_file_type, remove_named_worktree,
    remove_worktree, unignored_nested_repository, worktree_dirty_counts,
};

use removal::staged_removal_in_progress;

use staging::{
    inaccessible_registration_link_matches, match_removal_directory, observe_removal_directory,
    record_staged_depth_refusal, removal_link_matches, removal_path_matches, removal_random_name,
    remove_recorded_staging_directory, remove_removal_record, remove_staged_directory,
    remove_staging_repository_identity, replace_removal_record, staged_deletion_failure,
    staged_tree_io_error, verified_checkout_path, write_removal_record,
    write_staging_provenance_token,
};

#[cfg(unix)]
use staging::{
    append_existing_quarantine_paths, clear_snapshot_checkout_quarantine,
    reconcile_recorded_checkout_quarantine, reconcile_recorded_removal_quarantine,
    record_removal_quarantine, recorded_quarantine_identity, remove_checkout_with_retry,
    remove_identity_bound_staging_tree, remove_recorded_checkout,
};

#[cfg(not(unix))]
use staging::remove_recorded_checkout;

#[cfg(unix)]
pub(crate) use staging::removal_identity;

#[cfg(not(unix))]
pub(crate) use staging::removal_identity;

pub use state::{
    current_worktree_branch, current_worktree_path, get_worktree_state,
    get_worktree_states_with_hook, list_worktrees, validate_worktree_state_paths,
};

use state::{
    collect_worktree_records, head_details, main_repository, registration_prunable, removal_state,
    unavailable_record_at, unavailable_state, worktree_name, worktree_record, worktree_records,
};

pub(crate) use state::{
    admin_worktree_access_denied, find_worktree_at_path, linked_worktree_access_denied,
    worktree_state,
};

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{
    Branch, BranchType, ErrorCode, Oid, Reference, Repository, Status as GitStatus, StatusOptions,
    Worktree as GitWorktree, WorktreeAddOptions, WorktreeLockStatus, WorktreePruneOptions,
};
#[cfg(unix)]
use rustix::{fs::Access, io::Errno};
#[cfg(unix)]
use shared_errors::MergeCleanupCheck;
use shared_errors::{Error, NestedReason, StagedDeletionCause, WorktreePathState};
use shared_types::{
    AgentRunId, BranchDeleteRequest, ConsequenceBlocker, DestructiveOperation,
    OperationConsequence, RepositoryStatus, StatusEntry, WorkingTreeStatus, Worktree,
    WorktreeLockRequest, WorktreeRemoveWithBranchRequest, WorktreeState, WorktreeStateRead,
    WorktreeUnavailableReason,
};

pub use shared_types::{
    StagedPathOutcome, StagedPathReason, StagedPathStatus, WorktreePruneResult,
};

use crate::{
    agent_worktrees::agent_checkout_path,
    checkout::{create_branch_at_revision, delete_branch_after_worktree_removal},
    consequences::MAX_CONSEQUENCE_ENTRIES,
    git_environment::{
        GitEnvironmentPolicy, capture_drained_output, select_repository_location_without_selection,
        spawn_error, worktree_git_command,
    },
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    repository::{
        git_err, open_admitted_linked_worktree, open_repository, open_repository_directory,
        repository_directory_error, with_admitted_worktree,
    },
    staged_admin_removal::{
        MODULES_DIRECTORY, NESTED_REPOSITORY_BLOCKER, admin_modules_present,
        refuse_staged_admin_modules,
    },
    status::get_repository_status,
    submodule_removal::{
        NestedBlock, SubmoduleCheckout, classify_submodule, refuse_staged_modules_unless_verified,
        unaccounted_modules,
    },
    validation::{is_absent, local_branch_name_is_valid, validated_oid, validated_repo_path},
};

const WORKTREE_STATE_PARALLELISM: usize = 8;
const WORKTREE_STATE_THREAD_FAILED: &str = "worktree state read thread failed";
const WORKTREE_PATH_ANCESTOR_MISSING: &str = "worktree path ancestor does not exist";
const ADD_OPERATION: &str = "add";
const ALREADY_LOCKED: &str = "worktree is already locked";
const BLOCKER_SEPARATOR: &str = "; ";
const BARE_REPOSITORY_WORKTREE: &str = "bare repositories have no worktree";
const BRANCH_CHECKED_OUT: &str = "the branch is checked out in another worktree";
const BRANCH_KIND: &str = "branch name";
const CURRENT_WORKTREE_BLOCKER: &str = "the worktree is the current worktree";
const LOCKED_WORKTREE_BLOCKER: &str = "the worktree is locked";
const DIRTY_WORKTREE_BLOCKER: &str = "the worktree has uncommitted changes";
const BRANCH_OPERATION: &str = "branch";
const COMMONDIR_FILE: &str = "commondir";
const CONTROL_LOCK_REASON: &str = "lock reason must not contain control characters";
const CONTROL_WORKTREE_PATH: &str = "worktree path must not contain control characters";
const CURRENT_WORKTREE_OPERATION: &str = "current_worktree";
const EMPTY_LOCK_REASON: &str = "lock reason must not be blank";
const EMPTY_WORKTREE_PATH: &str = "worktree path cannot be empty";
const EXISTING_WORKTREE_NAME: &str = "worktree name already exists";
const FIND_OPERATION: &str = "find";
const INVALID_BRANCH_NAME: &str = "branch name is invalid";
const LIST_OPERATION: &str = "list";
const LOCK_OPERATION: &str = "set_worktree_lock";
const MAIN_WORKTREE_NOT_LOCKABLE: &str = "the repository's main worktree cannot be locked";
const MAIN_WORKTREE_NOT_REMOVABLE: &str = "the repository's main worktree cannot be removed";
const CURRENT_WORKTREE_NOT_REMOVABLE: &str = "the repository's current worktree cannot be removed";
const FORCE_OVERRIDE_DIRTY: u8 = 1;
const FORCE_OVERRIDE_LOCKED: u8 = 2;
const MAX_LOCK_REASON_LENGTH: usize = 512;
pub const MAX_WORKTREE_STATE_PATHS: usize = 256;
const NOT_LOCKED: &str = "worktree is not locked";
const NO_MATCHING_WORKTREE: &str = "no worktree matches the requested path";
const PREVIEW_OPERATION: &str = "preview_worktree_removal_with_branch";
const PRUNE_OPERATION: &str = "prune";
#[cfg(unix)]
const STAGED_TREE_DEPTH_REFUSAL: &str = "staged tree reaches the maximum depth";
pub(crate) const REMOVE_OPERATION: &str = "remove";
pub(crate) const REMOVAL_STAGING_PREFIX: &str = "gitvane-worktree-removal-";
const REMOVAL_ADMIN_STAGING_PREFIX: &str = "gitvane-worktree-admin-removal-";
pub(crate) const REMOVAL_STAGING_DIRECTORY: &str = "gitvane-worktree-removal-staging";
const REMOVAL_RECOVERY_DIRECTORY: &str = "gitvane-worktree-removal-recovery";
const REMOVAL_PROVENANCE_FILE: &str = "provenance";
const VERIFIED_CHECKOUT_PREFIX: &str = "verified-checkout-";
const REMOVAL_REPOSITORY_IDENTITY_FILE: &str = "repository-identity";
const MACOS_FINDER_FILE: &str = ".DS_Store";
const MAX_REMOVAL_PROVENANCE_BYTES: u64 = 32 * 1024;
const REMOVAL_RECORD_VERSION: u8 = 1;
const MAX_REMOVAL_RECORD_BYTES: u64 = 65_536;
const STAGED_CHECKOUT_DIRECTORY: &str = "checkout";
const REMOVAL_BLOCKED: &str = "worktree removal with branch deletion is blocked";
const REMOVE_WITH_BRANCH_OPERATION: &str = "remove_worktree_with_branch";
const STATE_OPERATION: &str = "state";
const UNLOCK_CARRIES_REASON: &str = "an unlock request must not carry a lock reason";
const DETACHED_WORKTREE_SORT_KEY: &str = "";
const DETACH_BRANCH_PREFIX: &str = "gv-worktree-detach/";
const DETACH_TIMESTAMP_UNAVAILABLE: &str = "system clock is before the Unix epoch";
const HEAD_FILE: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const REFS_DIRECTORY: &str = "refs";
const GITDIR_FILE: &str = "gitdir";
pub(crate) const GITLINK_FILE: &str = ".git";
const GITLINK_MODE: u32 = 0o160000;
const GITDIR_PREFIX: &str = "gitdir: ";
const MALFORMED_WORKTREE_HEAD: &str = "worktree HEAD does not name a reference or a commit";
const MISSING_WORKTREE_NAME: &str = "worktree name is missing";
const SYMBOLIC_REF_PREFIX: &str = "ref: ";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const INVALID_WORKTREE_NAME: &str = "worktree name is invalid";
const INVALID_WORKTREE_COMMON_DIRECTORY: &str = "worktree common directory is invalid";
const INVALID_WORKTREE_COMMON_DIRECTORY_LOCATION: &str =
    "worktree common directory resolves outside the git directory";
const INVALID_WORKTREE_GITLINK: &str = "worktree .git file does not point to its registration";
const WORKTREE_REGISTRATION_CHANGED: &str =
    "worktree availability changed during registration removal";
const INVALID_WORKTREE_METADATA_FILE: &str = "worktree metadata file is not a regular file";
const INVALID_REMOVAL_STAGING_DIRECTORY: &str = "worktree removal staging directory is invalid";
const INVALID_REMOVAL_PROVENANCE: &str = "worktree removal provenance is invalid";
const REMOVAL_PROVENANCE_TOO_LARGE: &str = "worktree removal provenance exceeds maximum length";
const WORKTREE_PATH_HAS_NO_PARENT: &str = "worktree path has no parent";
const WORKTREE_PATH_HAS_NO_EXISTING_ANCESTOR: &str = "worktree path has no existing ancestor";
const WORKTREE_PATH_MUST_NAME_DIRECTORY: &str = "worktree path must name a directory";
const WORKTREE_PATH_TARGETS_METADATA: &str = "worktree path targets repository metadata";
const WORKTREE_PATH_INSIDE_REPOSITORY: &str = "worktree path must be outside the repository";
const WORKTREE_PATH_INSIDE_LINKED_WORKTREE: &str =
    "worktree path must be outside existing linked worktrees";
const WORKTREE_PATH_TRAVERSAL: &str = "worktree path must not contain parent components";
const WORKTREE_PATH_NOT_EMPTY_DIRECTORY: &str = "worktree path is not an empty directory";
const WORKTREE_PATH_NOT_UTF8: &str = "worktree path is not UTF-8";
const CHECKOUT_DEFAULT_REMOTE_KEY: &str = "checkout.defaultRemote";
const GIT_DIRECTORY_FLAG: &str = "-C";
const CHECKOUT_INDEX: &str = "checkout-index";
const READ_TREE: &str = "read-tree";
const HEAD_REVISION: &str = "HEAD";
const CHECKOUT_ALL: &str = "--all";
const CHECKOUT_FORCE: &str = "--force";
const CHECKOUT_UPDATE_INDEX: &str = "--index";
const POST_CHECKOUT_HOOK: &str = "post-checkout";
const DEFAULT_HOOK_DIRECTORY: &str = "hooks";
const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const BRANCH_CHECKOUT_FLAG: &str = "1";
const WORKTREE_COMMAND_FAILED: &str = "worktree command failed without a diagnostic";
const MAX_GIT_DIAGNOSTIC_CHARS: usize = 4096;
const MAX_WORKTREE_LINK_BYTES: usize = 8192;
const WORKTREE_LINK_TOO_LONG: &str = "worktree link file exceeds maximum length";

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RemovalRecord {
    version: u8,
    checkout: PathBuf,
    staging: PathBuf,
    admin: PathBuf,
    staged_admin: PathBuf,
    checkout_identity: RemovalIdentity,
    staging_identity: RemovalIdentity,
    admin_identity: RemovalIdentity,
    #[serde(default)]
    provenance_file: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quarantine: Option<RemovalQuarantine>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminRemovalRecord {
    version: u8,
    checkout: PathBuf,
    admin: PathBuf,
    staged_admin: PathBuf,
    admin_identity: RemovalIdentity,
    #[serde(default)]
    registration_only: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemovalIdentity {
    device: u64,
    inode: u64,
}

enum RemovalObservation {
    Missing,
    Directory(RemovalIdentity),
    Invalid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RemovalMatch {
    Missing,
    Present,
    Mismatch,
}

enum RemovalRecordRead {
    Checkout(RemovalRecord),
    Admin(AdminRemovalRecord),
    Provenance(RemovalProvenance),
    Invalid,
}

enum RemovalLink {
    Missing,
    Value(String),
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreePlacement {
    ContainedInRepository,
    UserChosenPath,
    OutsideRepository,
}

#[derive(Clone, Copy)]
enum AddPlacement {
    Public(WorktreePlacement),
    Agent(AgentRunId),
}

static NEXT_DETACH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RemovalProvenance {
    repository_identity: PathBuf,
    original_checkout: PathBuf,
    admin: PathBuf,
    staging_directory: PathBuf,
    token: String,
    #[serde(default)]
    setup_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quarantine: Option<RemovalQuarantine>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RemovalQuarantine {
    path: PathBuf,
    staging_device: u64,
    staging_inode: u64,
    quarantine_device: u64,
    quarantine_inode: u64,
    #[serde(default)]
    stage_token_identity: Option<(u64, u64)>,
    #[serde(default)]
    sidecar_identity: Option<(u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    holder: Option<crate::staged_directory_removal::StagedQuarantineHolder>,
    #[serde(default)]
    snapshot_tree: bool,
    #[serde(default)]
    snapshot_checkout: bool,
}

fn quarantine_is_pending(quarantine: &RemovalQuarantine) -> bool {
    (quarantine.quarantine_device, quarantine.quarantine_inode)
        == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
        && quarantine.stage_token_identity.is_none()
        && quarantine.sidecar_identity.is_none()
        && quarantine.holder.is_none()
}

fn quarantine_identity_is_valid(quarantine: &RemovalQuarantine) -> bool {
    quarantine_is_pending(quarantine)
        || (quarantine.quarantine_device != 0 && quarantine.quarantine_inode != 0)
}

struct ValidatedRemovalProvenance {
    staged_checkout_present: bool,
    #[cfg(unix)]
    staging_identity: (u64, u64),
    #[cfg(unix)]
    checkout_identity: Option<(u64, u64)>,
    #[cfg(unix)]
    checkout_entries: Vec<crate::staged_directory_removal::SnapshotEntry>,
}

struct AddRollback<'a> {
    name: &'a str,
    branch_name: &'a str,
    target: &'a Path,
    created_parents: &'a [PathBuf],
    admin_root_existed: bool,
    existed: bool,
    created_branch: bool,
    environment: GitEnvironmentPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeBranch {
    Named(String),
    Detached,
}

#[derive(Clone, Copy)]
pub struct BranchStart<'a> {
    pub start_point: &'a str,
    pub force: bool,
}

struct AddPolicy<'a> {
    placement: AddPlacement,
    run_hook: bool,
    environment: GitEnvironmentPolicy,
    verify_run: Option<&'a dyn Fn() -> Result<(), Error>>,
    reset_to: Option<BranchStart<'a>>,
}

struct TrackingWorktree<'a> {
    repo_path: &'a str,
    name: &'a str,
    worktree_path: &'a str,
    branch_name: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PostCheckoutHook {
    Run,
    Skip,
}

struct DetachedAddPolicy<'a> {
    placement: AddPlacement,
    environment: GitEnvironmentPolicy,
    post_checkout: PostCheckoutHook,
    verify_run: Option<&'a dyn Fn() -> Result<(), Error>>,
}

fn worktree_links_match(admin: &Path, target: &Path) -> Result<bool, Error> {
    let admin_gitdir = read_worktree_link(&admin.join(GITDIR_FILE))?;
    let target_gitlink = read_worktree_link(&target.join(GITLINK_FILE))?;
    let admin_matches = match admin_gitdir {
        Some(link) => Path::new(&link) == target.join(GITLINK_FILE),
        None => true,
    };
    Ok(admin_matches
        && matches!(target_gitlink, Some(ref link) if link.strip_prefix(GITDIR_PREFIX)
            .is_some_and(|path| Path::new(path) == admin)))
}

#[cfg(unix)]
fn unrelated_branch_reservation_is_bound(
    repo: &Repository,
    name: &str,
    branch_name: &str,
    checkout: &Path,
    registered_checkout: Option<&Path>,
) -> Result<bool, Error> {
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    let metadata = match std::fs::symlink_metadata(&admin) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
    };
    if !metadata.is_dir() {
        return Ok(false);
    }
    let admin_link = admin.join(GITDIR_FILE);
    let metadata = match std::fs::symlink_metadata(&admin_link) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    let Some(link) = read_worktree_link(&admin_link)? else {
        return Ok(false);
    };
    let link = Path::new(&link);
    if !link.is_absolute()
        || link.file_name() != Some(std::ffi::OsStr::new(GITLINK_FILE))
        || !link.components().all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
        || link == checkout.join(GITLINK_FILE)
        || registered_checkout.is_some_and(|path| link != path.join(GITLINK_FILE))
    {
        return Ok(false);
    }
    let reference = crate::checkout_reservations::head_reference(repo.commondir(), name)?;
    Ok(reference.as_deref().and_then(|name| name.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
        != Some(branch_name))
}

#[cfg(unix)]
pub(crate) fn cleanup_admin_reservation_is_unrelated(
    repo: &Repository,
    admin: &Path,
    checkout: &Path,
    branch_name: &str,
) -> Result<bool, Error> {
    let admin_root = repo.commondir().join(WORKTREE_ADMIN_DIR);
    if admin.parent() != Some(admin_root.as_path()) {
        return Ok(false);
    }
    let name = admin
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, INVALID_WORKTREE_NAME))?;
    unrelated_branch_reservation_is_bound(repo, name, branch_name, checkout, None)
}

#[cfg(unix)]
pub(crate) fn cleanup_target_is_live(
    repo: &Repository,
    checkout: Option<&Path>,
    branch_name: Option<&str>,
) -> Result<bool, Error> {
    let names = repo.worktrees().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let mut registered_names = HashSet::new();
    let mut matched = false;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(REMOVE_OPERATION, error))?;
        registered_names.insert(name);
        let registration =
            repo.find_worktree(name).map_err(|error| git_err(FIND_OPERATION, error))?;
        let path = registration.path();
        if let Some(checkout) = checkout
            && checkout != path
        {
            if let Some(branch_name) = branch_name
                && !unrelated_branch_reservation_is_bound(
                    repo,
                    name,
                    branch_name,
                    checkout,
                    Some(path),
                )?
            {
                return Ok(false);
            }
            continue;
        }
        let record = worktree_record(repo, &registration)?;
        if checkout.is_none()
            && branch_name.is_some_and(|branch| record.branch_name.as_deref() != Some(branch))
        {
            if record.branch_name.is_none() && record.unavailable_reason.is_some() {
                return Ok(false);
            }
            continue;
        }
        matched = true;
        if branch_name.is_some_and(|branch| record.branch_name.as_deref() != Some(branch)) {
            return Ok(false);
        }
        if record.unavailable_reason.is_some() || record.branch_name.is_none() {
            return Ok(false);
        }
        let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
        for link in [admin.join(GITDIR_FILE), path.join(GITLINK_FILE)] {
            match std::fs::symlink_metadata(&link) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
            }
        }
        if !worktree_links_match(&admin, path)? {
            return Ok(false);
        }
        let linked = open_admitted_linked_worktree(path, REMOVE_OPERATION)?;
        if canonicalize_path(linked.path(), REMOVE_OPERATION)?
            != canonicalize_path(&admin, REMOVE_OPERATION)?
            || canonicalize_path(linked.commondir(), REMOVE_OPERATION)?
                != canonicalize_path(repo.commondir(), REMOVE_OPERATION)?
            || head_details(&linked)?.0 != record.branch_name
        {
            return Ok(false);
        }
    }
    if checkout.is_none() || branch_name.is_some() {
        for name in crate::checkout_reservations::reservation_names(repo.commondir())? {
            if registered_names.contains(name.as_str()) {
                continue;
            }
            let (Some(checkout), Some(branch_name)) = (checkout, branch_name) else {
                return Ok(false);
            };
            if !unrelated_branch_reservation_is_bound(repo, &name, branch_name, checkout, None)? {
                return Ok(false);
            }
        }
    }
    Ok(matched)
}

fn present<T>(result: std::io::Result<T>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
}

fn read_link_bytes(path: &Path, operation: &'static str) -> Result<Option<Vec<u8>>, Error> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(worktree_err(operation, &error.to_string())),
    };
    let mut bytes = Vec::new();
    file.take((MAX_WORKTREE_LINK_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    Ok(Some(bytes))
}

fn read_worktree_link(path: &Path) -> Result<Option<String>, Error> {
    let Some(bytes) = read_link_bytes(path, PRUNE_OPERATION)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_WORKTREE_LINK_BYTES {
        return Err(worktree_err(PRUNE_OPERATION, WORKTREE_LINK_TOO_LONG));
    }
    let value = String::from_utf8(bytes).map_err(prune_error)?;
    Ok(Some(value.trim_end_matches('\n').to_string()))
}

struct RemovedWorktree {
    state: WorktreeState,
    lease: std::fs::File,
    staged: Option<StagedWorktreeRemoval>,
    #[cfg(unix)]
    recovery: crate::merge_cleanup::MergeCleanupRecovery,
}

pub struct StagedWorktreeRemoval {
    record: RemovalRecord,
    record_path: PathBuf,
    common: PathBuf,
    in_progress: std::fs::File,
}

impl Drop for StagedWorktreeRemoval {
    fn drop(&mut self) {
        if let Err(error) = self.in_progress.unlock() {
            tracing::warn!(%error, "worktree staging folder was not unlocked");
        }
    }
}

impl StagedWorktreeRemoval {
    #[cfg(unix)]
    pub(crate) fn checkout(&self) -> PathBuf {
        self.record.staging.join(STAGED_CHECKOUT_DIRECTORY)
    }

    pub fn delete(self) -> Result<(), Error> {
        let staged = self.record.staging.join(STAGED_CHECKOUT_DIRECTORY);
        remove_recorded_checkout(&self.record, &self.record_path)
            .map_err(|error| staged_deletion_failure(&staged, &error))?;
        let _reservation = match crate::checkout_reservations::lock_common(&self.common) {
            Ok(reservation) => reservation,
            Err(error @ Error::RepositoryLeaseBusy { .. }) => {
                tracing::info!(%error, "the next prune removes the empty worktree staging folder");
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if !remove_recorded_staging_directory(&self.record, &self.record_path)? {
            return Err(Error::WorktreeStagedDeletionFailed {
                staging_path: self.record.staging.clone(),
                detail: INVALID_REMOVAL_STAGING_DIRECTORY.to_owned(),
                cause: StagedDeletionCause::Other,
            });
        }
        remove_removal_record(&self.record_path, REMOVE_OPERATION)
    }
}

#[derive(Default)]
struct StagedRemovalRecovery {
    recovered: Vec<String>,
    unrecovered: Vec<String>,
    depth_capped: Vec<String>,
    in_progress: HashSet<std::ffi::OsString>,
}

pub type WorktreeStatusReader =
    dyn Fn(&str, &dyn Fn() -> Result<(), Error>) -> Result<RepositoryStatus, Error> + Sync;

enum PreparedStateRead {
    Settled(Box<WorktreeStateRead>),
    Pending(String),
}

fn checked_input_path<'a>(input: &'a str, operation: &'static str) -> Result<&'a Path, Error> {
    let input_path = Path::new(input);
    if input_path.as_os_str().is_empty() {
        return Err(invalid_worktree(operation, EMPTY_WORKTREE_PATH));
    }
    if input.chars().any(char::is_control) {
        return Err(invalid_worktree(operation, CONTROL_WORKTREE_PATH));
    }
    Ok(input_path)
}

fn resolve_worktree_path(
    repo: &Repository,
    input: &str,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    let input_path = checked_input_path(input, operation)?;

    if input_path.is_absolute() {
        let records = worktree_records(repo)?;
        if unavailable_record_at(&records, input).is_some() {
            return Ok(input_path.to_path_buf());
        }
        let is_kept_record = |path: &str| {
            records
                .iter()
                .any(|worktree| (worktree.prunable || worktree.locked) && worktree.path == path)
        };
        // A deleted registered worktree resolves by its record path.
        let Some(canonical_input) = canonicalize_or_missing(input_path, operation)? else {
            if is_kept_record(input) {
                return Ok(input_path.to_path_buf());
            }
            let resolved = resolve_user_chosen_path(repo, input, operation)?;
            let resolved_text = path_as_string(&resolved, operation)?;
            if !is_kept_record(&resolved_text) {
                return Err(invalid_worktree(operation, NO_MATCHING_WORKTREE));
            }
            return Ok(resolved);
        };
        let canonical_input_string = path_as_string(&canonical_input, operation)?;
        let is_registered = records.iter().any(|worktree| worktree.path == canonical_input_string);
        if !is_registered {
            return Err(invalid_worktree(operation, NO_MATCHING_WORKTREE));
        }

        return Ok(canonical_input);
    }

    let root = canonicalize_path(&repository_workdir(repo)?, operation)?;
    let candidate = root.join(input_path);
    for record in worktree_records(repo)? {
        if paths_match(Path::new(&record.path), &candidate)? {
            return Ok(PathBuf::from(record.path));
        }
    }

    validated_repo_path(repo, input).map_err(|err| invalid_worktree(operation, &err.to_string()))
}

fn repository_workdir(repo: &Repository) -> Result<PathBuf, Error> {
    repo.workdir()
        .map(Path::to_path_buf)
        .ok_or_else(|| worktree_err(CURRENT_WORKTREE_OPERATION, BARE_REPOSITORY_WORKTREE))
}

fn canonicalize_path(path: &Path, operation: &'static str) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|err| worktree_err(operation, &err.to_string()))
}

// A worktree directory that no longer exists cannot canonicalize;
fn canonicalize_or_missing(path: &Path, operation: &'static str) -> Result<Option<PathBuf>, Error> {
    match path.canonicalize() {
        Ok(canonical) => Ok(Some(canonical)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(worktree_err(operation, &err.to_string())),
    }
}

pub(crate) fn directory_missing(path: &Path, operation: &'static str) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(worktree_err(operation, &err.to_string())),
    }
}

fn paths_match(first: &Path, second: &Path) -> Result<bool, Error> {
    let first_canonical = canonicalize_or_missing(first, FIND_OPERATION)?;
    let second_canonical = canonicalize_or_missing(second, FIND_OPERATION)?;
    match (first_canonical, second_canonical) {
        (Some(first), Some(second)) => Ok(first == second),
        _ => Ok(first == second),
    }
}

fn path_as_string(path: &Path, operation: &'static str) -> Result<String, Error> {
    path.to_str().map(str::to_string).ok_or_else(|| worktree_err(operation, WORKTREE_PATH_NOT_UTF8))
}

fn has_parent_component(path: &Path) -> bool {
    path.components().any(|component| matches!(component, Component::ParentDir))
}

fn validate_worktree_name(name: &str) -> Result<(), Error> {
    let name_path = Path::new(name);
    if name.is_empty()
        || name.chars().any(char::is_control)
        || name.contains("..")
        || name.contains(['/', '\\'])
        || name_path.is_absolute()
        || has_parent_component(name_path)
        || !name_path.components().all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(invalid_worktree(ADD_OPERATION, INVALID_WORKTREE_NAME));
    }
    Ok(())
}

fn validate_branch_name(name: &str) -> Result<(), Error> {
    validate_name(name, BRANCH_KIND)?;
    let full_name = format!("{LOCAL_BRANCH_REF_PREFIX}{name}");
    if !Reference::is_valid_name(&full_name) {
        return Err(invalid_worktree(ADD_OPERATION, INVALID_BRANCH_NAME));
    }
    Ok(())
}

fn validate_name(name: &str, kind: &str) -> Result<(), Error> {
    let name_path = Path::new(name);
    if name.is_empty()
        || name.contains('\0')
        || name_path.is_absolute()
        || has_parent_component(name_path)
    {
        return Err(invalid_worktree(ADD_OPERATION, &format!("{kind} is invalid")));
    }
    Ok(())
}

fn invalid_worktree(operation: &'static str, reason: &str) -> Error {
    Error::Worktree { operation, detail: reason.to_string() }
}

fn not_a_working_tree_if_unmatched(err: Error, worktree_path: &str) -> Error {
    match err {
        Error::Worktree { detail, .. } if detail == NO_MATCHING_WORKTREE => {
            Error::WorktreeNotAWorkingTree { worktree_path: worktree_path.to_string() }
        }
        other => other,
    }
}

pub(crate) fn is_no_matching_worktree(error: &Error) -> bool {
    matches!(error, Error::Worktree { detail, .. } if detail == NO_MATCHING_WORKTREE)
}

pub(crate) fn resolve_main_repository(
    repo: &Repository,
    operation: &'static str,
) -> Result<Repository, Error> {
    if repo.is_worktree() {
        main_repository(repo)
    } else {
        open_repository_directory(repo.path(), operation)
    }
}

pub(crate) fn main_worktree_path(
    repo: &Repository,
    operation: &'static str,
) -> Result<Option<PathBuf>, Error> {
    Ok(resolve_main_repository(repo, operation)?.workdir().map(Path::to_path_buf))
}

fn prune_error(error: impl std::fmt::Display) -> Error {
    worktree_err(PRUNE_OPERATION, &error.to_string())
}

pub(crate) fn remove_error(error: impl std::fmt::Display) -> Error {
    worktree_err(REMOVE_OPERATION, &error.to_string())
}

fn add_error(error: impl std::fmt::Display) -> Error {
    worktree_err(ADD_OPERATION, &error.to_string())
}

fn list_error(error: impl std::fmt::Display) -> Error {
    worktree_err(LIST_OPERATION, &error.to_string())
}

fn worktree_err(operation: &'static str, detail: &str) -> Error {
    Error::Worktree { operation, detail: detail.to_string() }
}

#[cfg(test)]
#[path = "../../tests/unit/worktrees.rs"]
mod tests;
