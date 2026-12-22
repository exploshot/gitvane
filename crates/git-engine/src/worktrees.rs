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
        GitEnvironmentPolicy, select_repository_location_without_selection, spawn_error,
        worktree_git_command,
    },
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    repository::{
        git_err, open_admitted_linked_worktree, open_repository, repository_directory_error,
        with_admitted_worktree,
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
const HOOK_DIAGNOSTIC_READ_BUFFER_BYTES: usize = 1024;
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

pub fn list_worktrees(repo_path: &str) -> Result<Vec<Worktree>, Error> {
    let repo = open_repository(repo_path)?;
    worktree_records(&repo)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeBranch {
    Named(String),
    Detached,
}

pub fn current_worktree_branch(repo_path: &str) -> Result<WorktreeBranch, Error> {
    let repo = open_repository(repo_path)?;
    if repo.workdir().is_none() {
        return Err(worktree_err(CURRENT_WORKTREE_OPERATION, BARE_REPOSITORY_WORKTREE));
    }
    let head = repo.head().map_err(|err| git_err(CURRENT_WORKTREE_OPERATION, err))?;
    if !head.is_branch() {
        return Ok(WorktreeBranch::Detached);
    }
    Ok(WorktreeBranch::Named(
        head.shorthand().map_err(|err| git_err(CURRENT_WORKTREE_OPERATION, err))?.to_owned(),
    ))
}

fn worktree_records(repo: &Repository) -> Result<Vec<Worktree>, Error> {
    collect_worktree_records(repo, true)
}

fn collect_worktree_records(repo: &Repository, sort_linked: bool) -> Result<Vec<Worktree>, Error> {
    let mut worktrees = Vec::new();

    if repo.workdir().is_some() {
        push_repository_worktree_record(&mut worktrees, repo, true)?;
    }

    if repo.is_worktree() {
        let main = main_repository(repo)?;
        // NGG-590: a bare main repository has no workdir of its own to record.
        if main.workdir().is_some() {
            push_repository_worktree_record(&mut worktrees, &main, false)?;
        }
    }

    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut linked = Vec::new();
    let mut seen: HashSet<String> = worktrees.iter().map(|record| record.path.clone()).collect();
    let mut seen_names = HashSet::new();
    for name in names.iter() {
        let name = worktree_name(name)?;
        seen_names.insert(name.to_string());
        if admin_worktree_access_denied(repo, name)? {
            let admin_path = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
            let record =
                unavailable_admin_record(&admin_path, WorktreeUnavailableReason::PermissionDenied)?;
            if seen.insert(record.path.clone()) {
                linked.push(record);
            }
            continue;
        }
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        let record = worktree_record(repo, &worktree)?;
        if seen.insert(record.path.clone()) {
            linked.push(record);
        }
    }
    let admin_root = repo.commondir().join(WORKTREE_ADMIN_DIR);
    match std::fs::read_dir(&admin_root) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(list_error)?;
                if !entry.file_type().map_err(list_error)?.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| invalid_worktree(LIST_OPERATION, INVALID_WORKTREE_NAME))?;
                if seen_names.contains(name) {
                    continue;
                }
                let reason = if admin_worktree_access_denied(repo, name)? {
                    WorktreeUnavailableReason::PermissionDenied
                } else {
                    WorktreeUnavailableReason::InvalidRepository
                };
                let record = unavailable_admin_record(&entry.path(), reason)?;
                if seen.insert(record.path.clone()) {
                    linked.push(record);
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(worktree_err(LIST_OPERATION, &err.to_string())),
    }
    if sort_linked {
        linked.sort_by(|left, right| worktree_sort_key(left).cmp(&worktree_sort_key(right)));
    }
    worktrees.extend(linked);

    Ok(worktrees)
}

fn unavailable_admin_record(
    admin_path: &Path,
    reason: WorktreeUnavailableReason,
) -> Result<Worktree, Error> {
    Ok(Worktree {
        path: path_as_string(admin_path, LIST_OPERATION)?,
        branch_name: None,
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: Some(reason),
    })
}

fn worktree_sort_key(worktree: &Worktree) -> (&str, &str) {
    let branch_name = match worktree.branch_name.as_deref() {
        Some(name) => name,
        None => DETACHED_WORKTREE_SORT_KEY,
    };
    (branch_name, worktree.path.as_str())
}

pub fn add_worktree(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_with_placement(
        repo_path,
        name,
        worktree_path,
        branch_name,
        WorktreePlacement::ContainedInRepository,
        environment,
    )
}

pub fn add_worktree_with_placement(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_with_placement_internal(
        repo_path,
        name,
        worktree_path,
        branch_name,
        AddPolicy {
            placement: AddPlacement::Public(placement),
            run_hook: true,
            environment,
            verify_run: None,
            reset_to: None,
        },
    )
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

fn add_worktree_with_placement_internal(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    policy: AddPolicy,
) -> Result<WorktreeState, Error> {
    let AddPolicy { placement, run_hook, environment, verify_run, reset_to } = policy;
    validate_worktree_name(name)?;
    validate_branch_name(branch_name)?;

    let repo = open_repository(repo_path)?;
    let reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    let target_path = resolve_add_worktree_path(&repo, worktree_path, placement)?;
    ensure_worktree_name_available(&repo, name)?;
    let admin_root_existed =
        !directory_missing(&repo.commondir().join(WORKTREE_ADMIN_DIR), ADD_OPERATION)?;
    let created_parents = missing_directories(&target_path)?;
    let parent = target_path
        .parent()
        .ok_or_else(|| invalid_worktree(ADD_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    if let Err(error) = std::fs::create_dir_all(parent) {
        let original = worktree_err(ADD_OPERATION, &error.to_string());
        return Err(with_rollback(original, rollback_directories(&created_parents)));
    }
    let existed = target_path.is_dir();
    if target_path.is_dir()
        && let Err(error) = std::fs::remove_dir(&target_path)
    {
        let original = worktree_err(ADD_OPERATION, &error.to_string());
        return Err(with_rollback(original, rollback_directories(&created_parents)));
    }
    let mut rollback = AddRollback {
        name,
        branch_name,
        target: &target_path,
        created_parents: &created_parents,
        admin_root_existed,
        existed,
        created_branch: false,
        environment,
    };
    if let Some(BranchStart { start_point, force }) = reset_to {
        match create_branch_at_start(&repo, repo_path, branch_name, start_point, force, environment)
        {
            Ok(created) => rollback.created_branch = created,
            Err(err) => return Err(with_rollback(err, rollback_add(&repo, &rollback, true))),
        }
    }
    let (branch, created_branch) = match find_or_create_branch(&repo, branch_name, environment) {
        Ok(branch) => branch,
        Err(err) => {
            return Err(with_rollback(err, rollback_add(&repo, &rollback, true)));
        }
    };
    rollback.created_branch |= created_branch;
    if !matches!(placement, AddPlacement::Agent(_))
        && let Err(err) = require_worktree_branch_available(&repo, branch_name)
    {
        return Err(with_rollback(err, rollback_add(&repo, &rollback, true)));
    }
    let new_oid = match branch.get().peel_to_commit() {
        Ok(commit) => commit.id(),
        Err(err) => {
            return Err(with_rollback(
                git_err(ADD_OPERATION, err),
                rollback_add(&repo, &rollback, true),
            ));
        }
    };
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    if let Some(verify) = verify_run
        && let Err(error) = verify()
    {
        return Err(with_rollback(error, rollback_add(&repo, &rollback, true)));
    }
    let added = repo.worktree(name, &target_path, Some(&options));
    if let Some(verify) = verify_run
        && let Err(error) = verify()
    {
        return Err(with_rollback(error, rollback_add(&repo, &rollback, true)));
    }
    let worktree = match added {
        Ok(worktree) => worktree,
        Err(err) => {
            let preserve_paths = err.code() == ErrorCode::Exists;
            let original = git_err(ADD_OPERATION, err);
            return Err(with_rollback(original, rollback_add(&repo, &rollback, preserve_paths)));
        }
    };
    let git_dir = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if !matches!(placement, AddPlacement::Agent(_))
        && let Err(original) = checkout_worktree_with_git(&target_path, &git_dir, environment)
    {
        return Err(with_rollback(original, rollback_add(&repo, &rollback, false)));
    }
    if run_hook {
        drop(reservation);
        let zero = crate::validation::repository_zero_oid(&repo)
            .map_err(|err| git_err(ADD_OPERATION, err))?;
        run_post_checkout_hook(&target_path, &git_dir, zero, new_oid, environment)?;
    }
    match worktree_state(&repo, &worktree) {
        Ok(state) => Ok(state),
        Err(original) if run_hook => Err(original),
        Err(original) => Err(with_rollback(original, rollback_add(&repo, &rollback, false))),
    }
}

pub fn add_worktree_from_start(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    start_point: &str,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_from_start_with_placement(
        repo_path,
        name,
        worktree_path,
        branch_name,
        BranchStart { start_point, force: false },
        WorktreePlacement::ContainedInRepository,
        environment,
    )
}

pub fn add_worktree_from_start_with_placement(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    start: BranchStart,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_with_placement_internal(
        repo_path,
        name,
        worktree_path,
        branch_name,
        AddPolicy {
            placement: AddPlacement::Public(placement),
            run_hook: true,
            environment,
            verify_run: None,
            reset_to: Some(start),
        },
    )
}

pub fn add_worktree_at_revision(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    start_point: &str,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_at_revision_with_placement(
        repo_path,
        name,
        worktree_path,
        start_point,
        WorktreePlacement::ContainedInRepository,
        environment,
    )
}

pub fn add_detached_worktree(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    commit_oid: &str,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let oid = validated_oid(commit_oid)?;
    let repo = open_repository(repo_path)?;
    add_worktree_detached_at_revision(
        repo_path,
        &repo,
        name,
        worktree_path,
        oid,
        DetachedAddPolicy {
            placement: AddPlacement::Public(placement),
            environment,
            post_checkout: PostCheckoutHook::Run,
            verify_run: None,
        },
    )
}

pub(crate) fn add_detached_agent_worktree(
    repo_path: &str,
    run_id: AgentRunId,
    name: &str,
    worktree_path: &str,
    verify_run: &dyn Fn() -> Result<(), Error>,
) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|err| git_err(ADD_OPERATION, err))?;
    let commit = head.peel_to_commit().map_err(|err| git_err(ADD_OPERATION, err))?;
    add_worktree_detached_at_revision(
        repo_path,
        &repo,
        name,
        worktree_path,
        commit.id(),
        DetachedAddPolicy {
            placement: AddPlacement::Agent(run_id),
            environment: GitEnvironmentPolicy::ScrubInherited,
            post_checkout: PostCheckoutHook::Skip,
            verify_run: Some(verify_run),
        },
    )
}

pub(crate) fn prune_agent_worktree_registration(
    repo: &Repository,
    name: &str,
    path: &Path,
) -> Result<(), Error> {
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    let worktree = match repo.find_worktree(name) {
        Ok(worktree) => worktree,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
        Err(error) => return Err(git_err(PRUNE_OPERATION, error)),
    };
    if worktree.path() != path {
        return Ok(());
    }
    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(false);
    worktree.prune(Some(&mut options)).map_err(|error| git_err(PRUNE_OPERATION, error))
}

// NGG-590: a bare positional start point matches `git worktree add`'s own
pub fn add_worktree_at_revision_with_placement(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    start_point: &str,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let start_is_branch_name =
        local_branch_name_is_valid(start_point).map_err(|err| git_err(ADD_OPERATION, err))?;
    if start_is_branch_name {
        match repo.find_branch(start_point, BranchType::Local) {
            Ok(_) => {
                return add_worktree_with_placement(
                    repo_path,
                    name,
                    worktree_path,
                    start_point,
                    placement,
                    environment,
                );
            }
            Err(err) if err.code() == ErrorCode::NotFound => {}
            Err(err) => return Err(git_err(ADD_OPERATION, err)),
        }
    }
    // NGG-590: git resolves the start point as a revision before it ever
    match crate::revision::resolve_revision(repo_path, start_point) {
        Ok(resolved) => {
            let commit_oid = validated_oid(&resolved)?;
            add_worktree_detached_at_revision(
                repo_path,
                &repo,
                name,
                worktree_path,
                commit_oid,
                DetachedAddPolicy {
                    placement: AddPlacement::Public(placement),
                    environment,
                    post_checkout: PostCheckoutHook::Run,
                    verify_run: None,
                },
            )
        }
        Err(resolution_err) => {
            // NGG-590: mirrors unique_tracking_name — no local branch, no
            if start_is_branch_name
                && let Some(tracking) = unique_tracking_branch(&repo, start_point)?
            {
                return add_worktree_from_tracking_branch(
                    &repo,
                    TrackingWorktree { repo_path, name, worktree_path, branch_name: start_point },
                    tracking,
                    placement,
                    environment,
                );
            }
            Err(resolution_err)
        }
    }
}

fn unique_tracking_branch<'repo>(
    repo: &'repo Repository,
    short_name: &str,
) -> Result<Option<(Branch<'repo>, String)>, Error> {
    let mut matches: Vec<(Branch<'repo>, String, String)> = Vec::new();
    let branches =
        repo.branches(Some(BranchType::Remote)).map_err(|err| git_err(ADD_OPERATION, err))?;
    for entry in branches {
        let (branch, _) = entry.map_err(|err| git_err(ADD_OPERATION, err))?;
        if branch.get().symbolic_target().map_err(|err| git_err(ADD_OPERATION, err))?.is_some() {
            continue;
        }
        let reference_name =
            branch.get().name().map(str::to_owned).map_err(|err| git_err(ADD_OPERATION, err))?;
        let Some(remote_qualified) = reference_name.strip_prefix(REMOTE_BRANCH_REF_PREFIX) else {
            continue;
        };
        // NGG-590: NotFound/Ambiguous are legitimate skips; anything else
        let remote_buf = match repo.branch_remote_name(&reference_name) {
            Ok(remote_buf) => remote_buf,
            Err(err) if err.code() == ErrorCode::NotFound || err.code() == ErrorCode::Ambiguous => {
                continue;
            }
            Err(err) => return Err(git_err(ADD_OPERATION, err)),
        };
        let remote = remote_buf.as_str().map_err(|err| git_err(ADD_OPERATION, err))?;
        let prefix = format!("{remote}/");
        let Some(local_short) = remote_qualified.strip_prefix(&prefix) else {
            continue;
        };
        if local_short != short_name {
            continue;
        }
        matches.push((branch, remote.to_string(), remote_qualified.to_string()));
    }
    select_tracking_branch(repo, matches)
}

fn select_tracking_branch<'repo>(
    repo: &'repo Repository,
    matches: Vec<(Branch<'repo>, String, String)>,
) -> Result<Option<(Branch<'repo>, String)>, Error> {
    if matches.len() == 1 {
        return Ok(matches
            .into_iter()
            .next()
            .map(|(branch, _, remote_qualified)| (branch, remote_qualified)));
    }
    if matches.is_empty() {
        return Ok(None);
    }
    // NGG-590: git's unique_tracking_name only gives up on an ambiguous short
    let Some(default_remote) = checkout_default_remote(repo)? else {
        return Ok(None);
    };
    let mut preferred: Vec<_> =
        matches.into_iter().filter(|(_, remote, _)| *remote == default_remote).collect();
    if preferred.len() != 1 {
        return Ok(None);
    }
    Ok(preferred.pop().map(|(branch, _, remote_qualified)| (branch, remote_qualified)))
}

fn checkout_default_remote(repo: &Repository) -> Result<Option<String>, Error> {
    let config = repo.config().map_err(|err| git_err(ADD_OPERATION, err))?;
    match config.get_string(CHECKOUT_DEFAULT_REMOTE_KEY) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(ADD_OPERATION, err)),
    }
}

struct TrackingWorktree<'a> {
    repo_path: &'a str,
    name: &'a str,
    worktree_path: &'a str,
    branch_name: &'a str,
}

fn add_worktree_from_tracking_branch(
    repo: &Repository,
    worktree: TrackingWorktree<'_>,
    (tracking, upstream): (Branch<'_>, String),
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let TrackingWorktree { repo_path, name, worktree_path, branch_name } = worktree;
    validate_worktree_name(name)?;
    validate_branch_name(branch_name)?;
    resolve_add_worktree_path(repo, worktree_path, AddPlacement::Public(placement))?;
    ensure_worktree_name_available(repo, name)?;
    let commit = tracking.get().peel_to_commit().map_err(|err| git_err(ADD_OPERATION, err))?;
    let mut local =
        crate::ref_transaction::create_branch(repo, branch_name, commit.id(), environment)?;
    if let Err(err) = local.set_upstream(Some(upstream.as_str())) {
        let original = git_err(ADD_OPERATION, err);
        let cleanup = crate::ref_transaction::delete_branch(repo, &local, environment);
        return Err(with_rollback(original, cleanup));
    }
    match add_worktree_with_placement(
        repo_path,
        name,
        worktree_path,
        branch_name,
        placement,
        environment,
    ) {
        Ok(state) => Ok(state),
        Err(err) => Err(with_rollback(
            err,
            delete_created_branch_if_worktree_absent(repo, name, branch_name, environment),
        )),
    }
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

fn add_worktree_detached_at_revision(
    repo_path: &str,
    repo: &Repository,
    name: &str,
    worktree_path: &str,
    commit_oid: Oid,
    policy: DetachedAddPolicy,
) -> Result<WorktreeState, Error> {
    let DetachedAddPolicy { placement, environment, post_checkout, verify_run } = policy;
    // NGG-590: validate before creating anything, so a refused add leaves no
    validate_worktree_name(name)?;
    resolve_add_worktree_path(repo, worktree_path, placement)?;
    ensure_worktree_name_available(repo, name)?;
    let commit = repo.find_commit(commit_oid).map_err(|err| git_err(ADD_OPERATION, err))?;
    let temp_branch_name = temporary_detach_branch_name()?;
    crate::ref_transaction::create_branch(repo, &temp_branch_name, commit.id(), environment)?;
    let state = match add_worktree_with_placement_internal(
        repo_path,
        name,
        worktree_path,
        &temp_branch_name,
        AddPolicy { placement, run_hook: false, environment, verify_run, reset_to: None },
    ) {
        Ok(state) => state,
        Err(err) => {
            let cleanup = if matches!(placement, AddPlacement::Agent(_)) {
                prune_agent_worktree_registration(repo, name, Path::new(worktree_path))
                    .and_then(|()| delete_created_branch(repo, &temp_branch_name, environment))
            } else {
                delete_created_branch(repo, &temp_branch_name, environment)
            };
            return Err(with_rollback(err, cleanup));
        }
    };
    let git_dir = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if let Err(error) =
        detach_worktree_head(repo, &git_dir, commit_oid, &temp_branch_name, environment)
    {
        return Err(with_rollback(
            error,
            rollback_detached_worktree(
                repo_path,
                &state.worktree.path,
                &temp_branch_name,
                environment,
            ),
        ));
    }
    if post_checkout == PostCheckoutHook::Run {
        let zero = crate::validation::repository_zero_oid(repo)
            .map_err(|err| git_err(ADD_OPERATION, err))?;
        run_post_checkout_hook(
            Path::new(&state.worktree.path),
            &git_dir,
            zero,
            commit_oid,
            environment,
        )?;
    }
    let final_state = if matches!(placement, AddPlacement::Agent(_)) {
        repo.find_worktree(name)
            .map_err(|error| git_err(STATE_OPERATION, error))
            .and_then(|worktree| worktree_state(repo, &worktree))
    } else {
        get_worktree_state(repo_path, &state.worktree.path)
    };
    final_state.map_err(|error| {
        with_rollback(
            error,
            rollback_detached_worktree(
                repo_path,
                &state.worktree.path,
                &temp_branch_name,
                environment,
            ),
        )
    })
}

fn checkout_worktree_with_git(
    path: &Path,
    git_dir: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    run_worktree_git_command(path, git_dir, &[READ_TREE, HEAD_REVISION], environment)?;
    run_worktree_git_command(
        path,
        git_dir,
        &[CHECKOUT_INDEX, CHECKOUT_ALL, CHECKOUT_FORCE, CHECKOUT_UPDATE_INDEX],
        environment,
    )
}

pub(crate) fn run_post_checkout_hook(
    path: &Path,
    git_dir: &Path,
    old_oid: Oid,
    new_oid: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = crate::repository::open_repository_directory(git_dir, ADD_OPERATION)?;
    let config = crate::caller_config::load(Some(&repo), environment)?;
    let hooks_directory = match crate::git_environment::optional_config(
        config.get_path(crate::git_environment::HOOKS_PATH_CONFIG),
        ADD_OPERATION,
    )? {
        Some(configured) if configured.is_absolute() => configured,
        Some(configured) => path.join(configured),
        None => repo.commondir().join(DEFAULT_HOOK_DIRECTORY),
    };
    let hook = hooks_directory.join(POST_CHECKOUT_HOOK);
    #[cfg(unix)]
    match rustix::fs::access(&hook, Access::EXEC_OK) {
        Ok(()) => {}
        Err(Errno::NOENT | Errno::ACCESS) => return Ok(()),
        Err(err) => return Err(worktree_err(ADD_OPERATION, &err.to_string())),
    }
    #[cfg(not(unix))]
    match std::fs::metadata(&hook) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(worktree_err(ADD_OPERATION, "post-checkout hook is not a file")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(worktree_err(ADD_OPERATION, &err.to_string())),
    }
    let old_oid = old_oid.to_string();
    let new_oid = new_oid.to_string();
    let mut command = Command::new(&hook);
    command
        .arg(&old_oid)
        .arg(&new_oid)
        .arg(BRANCH_CHECKOUT_FLAG)
        .current_dir(path)
        .stdin(Stdio::null());
    select_repository_location_without_selection(&mut command, environment);
    command.env(GIT_DIR_ENV, git_dir).env(GIT_WORK_TREE_ENV, path);
    let mut child =
        command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(add_error)?;
    let Some(stderr) = child.stderr.take() else {
        child.kill().map_err(add_error)?;
        child.wait().map_err(add_error)?;
        return Err(worktree_err(ADD_OPERATION, WORKTREE_COMMAND_FAILED));
    };
    let stderr_reader = match thread::Builder::new().spawn(move || -> std::io::Result<Vec<u8>> {
        let mut stderr = stderr;
        let mut diagnostic = Vec::with_capacity(MAX_GIT_DIAGNOSTIC_CHARS);
        let mut buffer = [0; HOOK_DIAGNOSTIC_READ_BUFFER_BYTES];
        loop {
            let read = stderr.read(&mut buffer)?;
            if read == 0 {
                return Ok(diagnostic);
            }
            let available = MAX_GIT_DIAGNOSTIC_CHARS.saturating_sub(diagnostic.len());
            diagnostic.extend_from_slice(&buffer[..read.min(available)]);
        }
    }) {
        Ok(reader) => reader,
        Err(err) => {
            child.kill().map_err(add_error)?;
            child.wait().map_err(add_error)?;
            return Err(worktree_err(ADD_OPERATION, &err.to_string()));
        }
    };
    let status = child.wait().map_err(add_error)?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| worktree_err(ADD_OPERATION, WORKTREE_COMMAND_FAILED))?
        .map_err(add_error)?;
    git_command_output(std::process::Output { status, stdout: Vec::new(), stderr })
}

fn run_worktree_git_command(
    path: &Path,
    git_dir: &Path,
    args: &[&str],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut command = worktree_git_command();
    command.arg(GIT_DIRECTORY_FLAG).arg(path).args(args).stdin(Stdio::null());
    select_repository_location_without_selection(&mut command, environment);
    command.env(GIT_DIR_ENV, git_dir).env(GIT_WORK_TREE_ENV, path);
    let output = command.output().map_err(|error| spawn_error(ADD_OPERATION, &error))?;
    git_command_output(output)
}

fn git_command_output(output: std::process::Output) -> Result<(), Error> {
    if output.status.success() {
        return Ok(());
    }
    let detail: String = String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(MAX_GIT_DIAGNOSTIC_CHARS)
        .collect();
    if detail.is_empty() {
        Err(worktree_err(ADD_OPERATION, WORKTREE_COMMAND_FAILED))
    } else {
        Err(worktree_err(ADD_OPERATION, &detail))
    }
}

fn detach_worktree_head(
    repo: &Repository,
    git_dir: &Path,
    commit_oid: Oid,
    temp_branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let worktree_repo = crate::repository::open_repository_directory(git_dir, ADD_OPERATION)?;
    worktree_repo.set_head_detached(commit_oid).map_err(|err| git_err(ADD_OPERATION, err))?;
    delete_created_branch(repo, temp_branch_name, environment)
}

fn rollback_detached_worktree(
    repo_path: &str,
    worktree_path: &str,
    temp_branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let mut failures = Vec::new();
    if let Err(error) = remove_worktree(repo_path, worktree_path, FORCE_OVERRIDE_LOCKED) {
        failures.push(error.to_string());
    }
    match repo.find_branch(temp_branch_name, BranchType::Local) {
        Ok(_) => {
            if let Err(error) = delete_created_branch(&repo, temp_branch_name, environment) {
                failures.push(error.to_string());
            }
        }
        Err(err) if err.code() == ErrorCode::NotFound => {}
        Err(err) => failures.push(git_err(ADD_OPERATION, err).to_string()),
    }
    add_rollback_result(failures)
}

fn temporary_detach_branch_name() -> Result<String, Error> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| worktree_err(ADD_OPERATION, DETACH_TIMESTAMP_UNAVAILABLE))?;
    let sequence = NEXT_DETACH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    Ok(format!("{DETACH_BRANCH_PREFIX}{process}-{}-{sequence}", stamp.as_nanos()))
}

pub(crate) fn with_rollback(original: Error, rollback: Result<(), Error>) -> Error {
    match rollback {
        Ok(()) => original,
        Err(error) => Error::WorktreeRollbackFailed {
            original: Box::new(original),
            rollback_detail: error.to_string(),
        },
    }
}

fn rollback_add(
    repo: &Repository,
    rollback: &AddRollback<'_>,
    preserve_paths: bool,
) -> Result<(), Error> {
    let mut failures = Vec::new();
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(rollback.name);
    if !preserve_paths {
        match worktree_links_match(&admin, rollback.target) {
            Ok(true) => {
                for path in [&admin, rollback.target] {
                    if let Err(error) = remove_created_directory(path) {
                        failures.push(error.to_string());
                    }
                }
            }
            Ok(false) => {
                if let Err(error) = remove_unlinked_partial_add(&admin, rollback.target) {
                    failures.push(error.to_string());
                }
            }
            Err(error) => failures.push(error.to_string()),
        }
    }
    if !preserve_paths && !rollback.admin_root_existed {
        let admin_root = repo.commondir().join(WORKTREE_ADMIN_DIR);
        match directory_missing(&admin_root, ADD_OPERATION) {
            Ok(false) => {
                if let Err(error) = std::fs::remove_dir(&admin_root) {
                    failures.push(error.to_string());
                }
            }
            Ok(true) => {}
            Err(error) => failures.push(error.to_string()),
        }
    }
    if rollback.existed {
        match directory_missing(rollback.target, ADD_OPERATION) {
            Ok(true) => {
                if let Err(error) = std::fs::create_dir(rollback.target) {
                    failures.push(error.to_string());
                }
            }
            Ok(false) => {}
            Err(error) => failures.push(error.to_string()),
        }
    }
    if rollback.created_branch
        && let Err(error) = delete_created_branch(repo, rollback.branch_name, rollback.environment)
    {
        failures.push(error.to_string());
    }
    if let Err(error) = rollback_directories(rollback.created_parents) {
        failures.push(error.to_string());
    }
    add_rollback_result(failures)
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

fn remove_created_directory(path: &Path) -> Result<(), Error> {
    if directory_missing(path, PRUNE_OPERATION)? {
        return Ok(());
    }
    std::fs::remove_dir_all(path).map_err(prune_error)
}

fn remove_unlinked_partial_add(admin: &Path, target: &Path) -> Result<(), Error> {
    if directory_missing(admin, PRUNE_OPERATION)? {
        return Ok(());
    }
    let target_link = read_worktree_link(&target.join(GITLINK_FILE))?;
    if target_link.is_some() {
        return Ok(());
    }
    let mut entries = std::fs::read_dir(admin).map_err(prune_error)?;
    if let Some(entry) = entries.next() {
        entry.map_err(prune_error)?;
        return Ok(());
    }
    let target_exists =
        present(std::fs::symlink_metadata(target))?.is_some_and(|metadata| metadata.is_dir());
    if target_exists {
        match std::fs::remove_dir(target) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => return Ok(()),
            Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
        }
    }
    std::fs::remove_dir(admin).map_err(prune_error)
}

fn delete_created_branch(
    repo: &Repository,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    repo.find_branch(branch_name, BranchType::Local)
        .map_err(|error| git_err(ADD_OPERATION, error))
        .and_then(|branch| crate::ref_transaction::delete_branch(repo, &branch, environment))
}

fn delete_created_branch_if_worktree_absent(
    repo: &Repository,
    name: &str,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    match repo.find_worktree(name) {
        Ok(worktree) => Err(Error::WorktreeBranchCheckedOut {
            branch_name: branch_name.to_owned(),
            worktree_path: path_as_string(worktree.path(), ADD_OPERATION)?,
        }),
        Err(error) if error.code() == ErrorCode::NotFound => {
            delete_created_branch(repo, branch_name, environment)
        }
        Err(error) => Err(git_err(ADD_OPERATION, error)),
    }
}

fn missing_directories(target: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut missing = Vec::new();
    let mut current = target
        .parent()
        .ok_or_else(|| invalid_worktree(ADD_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(current.to_path_buf());
                current = current.parent().ok_or_else(|| {
                    invalid_worktree(ADD_OPERATION, WORKTREE_PATH_HAS_NO_EXISTING_ANCESTOR)
                })?;
            }
            Err(error) => return Err(worktree_err(ADD_OPERATION, &error.to_string())),
        }
    }
    Ok(missing)
}

fn rollback_directories(created_parents: &[PathBuf]) -> Result<(), Error> {
    let mut failures = Vec::new();
    for directory in created_parents {
        match directory_missing(directory, ADD_OPERATION) {
            Ok(false) => {
                if let Err(error) = std::fs::remove_dir(directory) {
                    failures.push(error.to_string());
                }
            }
            Ok(true) => {}
            Err(error) => failures.push(error.to_string()),
        }
    }
    add_rollback_result(failures)
}

pub fn remove_worktree(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
) -> Result<WorktreeState, Error> {
    let mut staged = None;
    let removed = stage_worktree_removal(repo_path, worktree_path, force, &mut staged);
    finish_staged_worktree_removal(removed, staged)
}

pub fn stage_worktree_removal(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<WorktreeState, Error> {
    remove_worktree_internal(repo_path, worktree_path, force, false, None, None).map(|removed| {
        *staged = removed.staged;
        removed.state
    })
}

pub(crate) fn remove_named_worktree(
    repo_path: &str,
    worktree_path: &str,
    name: &str,
    force: u8,
) -> Result<WorktreeState, Error> {
    let RemovedWorktree { state, lease, staged, .. } =
        remove_worktree_internal(repo_path, worktree_path, force, false, Some(name), None)?;
    drop(lease);
    finish_staged_worktree_removal(Ok(state), staged)
}

pub fn remove_worktree_registration(
    repo_path: &str,
    worktree_path: &str,
) -> Result<WorktreeState, Error> {
    remove_worktree_internal(repo_path, worktree_path, 0, true, None, None)
        .map(|removed| removed.state)
}

pub(crate) fn removal_file_type(path: &Path) -> Result<Option<std::fs::FileType>, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
    }
}

pub(crate) fn nested_repository_at(path: &Path) -> Result<bool, Error> {
    if !removal_file_type(path)?.is_some_and(|file_type| file_type.is_dir()) {
        return Ok(false);
    }
    if removal_file_type(&path.join(GITLINK_FILE))?.is_some() {
        return Ok(true);
    }
    let head = removal_file_type(&path.join(HEAD_FILE))?.is_some_and(|kind| kind.is_file());
    let objects =
        removal_file_type(&path.join(OBJECTS_DIRECTORY))?.is_some_and(|kind| kind.is_dir());
    let refs = removal_file_type(&path.join(REFS_DIRECTORY))?.is_some_and(|kind| kind.is_dir());
    Ok(head && objects && refs)
}

pub(crate) fn unignored_nested_repository(
    repo: &Repository,
    checkout: &Path,
    absorbed: &HashSet<PathBuf>,
) -> Result<Option<PathBuf>, Error> {
    let mut directories = vec![PathBuf::new()];
    while let Some(relative) = directories.pop() {
        let entries = std::fs::read_dir(checkout.join(&relative)).map_err(remove_error)?;
        for entry in entries {
            let entry = entry.map_err(remove_error)?;
            if !entry.file_type().map_err(remove_error)?.is_dir() {
                continue;
            }
            let child = relative.join(entry.file_name());
            if absorbed.contains(&child) {
                continue;
            }
            if repo
                .status_should_ignore(&child)
                .map_err(|error| git_err(REMOVE_OPERATION, error))?
            {
                continue;
            }
            if nested_repository_at(&checkout.join(&child))? {
                return Ok(Some(child));
            }
            directories.push(child);
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn worktree_removal_path(bytes: &[u8]) -> Result<&Path, Error> {
    Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn worktree_removal_path(bytes: &[u8]) -> Result<&Path, Error> {
    Ok(Path::new(std::str::from_utf8(bytes).map_err(remove_error)?))
}

fn worktree_removal_status(
    repo: &Repository,
    checkout: &Path,
    scanned: Option<&[StatusEntry]>,
) -> Result<(Option<NestedBlock>, usize, usize), Error> {
    let read;
    let entries = match scanned {
        Some(entries) => entries,
        None => {
            read = crate::status::worktree_status_entries(repo)?;
            read.as_slice()
        }
    };
    let mut nested = None;
    let mut modified = 0;
    let mut untracked = 0;
    for entry in entries {
        if matches!(entry.worktree_status, WorkingTreeStatus::Untracked) {
            untracked += 1;
            let path = crate::path_identity::decode(&entry.path)?;
            let relative = worktree_removal_path(&path)?;
            if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
                return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_TRAVERSAL));
            }
            if nested_repository_at(&checkout.join(relative))? {
                nested.get_or_insert_with(|| NestedBlock {
                    path: relative.to_path_buf(),
                    reason: NestedReason::UntrackedRepository,
                });
            }
        } else {
            modified += 1;
        }
    }
    let index = repo.index().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let mut absorbed_paths = HashSet::new();
    let mut absorbed_gitdirs = BTreeSet::new();
    for entry in index.iter() {
        let relative = worktree_removal_path(&entry.path)?;
        if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
            return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_TRAVERSAL));
        }
        if entry.mode != GITLINK_MODE {
            continue;
        }
        match classify_submodule(repo.path(), checkout, relative, entry.id)? {
            SubmoduleCheckout::Uninitialised => {}
            SubmoduleCheckout::Absorbed(gitdir) => {
                if !absorbed_gitdirs.insert(gitdir) {
                    nested.get_or_insert_with(|| NestedBlock {
                        path: relative.to_path_buf(),
                        reason: NestedReason::DuplicateGitdir,
                    });
                }
                absorbed_paths.insert(relative.to_path_buf());
            }
            SubmoduleCheckout::Blocked(reason) => {
                nested.get_or_insert(NestedBlock { path: relative.to_path_buf(), reason });
            }
        }
    }
    if let Some(reason) = unaccounted_modules(repo.path(), checkout, &absorbed_gitdirs)? {
        nested.get_or_insert(NestedBlock { path: repo.path().join(MODULES_DIRECTORY), reason });
    }
    if nested.is_none()
        && let Some(path) = unignored_nested_repository(repo, checkout, &absorbed_paths)?
    {
        nested = Some(NestedBlock { path, reason: NestedReason::UnignoredRepository });
    }
    Ok((nested, modified, untracked))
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

pub(crate) fn finish_staged_worktree_removal<T>(
    removed: Result<T, Error>,
    staged: Option<StagedWorktreeRemoval>,
) -> Result<T, Error> {
    let deleted = staged.map_or(Ok(()), StagedWorktreeRemoval::delete);
    settle_staged_worktree_removal(removed, deleted)
}

pub fn settle_staged_worktree_removal<T>(
    removed: Result<T, Error>,
    deleted: Result<(), Error>,
) -> Result<T, Error> {
    match (removed, deleted) {
        (Err(primary), Err(error)) => {
            tracing::warn!(%error, "staged worktree files were not deleted");
            Err(primary)
        }
        (Err(primary), Ok(())) => Err(primary),
        (Ok(value), deleted) => deleted.map(|()| value),
    }
}

fn staged_removal_in_progress(staging: &Path) -> Result<bool, Error> {
    if !matches!(observe_removal_directory(staging)?, RemovalObservation::Directory(_)) {
        return Ok(false);
    }
    match std::fs::File::open(staging).map_err(prune_error)?.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(prune_error(error)),
    }
}

fn remove_worktree_internal(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
    registration_only: bool,
    known_name: Option<&str>,
    _branch_to_delete: Option<&str>,
) -> Result<RemovedWorktree, Error> {
    let repo = open_repository(repo_path)?;
    let lease = crate::checkout_reservations::lock(repo_path)?;
    #[cfg(unix)]
    let mut recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
    let worktree = match known_name {
        Some(name) => {
            let worktree =
                repo.find_worktree(name).map_err(|error| git_err(FIND_OPERATION, error))?;
            let target_path = PathBuf::from(worktree_path);
            if worktree.path() != target_path.as_path() {
                return Err(invalid_worktree(REMOVE_OPERATION, NO_MATCHING_WORKTREE));
            }
            worktree
        }
        None => {
            let target_path = resolve_worktree_path(&repo, worktree_path, REMOVE_OPERATION)
                .map_err(|err| not_a_working_tree_if_unmatched(err, worktree_path))?;
            require_linked_worktree(
                &repo,
                &target_path,
                REMOVE_OPERATION,
                MAIN_WORKTREE_NOT_REMOVABLE,
            )
            .map_err(|err| not_a_working_tree_if_unmatched(err, worktree_path))?
        }
    };
    let record = worktree_record(&repo, &worktree)?;
    #[cfg(unix)]
    {
        if let Some(branch) = _branch_to_delete {
            recovery.check_target(&repo, Some(worktree.path()), Some(branch))?;
        }
        recovery.check_target(&repo, Some(worktree.path()), record.branch_name.as_deref())?;
    }
    if registration_only
        && record.unavailable_reason != Some(WorktreeUnavailableReason::PermissionDenied)
    {
        return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_REGISTRATION_CHANGED));
    }
    let checkout = worktree.path();
    let checkout_exists = if registration_only {
        false
    } else {
        match std::fs::symlink_metadata(checkout) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(Error::WorktreeRemoveSymlink {
                    worktree_path: path_as_string(checkout, REMOVE_OPERATION)?,
                });
            }
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
        }
    };
    let name = worktree
        .name()
        .map_err(|err| git_err(REMOVE_OPERATION, err))?
        .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, MISSING_WORKTREE_NAME))?;
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if checkout_exists {
        let gitlink = checkout.join(GITLINK_FILE);
        let metadata = match std::fs::symlink_metadata(&gitlink) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => {
                return Err(invalid_worktree(REMOVE_OPERATION, INVALID_WORKTREE_GITLINK));
            }
            Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
        };
        if !metadata.is_file() || !worktree_links_match(&admin, checkout)? {
            return Err(invalid_worktree(REMOVE_OPERATION, INVALID_WORKTREE_GITLINK));
        }
    }
    let depth_capped = checkout_exists
        && crate::staged_directory_removal::path_at_staged_depth_cap(checkout)
            .map_err(remove_error)?
            .is_some();
    let status_checked = checkout_exists && !depth_capped && force < FORCE_OVERRIDE_DIRTY;
    let mut scanned = false;
    let state = if depth_capped {
        let is_current = match repo.workdir() {
            Some(current_path) => paths_match(checkout, current_path)?,
            None => false,
        };
        unavailable_state(Worktree { is_current, ..record.clone() })
    } else if status_checked {
        removal_state(&repo, &worktree, &mut scanned)?
    } else {
        worktree_state(&repo, &worktree)?
    };
    #[cfg(unix)]
    let state = WorktreeState { cleanup_recovery: std::mem::take(&mut recovery.outcomes), ..state };
    if registration_only
        && state.worktree.unavailable_reason != Some(WorktreeUnavailableReason::PermissionDenied)
    {
        return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_REGISTRATION_CHANGED));
    }
    if state.worktree.is_current {
        return Err(invalid_worktree(REMOVE_OPERATION, CURRENT_WORKTREE_NOT_REMOVABLE));
    }

    if state.worktree.locked && force < FORCE_OVERRIDE_LOCKED {
        return Err(Error::WorktreeRemoveLocked { worktree_path: worktree_path.to_string() });
    }

    if force < FORCE_OVERRIDE_DIRTY && !status_checked && admin_modules_present(&admin)? {
        return Err(worktree_err(REMOVE_OPERATION, NESTED_REPOSITORY_BLOCKER));
    }

    if status_checked {
        let linked = open_admitted_linked_worktree(checkout, REMOVE_OPERATION)?;
        let (nested, modified, untracked) = worktree_removal_status(
            &linked,
            checkout,
            scanned.then_some(state.status.entries.as_slice()),
        )?;
        if let Some(block) = nested {
            return Err(worktree_err(
                REMOVE_OPERATION,
                &format!("{NESTED_REPOSITORY_BLOCKER}: {}: {block}", checkout.display()),
            ));
        }
        if modified + untracked > 0 {
            return Err(Error::WorktreeRemoveDirtyCounts {
                worktree_path: worktree_path.to_string(),
                modified,
                untracked,
            });
        }
    }

    if registration_only {
        match std::fs::read_dir(checkout) {
            Ok(_) => return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_REGISTRATION_CHANGED)),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
        }
    }

    if !checkout_exists {
        let staged_admin =
            repo.commondir().join(removal_random_name(REMOVAL_ADMIN_STAGING_PREFIX)?);
        let record = AdminRemovalRecord {
            version: REMOVAL_RECORD_VERSION,
            checkout: checkout.to_path_buf(),
            admin: admin.clone(),
            staged_admin: staged_admin.clone(),
            admin_identity: removal_identity(&admin, REMOVE_OPERATION)?,
            registration_only,
        };
        let name = staged_admin
            .file_name()
            .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, INVALID_REMOVAL_STAGING_DIRECTORY))?;
        let record_path = write_removal_record(&repo, name, &record, MAX_REMOVAL_RECORD_BYTES)?;
        if let Err(error) = std::fs::rename(&admin, &staged_admin) {
            remove_removal_record(&record_path, REMOVE_OPERATION)?;
            return Err(worktree_err(REMOVE_OPERATION, &error.to_string()));
        }
        if force < FORCE_OVERRIDE_DIRTY
            && let Err(error) = refuse_staged_admin_modules(&admin, &staged_admin)
        {
            if !matches!(&error, Error::WorktreeRollbackFailed { .. }) {
                remove_removal_record(&record_path, REMOVE_OPERATION)?;
            }
            return Err(error);
        }
        remove_staged_directory(&staged_admin).map_err(|error| {
            Error::WorktreeStagedDeletionFailed {
                staging_path: staged_admin.clone(),
                detail: format!("{}: {error}", staged_admin.display()),
                cause: StagedDeletionCause::Other,
            }
        })?;
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Ok(RemovedWorktree {
            state,
            lease,
            staged: None,
            #[cfg(unix)]
            recovery,
        });
    }
    let removal = move_to_removal_staging(
        &repo,
        checkout,
        checkout,
        &admin,
        removal_identity(&admin, REMOVE_OPERATION)?,
        None,
    )?;
    let staging_dir = removal.record.staging.clone();
    let staged = staging_dir.join(STAGED_CHECKOUT_DIRECTORY);
    let staged_admin = removal.record.staged_admin.clone();
    let record_path = removal.record_path.clone();

    if let Err(error) = std::fs::rename(&admin, &staged_admin) {
        let original = worktree_err(REMOVE_OPERATION, &error.to_string());
        let rollback = std::fs::rename(&staged, checkout);
        let staging_cleanup =
            if rollback.is_ok() { remove_staged_directory(&staging_dir) } else { Ok(()) };
        if rollback.is_ok() && staging_cleanup.is_ok() {
            remove_removal_record(&record_path, REMOVE_OPERATION)?;
        }
        return match (rollback, staging_cleanup) {
            (Ok(()), Ok(())) => Err(original),
            (Err(rollback_error), staging_cleanup) => Err(Error::WorktreeRollbackFailed {
                original: Box::new(original),
                rollback_detail: format!(
                    "could not restore {} from {}: {rollback_error}; staging cleanup: {staging_cleanup:?}",
                    checkout.display(),
                    staged.display()
                ),
            }),
            (Ok(()), Err(cleanup_error)) => Err(Error::WorktreeRollbackFailed {
                original: Box::new(original),
                rollback_detail: format!("could not remove staging directory: {cleanup_error}"),
            }),
        };
    }
    if !staged_checkout_gitlink_matches(&staged.join(GITLINK_FILE), &admin)? {
        return Err(Error::WorktreeStagedDeletionFailed {
            staging_path: staged,
            detail: INVALID_WORKTREE_GITLINK.to_owned(),
            cause: StagedDeletionCause::Other,
        });
    }
    if force < FORCE_OVERRIDE_DIRTY
        && let Err(error) =
            refuse_staged_modules_unless_verified(&admin, &staged_admin, status_checked)
    {
        if matches!(&error, Error::WorktreeRollbackFailed { .. }) {
            return Err(error);
        }
        if let Err(rollback_error) = std::fs::rename(&staged, checkout) {
            return Err(Error::WorktreeRollbackFailed {
                original: Box::new(error),
                rollback_detail: rollback_error.to_string(),
            });
        }
        remove_staged_directory(&staging_dir).map_err(remove_error)?;
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Err(error);
    }
    remove_staged_directory(&staged_admin).map_err(|error| {
        Error::WorktreeStagedDeletionFailed {
            staging_path: staged_admin.clone(),
            detail: format!("{}: {error}", staged_admin.display()),
            cause: StagedDeletionCause::Other,
        }
    })?;
    Ok(RemovedWorktree {
        state,
        lease,
        staged: Some(removal),
        #[cfg(unix)]
        recovery,
    })
}

pub(crate) fn move_to_removal_staging(
    repo: &Repository,
    checkout: &Path,
    source: &Path,
    admin: &Path,
    admin_identity: RemovalIdentity,
    verified: Option<&crate::staged_directory_removal::VerifiedCheckout>,
) -> Result<StagedWorktreeRemoval, Error> {
    let checkout_parent = checkout
        .parent()
        .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    let common = repo
        .commondir()
        .canonicalize()
        .map_err(|error| repository_directory_error(repo.commondir(), error))?;
    let agent_root = common.join(crate::agent_worktrees::AGENT_WORKTREE_DIRECTORY);
    let name = removal_random_name(REMOVAL_STAGING_PREFIX)?;
    let canonical_parent = checkout_parent.canonicalize().map_err(remove_error)?;
    let inside_repository = common.file_name() == Some(std::ffi::OsStr::new(GITLINK_FILE))
        && common.parent().is_some_and(|main| canonical_parent.starts_with(main))
        && removal_identity(&canonical_parent, REMOVE_OPERATION)?.device
            == removal_identity(&common, REMOVE_OPERATION)?.device;
    let staging = if inside_repository || checkout_parent.parent() == Some(agent_root.as_path()) {
        common.join(&name)
    } else {
        checkout_parent.join(&name)
    };
    let setup = RemovalProvenance {
        repository_identity: common.clone(),
        original_checkout: checkout.to_path_buf(),
        admin: admin.to_path_buf(),
        staging_directory: staging.clone(),
        token: name.clone(),
        setup_pending: true,
        quarantine: None,
    };
    let record_path = write_removal_record(
        repo,
        std::ffi::OsStr::new(&name),
        &setup,
        MAX_REMOVAL_PROVENANCE_BYTES,
    )?;
    if let Err(error) = std::fs::create_dir(&staging) {
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Err(worktree_err(REMOVE_OPERATION, &error.to_string()));
    }
    let in_progress = std::fs::File::open(&staging).map_err(remove_error)?;
    in_progress.try_lock().map_err(remove_error)?;
    #[cfg(unix)]
    std::fs::File::open(
        staging
            .parent()
            .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?,
    )
    .and_then(|directory| directory.sync_all())
    .map_err(remove_error)?;
    write_staging_provenance_token(&staging, repo.commondir())?;
    if let Some(verified) = verified {
        let bytes = serde_json::to_vec(verified).map_err(remove_error)?;
        let path = verified_checkout_path(&record_path).map_err(remove_error)?;
        crate::atomic_write::publish(&path, &bytes, true).map_err(remove_error)?;
    }
    let record = RemovalRecord {
        version: REMOVAL_RECORD_VERSION,
        checkout: checkout.to_path_buf(),
        staging: staging.clone(),
        admin: admin.to_path_buf(),
        staged_admin: common.join(removal_random_name(REMOVAL_ADMIN_STAGING_PREFIX)?),
        checkout_identity: removal_identity(source, REMOVE_OPERATION)?,
        staging_identity: removal_identity(&staging, REMOVE_OPERATION)?,
        admin_identity,
        provenance_file: true,
        verified: verified.is_some(),
        quarantine: None,
    };
    replace_removal_record(&record_path, &record)?;
    if let Err(error) = std::fs::rename(source, staging.join(STAGED_CHECKOUT_DIRECTORY)) {
        remove_staged_directory(&staging).map_err(remove_error)?;
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Err(worktree_err(REMOVE_OPERATION, &error.to_string()));
    }
    Ok(StagedWorktreeRemoval { record, record_path, common, in_progress })
}

fn remove_staged_directory(path: &Path) -> std::io::Result<()> {
    crate::staged_directory_removal::remove_staged_directory_with(path, remove_directory_tree)
}

#[cfg(unix)]
fn remove_recorded_checkout(record: &RemovalRecord, marker: &Path) -> std::io::Result<()> {
    remove_recorded_checkout_with(record, marker, &mut |_| Ok(()))
}

#[cfg(unix)]
fn remove_recorded_checkout_with(
    record: &RemovalRecord,
    marker: &Path,
    before_attempt: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    remove_checkout_with_retry(
        &record.staging,
        (record.staging_identity.device, record.staging_identity.inode),
        (record.checkout_identity.device, record.checkout_identity.inode),
        None,
        read_verified_checkout(record, marker)?.as_ref(),
        marker,
        before_attempt,
    )
}

#[cfg(unix)]
fn read_verified_checkout(
    record: &RemovalRecord,
    marker: &Path,
) -> std::io::Result<Option<crate::staged_directory_removal::VerifiedCheckout>> {
    if !record.verified {
        return Ok(None);
    }
    let bytes = std::fs::read(verified_checkout_path(marker)?)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[cfg(unix)]
fn remove_checkout_with_retry(
    staging: &Path,
    staging_identity: (u64, u64),
    checkout_identity: (u64, u64),
    initial_entries: Option<&[crate::staged_directory_removal::SnapshotEntry]>,
    verified: Option<&crate::staged_directory_removal::VerifiedCheckout>,
    marker: &Path,
    before_attempt: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let staged = staging.join(STAGED_CHECKOUT_DIRECTORY);
    let removed = crate::staged_directory_removal::remove_staged_directory_until_done(|| {
        let mut attempt = || -> std::io::Result<()> {
            let recorded = match read_removal_record(marker) {
                RemovalRecordRead::Checkout(record) => record.quarantine,
                RemovalRecordRead::Provenance(provenance) => provenance.quarantine,
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            };
            if let Some(quarantine) = recorded
                && quarantine.snapshot_tree
                && quarantine.snapshot_checkout
            {
                if (quarantine.staging_device, quarantine.staging_inode) != checkout_identity {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                let reconciliation = if quarantine_is_pending(&quarantine) {
                    crate::staged_directory_removal::reconcile_pending_quarantine(
                        &staged,
                        &quarantine.path,
                        checkout_identity,
                        false,
                    )?
                } else {
                    crate::staged_directory_removal::reconcile_snapshot_quarantine(
                        &staged,
                        &quarantine.path,
                        &recorded_quarantine_identity(&quarantine),
                        None,
                        initial_entries.is_some(),
                    )?
                };
                match reconciliation {
                    crate::staged_directory_removal::QuarantineReconciliation::Removed => {
                        return Ok(());
                    }
                    crate::staged_directory_removal::QuarantineReconciliation::Staged => {}
                    crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                }
            }
            before_attempt(&staged)?;
            if let Some(entries) = initial_entries {
                crate::staged_directory_removal::remove_snapshot_directory_bound_all_recorded(
                    &staged,
                    entries,
                    staging_identity,
                    checkout_identity,
                    Some(GITLINK_FILE),
                    |path, identity| record_snapshot_quarantine(marker, path, identity, true),
                )
            } else {
                crate::staged_directory_removal::remove_staged_checkout(
                    staging,
                    STAGED_CHECKOUT_DIRECTORY,
                    staging_identity,
                    checkout_identity,
                    verified,
                )
            }
        };
        match attempt() {
            Ok(()) => Ok(true),
            Err(error) if is_declined_removal_attempt(&error) => Ok(false),
            Err(error) => Err(error),
        }
    })?;
    if removed {
        clear_snapshot_checkout_quarantine(
            marker,
            &staged,
            checkout_identity,
            initial_entries.is_some(),
        )
    } else {
        Err(std::io::ErrorKind::DirectoryNotEmpty.into())
    }
}

#[cfg(not(unix))]
fn remove_recorded_checkout(record: &RemovalRecord, _marker: &Path) -> std::io::Result<()> {
    remove_staged_directory(&record.staging.join(STAGED_CHECKOUT_DIRECTORY))
}

fn remove_directory_tree(path: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(path)
}

#[cfg(unix)]
pub(crate) fn removal_identity(
    path: &Path,
    operation: &'static str,
) -> Result<RemovalIdentity, Error> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    if !metadata.is_dir() {
        return Err(invalid_worktree(operation, INVALID_REMOVAL_STAGING_DIRECTORY));
    }
    Ok(RemovalIdentity { device: metadata.dev(), inode: metadata.ino() })
}

#[cfg(not(unix))]
pub(crate) fn removal_identity(
    _path: &Path,
    operation: &'static str,
) -> Result<RemovalIdentity, Error> {
    Err(invalid_worktree(operation, INVALID_REMOVAL_STAGING_DIRECTORY))
}

fn observe_removal_directory(path: &Path) -> Result<RemovalObservation, Error> {
    match present(std::fs::symlink_metadata(path))? {
        Some(metadata) if metadata.is_dir() => {
            removal_identity(path, PRUNE_OPERATION).map(RemovalObservation::Directory)
        }
        Some(_) => Ok(RemovalObservation::Invalid),
        None => Ok(RemovalObservation::Missing),
    }
}

fn match_removal_directory(path: &Path, identity: &RemovalIdentity) -> Result<RemovalMatch, Error> {
    match observe_removal_directory(path)? {
        RemovalObservation::Missing => Ok(RemovalMatch::Missing),
        RemovalObservation::Directory(observed) if &observed == identity => {
            Ok(RemovalMatch::Present)
        }
        RemovalObservation::Directory(_) | RemovalObservation::Invalid => {
            Ok(RemovalMatch::Mismatch)
        }
    }
}

fn observe_removal_link(path: &Path) -> RemovalLink {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_WORKTREE_LINK_BYTES as u64 => {
            match read_worktree_link(path) {
                Ok(Some(value)) => RemovalLink::Value(value),
                Ok(None) | Err(_) => RemovalLink::Invalid,
            }
        }
        Ok(_) => RemovalLink::Invalid,
        Err(error) if is_absent(&error) => RemovalLink::Missing,
        Err(_) => RemovalLink::Invalid,
    }
}

fn removal_link_matches(path: &Path, expected: &str, allow_missing: bool) -> bool {
    match observe_removal_link(path) {
        RemovalLink::Value(value) => {
            match (value.strip_prefix(GITDIR_PREFIX), expected.strip_prefix(GITDIR_PREFIX)) {
                (Some(value), Some(expected)) => {
                    removal_path_matches(Path::new(value), Path::new(expected))
                }
                (None, None) => removal_path_matches(Path::new(&value), Path::new(expected)),
                _ => false,
            }
        }
        RemovalLink::Missing => allow_missing,
        RemovalLink::Invalid => false,
    }
}

fn inaccessible_registration_link_matches(
    path: &Path,
    expected: &Path,
    allow_missing: bool,
) -> bool {
    match observe_removal_link(path) {
        RemovalLink::Value(value) => {
            let observed = Path::new(&value);
            absolute_normal_path(observed) && absolute_normal_path(expected) && observed == expected
        }
        RemovalLink::Missing => allow_missing,
        RemovalLink::Invalid => false,
    }
}

fn removal_path_matches(path: &Path, expected: &Path) -> bool {
    absolute_normal_path(path)
        && absolute_normal_path(expected)
        && matches!(
            (
                canonicalize_missing_target(path, PRUNE_OPERATION),
                canonicalize_missing_target(expected, PRUNE_OPERATION),
            ),
            (Ok(actual), Ok(expected)) if actual == expected
        )
}

fn write_removal_record(
    repo: &Repository,
    name: &std::ffi::OsStr,
    record: &impl serde::Serialize,
    limit: u64,
) -> Result<PathBuf, Error> {
    let recovery = repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir_all(&recovery).map_err(remove_error)?;
    removal_identity(&recovery, REMOVE_OPERATION)?;
    let path = recovery.join(name);
    let bytes = serde_json::to_vec(record).map_err(remove_error)?;
    if bytes.len() as u64 > limit {
        return Err(invalid_worktree(REMOVE_OPERATION, REMOVAL_PROVENANCE_TOO_LARGE));
    }
    crate::atomic_write::publish(&path, &bytes, true).map_err(remove_error)?;
    Ok(path)
}

fn removal_random_name(prefix: &str) -> Result<String, Error> {
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(remove_error)?;
    Ok(format!("{prefix}{:032x}", u128::from_be_bytes(nonce)))
}

fn replace_removal_record(path: &Path, record: &impl serde::Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(record).map_err(remove_error)?;
    if bytes.len() as u64 > MAX_REMOVAL_RECORD_BYTES {
        return Err(invalid_worktree(REMOVE_OPERATION, REMOVAL_PROVENANCE_TOO_LARGE));
    }
    crate::atomic_write::publish(path, &bytes, false).map_err(remove_error)
}

fn write_staging_provenance_token(staging: &Path, common: &Path) -> Result<(), Error> {
    let token = staging
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let common = common.canonicalize().map_err(remove_error)?;
    let mut identity = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE))
        .map_err(remove_error)?;
    identity
        .write_all(common.as_os_str().as_encoded_bytes())
        .and_then(|()| identity.sync_all())
        .map_err(remove_error)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staging.join(REMOVAL_PROVENANCE_FILE))
        .map_err(remove_error)?;
    file.write_all(token.as_bytes()).and_then(|()| file.sync_all()).map_err(remove_error)?;
    #[cfg(unix)]
    std::fs::File::open(staging)
        .and_then(|directory| directory.sync_all())
        .map_err(remove_error)?;
    Ok(())
}

fn verified_checkout_path(marker: &Path) -> std::io::Result<PathBuf> {
    let mut name = std::ffi::OsString::from(VERIFIED_CHECKOUT_PREFIX);
    name.push(marker.file_name().ok_or(std::io::ErrorKind::InvalidInput)?);
    Ok(marker.with_file_name(name))
}

fn remove_removal_record(path: &Path, operation: &'static str) -> Result<(), Error> {
    let verified = verified_checkout_path(path)
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    present(std::fs::remove_file(verified))?;
    std::fs::remove_file(path).map_err(|error| worktree_err(operation, &error.to_string()))?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid_worktree(operation, INVALID_REMOVAL_STAGING_DIRECTORY))?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    match std::fs::remove_dir(parent) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(worktree_err(operation, &error.to_string())),
    }
}

#[cfg(unix)]
fn record_removal_quarantine(
    marker: &Path,
    provenance: &RemovalProvenance,
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    let mut record = provenance.clone();
    record.quarantine = Some(removal_quarantine(path, identity, false, false));
    let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
    persist_removal_marker(marker, &bytes, MAX_REMOVAL_PROVENANCE_BYTES)
}

#[cfg(unix)]
fn record_removal_record_quarantine(
    marker: &Path,
    record: &RemovalRecord,
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    let mut updated = record.clone();
    updated.quarantine = Some(removal_quarantine(path, identity, false, false));
    let bytes = serde_json::to_vec(&updated).map_err(std::io::Error::other)?;
    persist_removal_marker(marker, &bytes, MAX_REMOVAL_RECORD_BYTES)
}

#[cfg(unix)]
fn removal_quarantine(
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
    snapshot_tree: bool,
    snapshot_checkout: bool,
) -> RemovalQuarantine {
    RemovalQuarantine {
        path: path.to_path_buf(),
        staging_device: identity.staged.0,
        staging_inode: identity.staged.1,
        quarantine_device: identity.quarantine.0,
        quarantine_inode: identity.quarantine.1,
        stage_token_identity: identity.stage_token,
        sidecar_identity: identity.sidecar,
        holder: identity.holder,
        snapshot_tree,
        snapshot_checkout,
    }
}

#[cfg(unix)]
fn record_snapshot_quarantine(
    marker: &Path,
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
    snapshot_checkout: bool,
) -> std::io::Result<()> {
    match read_removal_record(marker) {
        RemovalRecordRead::Checkout(mut record) => {
            record.quarantine = Some(removal_quarantine(path, identity, true, snapshot_checkout));
            let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
            persist_removal_marker(marker, &bytes, MAX_REMOVAL_RECORD_BYTES)
        }
        RemovalRecordRead::Provenance(mut provenance) => {
            provenance.quarantine =
                Some(removal_quarantine(path, identity, true, snapshot_checkout));
            let bytes = serde_json::to_vec(&provenance).map_err(std::io::Error::other)?;
            persist_removal_marker(marker, &bytes, MAX_REMOVAL_PROVENANCE_BYTES)
        }
        _ => Err(std::io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(unix)]
fn clear_snapshot_checkout_quarantine(
    marker: &Path,
    staged: &Path,
    checkout_identity: (u64, u64),
    preserve_present: bool,
) -> std::io::Result<()> {
    let snapshot_quarantine_removed = |quarantine: &RemovalQuarantine| -> std::io::Result<bool> {
        if !(quarantine.snapshot_tree && quarantine.snapshot_checkout) {
            return Ok(false);
        }
        if (quarantine.staging_device, quarantine.staging_inode) != checkout_identity
            || !matches!(
                crate::staged_directory_removal::reconcile_snapshot_quarantine(
                    staged,
                    &quarantine.path,
                    &recorded_quarantine_identity(quarantine),
                    None,
                    preserve_present,
                )?,
                crate::staged_directory_removal::QuarantineReconciliation::Removed
            )
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        Ok(true)
    };
    match read_removal_record(marker) {
        RemovalRecordRead::Checkout(mut record) => {
            if let Some(quarantine) = &record.quarantine
                && snapshot_quarantine_removed(quarantine)?
            {
                record.quarantine = None;
                let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
                persist_removal_marker(marker, &bytes, MAX_REMOVAL_RECORD_BYTES)?;
            }
        }
        RemovalRecordRead::Provenance(mut provenance) => {
            if let Some(quarantine) = &provenance.quarantine
                && snapshot_quarantine_removed(quarantine)?
            {
                provenance.quarantine = None;
                let bytes = serde_json::to_vec(&provenance).map_err(std::io::Error::other)?;
                persist_removal_marker(marker, &bytes, MAX_REMOVAL_PROVENANCE_BYTES)?;
            }
        }
        _ => return Err(std::io::ErrorKind::InvalidData.into()),
    }
    Ok(())
}

#[cfg(unix)]
fn persist_removal_marker(marker: &Path, bytes: &[u8], limit: u64) -> std::io::Result<()> {
    let recovery = marker.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            REMOVAL_PROVENANCE_TOO_LARGE,
        ));
    }
    let mut replacement = tempfile::NamedTempFile::new_in(recovery)?;
    replacement.write_all(bytes)?;
    replacement.as_file().sync_all()?;
    replacement.persist(marker).map_err(|error| error.error)?;
    std::fs::File::open(recovery)?.sync_all()
}

#[cfg(unix)]
fn reconcile_recorded_removal_quarantine(
    marker: &Path,
    provenance: &RemovalProvenance,
    quarantine: &RemovalQuarantine,
) -> std::io::Result<crate::staged_directory_removal::QuarantineReconciliation> {
    let identity = recorded_quarantine_identity(quarantine);
    if quarantine_is_pending(quarantine) {
        let root = if quarantine.snapshot_checkout {
            provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY)
        } else {
            provenance.staging_directory.clone()
        };
        return crate::staged_directory_removal::reconcile_pending_quarantine(
            &root,
            &quarantine.path,
            identity.staged,
            !quarantine.snapshot_tree,
        );
    }
    if quarantine.snapshot_tree {
        let root = if quarantine.snapshot_checkout {
            provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY)
        } else {
            provenance.staging_directory.clone()
        };
        return crate::staged_directory_removal::reconcile_snapshot_quarantine(
            &root,
            &quarantine.path,
            &identity,
            (!quarantine.snapshot_checkout).then_some(STAGED_CHECKOUT_DIRECTORY),
            quarantine.snapshot_checkout,
        );
    }
    crate::staged_directory_removal::reconcile_staged_directory_quarantine(
        &provenance.staging_directory,
        &quarantine.path,
        identity.clone(),
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |holder| {
            let mut recorded = identity;
            recorded.holder = Some(holder);
            record_removal_quarantine(marker, provenance, &quarantine.path, recorded)
        },
    )
}

#[cfg(unix)]
fn reconcile_recorded_checkout_quarantine(
    marker: &Path,
    record: &RemovalRecord,
    quarantine: &RemovalQuarantine,
) -> Result<crate::staged_directory_removal::QuarantineReconciliation, Error> {
    let root = if quarantine.snapshot_checkout {
        record.staging.join(STAGED_CHECKOUT_DIRECTORY)
    } else {
        record.staging.clone()
    };
    let expected_identity = if quarantine.snapshot_checkout {
        (record.checkout_identity.device, record.checkout_identity.inode)
    } else {
        (record.staging_identity.device, record.staging_identity.inode)
    };
    if (!record.provenance_file && !quarantine.snapshot_tree)
        || (quarantine.snapshot_checkout && !quarantine.snapshot_tree)
        || (quarantine.staging_device, quarantine.staging_inode) != expected_identity
        || quarantine.path.parent() != root.parent()
        || !absolute_normal_path(&quarantine.path)
        || !quarantine.path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            name.starts_with(crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX)
        })
        || !quarantine_identity_is_valid(quarantine)
        || quarantine.holder.as_ref().is_some_and(|holder| {
            holder.path.parent() != root.parent()
                || !absolute_normal_path(&holder.path)
                || !holder.path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                    name.starts_with(crate::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
                })
                || holder.identity.0 == 0
                || holder.identity.1 == 0
        })
    {
        return Ok(crate::staged_directory_removal::QuarantineReconciliation::Unrecovered);
    }
    let identity = recorded_quarantine_identity(quarantine);
    if quarantine_is_pending(quarantine) {
        return crate::staged_directory_removal::reconcile_pending_quarantine(
            &root,
            &quarantine.path,
            identity.staged,
            !quarantine.snapshot_tree,
        )
        .map_err(prune_error);
    }
    if quarantine.snapshot_tree {
        return crate::staged_directory_removal::reconcile_snapshot_quarantine(
            &root,
            &quarantine.path,
            &identity,
            (!quarantine.snapshot_checkout).then_some(STAGED_CHECKOUT_DIRECTORY),
            quarantine.snapshot_checkout,
        )
        .map_err(prune_error);
    }
    crate::staged_directory_removal::reconcile_staged_directory_quarantine(
        &record.staging,
        &quarantine.path,
        identity.clone(),
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |holder| {
            let mut recorded = identity;
            recorded.holder = Some(holder);
            record_removal_record_quarantine(marker, record, &quarantine.path, recorded)
        },
    )
    .map_err(prune_error)
}

#[cfg(unix)]
fn recorded_quarantine_identity(
    quarantine: &RemovalQuarantine,
) -> crate::staged_directory_removal::StagedQuarantineIdentity {
    crate::staged_directory_removal::StagedQuarantineIdentity {
        staged: (quarantine.staging_device, quarantine.staging_inode),
        quarantine: (quarantine.quarantine_device, quarantine.quarantine_inode),
        stage_token: quarantine.stage_token_identity,
        sidecar: quarantine.sidecar_identity,
        holder: quarantine.holder.clone(),
    }
}

#[cfg(unix)]
fn append_existing_quarantine_paths(
    quarantine: &RemovalQuarantine,
    unrecovered_markers: &mut Vec<String>,
) -> Result<(), Error> {
    let paths = std::iter::once(quarantine.path.as_path())
        .chain(quarantine.holder.as_ref().map(|holder| holder.path.as_path()));
    for path in paths {
        if present(std::fs::symlink_metadata(path))?.is_some() {
            unrecovered_markers.push(path_as_string(path, PRUNE_OPERATION)?);
        }
    }
    Ok(())
}

pub fn set_worktree_lock(
    repo_path: &str,
    request: &WorktreeLockRequest,
) -> Result<WorktreeState, Error> {
    let reason =
        validated_lock_reason(&request.worktree_path, request.locked, request.reason.as_deref())?;
    let repo = open_repository(repo_path)?;
    let target_path = resolve_worktree_path(&repo, &request.worktree_path, LOCK_OPERATION)
        .map_err(|err| lock_refused(&request.worktree_path, &err.to_string()))?;
    let worktree =
        require_linked_worktree(&repo, &target_path, LOCK_OPERATION, MAIN_WORKTREE_NOT_LOCKABLE)
            .map_err(|err| lock_refused(&request.worktree_path, &err.to_string()))?;

    let status = worktree.is_locked().map_err(|err| git_err(LOCK_OPERATION, err))?;
    match (request.locked, status) {
        (true, WorktreeLockStatus::Locked(_)) => {
            return Err(lock_refused(&request.worktree_path, ALREADY_LOCKED));
        }
        (true, WorktreeLockStatus::Unlocked) => worktree
            .lock(reason.as_deref())
            .map_err(|err| lock_refused(&request.worktree_path, err.message()))?,
        (false, WorktreeLockStatus::Unlocked) => {
            return Err(lock_refused(&request.worktree_path, NOT_LOCKED));
        }
        (false, WorktreeLockStatus::Locked(_)) => {
            worktree.unlock().map_err(|err| lock_refused(&request.worktree_path, err.message()))?
        }
    }

    worktree_state(&repo, &worktree)
}

pub fn remove_worktree_with_branch(
    repo_path: &str,
    request: &WorktreeRemoveWithBranchRequest,
    force: u8,
    environment: crate::GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let mut staged = None;
    let removed =
        stage_worktree_removal_with_branch(repo_path, request, force, environment, &mut staged);
    finish_staged_worktree_removal(removed, staged)
}

pub fn stage_worktree_removal_with_branch(
    repo_path: &str,
    request: &WorktreeRemoveWithBranchRequest,
    force: u8,
    environment: crate::GitEnvironmentPolicy,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    #[cfg(unix)]
    let initial_recovery = {
        let _lease = crate::checkout_reservations::lock_common(repo.commondir())?;
        let recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
        recovery.check_target(
            &repo,
            Some(Path::new(&request.worktree_path)),
            Some(&request.branch_name),
        )?;
        recovery
    };
    #[cfg(unix)]
    let preflight_recovery = {
        validate_deletable_branch_name(&request.branch_name, REMOVE_WITH_BRANCH_OPERATION)?;
        let _lease = crate::checkout_reservations::lock(repo_path)?;
        let recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
        recovery.check_target(
            &repo,
            Some(Path::new(&request.worktree_path)),
            Some(&request.branch_name),
        )?;
        recovery
    };
    let (state, blockers, tip) =
        inspect_worktree_removal(&repo, request, REMOVE_WITH_BRANCH_OPERATION, force)?;
    if !blockers.is_empty() {
        return Err(Error::BranchMutationRefused {
            branch_name: request.branch_name.clone(),
            detail: format!("{REMOVAL_BLOCKED}: {}", describe_blockers(&blockers)),
        });
    }

    let mut removed = remove_worktree_internal(
        repo_path,
        &state.worktree.path,
        force,
        false,
        None,
        Some(&request.branch_name),
    )?;
    *staged = removed.staged.take();
    #[cfg(unix)]
    for outcome in preflight_recovery.outcomes.into_iter().chain(initial_recovery.outcomes) {
        if !removed.state.cleanup_recovery.iter().any(|later| later.path == outcome.path) {
            removed.state.cleanup_recovery.push(outcome);
        }
    }
    let delete_request = BranchDeleteRequest {
        branch_name: request.branch_name.clone(),
        force: true,
        expected_tip_oid: Some(tip.to_string()),
    };
    delete_branch_after_worktree_removal(
        repo_path,
        &delete_request,
        &removed.lease,
        #[cfg(unix)]
        Path::new(&removed.state.worktree.path),
        #[cfg(unix)]
        &removed.recovery,
        environment,
    )
    .map_err(|err| Error::WorktreeRemovalPartiallySucceeded {
        worktree_path: removed.state.worktree.path.clone(),
        branch_name: request.branch_name.clone(),
        detail: err.to_string(),
    })?;

    Ok(removed.state)
}

pub fn preview_worktree_removal_with_branch(
    repo_path: &str,
    request: &WorktreeRemoveWithBranchRequest,
) -> Result<OperationConsequence, Error> {
    let repo = open_repository(repo_path)?;
    let (state, blockers, _) = inspect_worktree_removal(&repo, request, PREVIEW_OPERATION, 0)?;
    let (discarded_paths, truncated) = bounded_worktree_status_paths(&state.worktree.path)?;
    let worktree_path = state.worktree.path;

    Ok(OperationConsequence {
        operation: DestructiveOperation::RemoveWorktreeWithBranch {
            worktree_path: worktree_path.clone(),
            branch_name: request.branch_name.clone(),
        },
        discarded_commits: Vec::new(),
        deleted_refs: vec![format!("{LOCAL_BRANCH_REF_PREFIX}{}", request.branch_name)],
        discarded_paths,
        changed_paths: Vec::new(),
        removed_worktree_paths: vec![worktree_path],
        truncated,
        blockers,
    })
}

fn bounded_worktree_status_paths(worktree_path: &str) -> Result<(Vec<String>, bool), Error> {
    let repo = open_admitted_linked_worktree(Path::new(worktree_path), PREVIEW_OPERATION)?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(false)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true)
        .update_index(false);
    let statuses =
        repo.statuses(Some(&mut options)).map_err(|err| git_err(PREVIEW_OPERATION, err))?;

    let dirty: HashSet<Vec<u8>> =
        crate::status::dirty_workdir_paths(&repo, false, false)?.into_iter().collect();
    let mut paths = Vec::new();
    let mut truncated = false;
    for entry in statuses.iter() {
        let status = entry.status();
        if status == GitStatus::CURRENT
            || status == GitStatus::WT_MODIFIED && !dirty.contains(entry.path_bytes())
        {
            continue;
        }
        if paths.len() >= MAX_CONSEQUENCE_ENTRIES {
            truncated = true;
            break;
        }
        paths.push(entry.path().map_err(|err| git_err(PREVIEW_OPERATION, err))?.to_string());
    }
    Ok((paths, truncated))
}

fn describe_blockers(blockers: &[ConsequenceBlocker]) -> String {
    blockers.iter().map(describe_blocker).collect::<Vec<_>>().join(BLOCKER_SEPARATOR)
}

fn describe_blocker(blocker: &ConsequenceBlocker) -> String {
    match blocker {
        ConsequenceBlocker::BranchCheckedOutElsewhere { worktree_path } => {
            format!("{BRANCH_CHECKED_OUT}: {worktree_path}")
        }
        ConsequenceBlocker::WorktreeIsCurrent => CURRENT_WORKTREE_BLOCKER.to_string(),
        ConsequenceBlocker::WorktreeLocked => LOCKED_WORKTREE_BLOCKER.to_string(),
        ConsequenceBlocker::BranchUnmerged { branch_name, checked_ref } => {
            format!("branch '{branch_name}' is not fully merged into {checked_ref}")
        }
        ConsequenceBlocker::DirtyWorktree => DIRTY_WORKTREE_BLOCKER.to_string(),
        ConsequenceBlocker::NestedRepository { path, reason } => {
            format!("{NESTED_REPOSITORY_BLOCKER}: {path}: {reason}")
        }
        ConsequenceBlocker::CommitOutsideRewritableRange { commit_oid } => {
            format!("commit {commit_oid} is outside the rewritable range")
        }
        ConsequenceBlocker::MergeCommitUnsupported { commit_oid } => {
            format!("commit {commit_oid} is a merge commit, which is unsupported")
        }
    }
}

pub fn current_worktree_path(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    match repo.workdir() {
        Some(workdir) => Ok(Some(path_as_string(
            &canonicalize_path(workdir, CURRENT_WORKTREE_OPERATION)?,
            CURRENT_WORKTREE_OPERATION,
        )?)),
        None => Ok(None),
    }
}

pub fn prune_worktrees(repo_path: &str) -> Result<WorktreePruneResult, Error> {
    prune_worktrees_with(repo_path, |_| Ok(()))
}

pub fn prune_worktrees_with(
    repo_path: &str,
    before_recovery: impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<WorktreePruneResult, Error> {
    #[cfg(unix)]
    {
        prune_worktrees_with_root_remove(repo_path, before_recovery, |parent, name| {
            rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)
                .map_err(std::io::Error::from)
        })
    }
    #[cfg(not(unix))]
    {
        prune_worktrees_inner(repo_path, before_recovery)
    }
}

#[cfg(unix)]
pub fn prune_worktrees_with_root_remove(
    repo_path: &str,
    before_recovery: impl FnMut(&Path) -> std::io::Result<()>,
    remove_legacy_root: impl FnMut(&std::os::fd::OwnedFd, &std::ffi::OsStr) -> std::io::Result<()>,
) -> Result<WorktreePruneResult, Error> {
    prune_worktrees_inner(repo_path, before_recovery, remove_legacy_root)
}

fn prune_worktrees_inner(
    repo_path: &str,
    mut before_recovery: impl FnMut(&Path) -> std::io::Result<()>,
    #[cfg(unix)] mut remove_legacy_root: impl FnMut(
        &std::os::fd::OwnedFd,
        &std::ffi::OsStr,
    ) -> std::io::Result<()>,
) -> Result<WorktreePruneResult, Error> {
    let repo = open_repository(repo_path)?;
    let common = repo
        .commondir()
        .canonicalize()
        .map_err(|error| repository_directory_error(repo.commondir(), error))?;
    let _lease = crate::checkout_reservations::lock(repo_path)?;
    #[cfg(unix)]
    let recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut checkout_parents = HashSet::new();
    let opened_checkout = repo.workdir().map(Path::to_path_buf);
    let mut unproved_listing_parents = HashSet::new();
    if let Some(workdir) = &opened_checkout {
        checkout_parents.insert(workdir.clone());
        unproved_listing_parents.insert(workdir.clone());
        if let Some(parent) = workdir.parent() {
            checkout_parents.insert(parent.to_path_buf());
            unproved_listing_parents.insert(parent.to_path_buf());
        }
    }
    for name in names.iter() {
        let name = worktree_name(name)?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        if let Some(parent) = worktree.path().parent() {
            checkout_parents.insert(parent.to_path_buf());
            if opened_checkout.as_deref().and_then(Path::parent) == Some(parent) {
                unproved_listing_parents.remove(parent);
            }
        }
    }

    let StagedRemovalRecovery {
        recovered: mut recovered_staged_paths,
        unrecovered: mut unrecovered_staged_paths,
        depth_capped,
        in_progress,
    } = recover_staged_removals(
        &common,
        &mut checkout_parents,
        &mut unproved_listing_parents,
        &mut before_recovery,
    )?;
    let mut completed_legacy_roots = Vec::new();
    for parent in &checkout_parents {
        if opened_checkout.as_deref() != Some(parent.as_path()) {
            continue;
        }
        let root = parent.join(REMOVAL_STAGING_DIRECTORY);
        let identity = match observe_removal_directory(&root)? {
            RemovalObservation::Missing => continue,
            RemovalObservation::Invalid => {
                unrecovered_staged_paths.push(path_as_string(&root, PRUNE_OPERATION)?);
                continue;
            }
            RemovalObservation::Directory(identity) => identity,
        };
        #[cfg(not(unix))]
        let _ = identity;
        let mut removable = true;
        for entry in std::fs::read_dir(&root).map_err(prune_error)? {
            let entry = entry.map_err(prune_error)?;
            if entry.file_name() != std::ffi::OsStr::new(MACOS_FINDER_FILE)
                || !entry.file_type().map_err(prune_error)?.is_file()
            {
                removable = false;
                break;
            }
        }
        if removable {
            let removed =
                crate::staged_directory_removal::remove_staged_directory_until_done(|| {
                    match before_recovery(&root) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                            return Ok(false);
                        }
                        Err(error) => return Err(error),
                    }
                    #[cfg(unix)]
                    {
                        crate::staged_directory_removal::remove_staged_directory_without_checkout_with_root_remove(
                            &root,
                            None,
                            MACOS_FINDER_FILE,
                            (identity.device, identity.inode),
                            &mut remove_legacy_root,
                        )
                    }
                    #[cfg(not(unix))]
                    {
                        crate::staged_directory_removal::remove_staged_directory_without_checkout(
                            &root,
                            None,
                            MACOS_FINDER_FILE,
                        )
                    }
                })
                .map_err(prune_error)?;
            if removed {
                completed_legacy_roots.push(path_as_string(&root, PRUNE_OPERATION)?);
            } else {
                unrecovered_staged_paths.push(path_as_string(&root, PRUNE_OPERATION)?);
            }
        }
    }
    recovered_staged_paths.sort();
    recovered_staged_paths.dedup();
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut pruned = Vec::new();
    for name in names.iter() {
        let name = worktree_name(name)?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        #[cfg(unix)]
        if recovery.reserves_checkout(worktree.path()) {
            continue;
        }
        if registration_prunable(&worktree)? {
            let record = worktree_record(&repo, &worktree)?;
            worktree.prune(None).map_err(|err| git_err(PRUNE_OPERATION, err))?;
            pruned.push(record);
        }
    }

    unrecovered_staged_paths.extend(list_unrecovered_staged_removals(
        &common,
        &checkout_parents,
        &unproved_listing_parents,
    )?);
    unrecovered_staged_paths
        .retain(|path| Path::new(path).file_name().is_none_or(|name| !in_progress.contains(name)));
    unrecovered_staged_paths.sort();
    unrecovered_staged_paths.dedup();
    let mut staged_path_outcomes = recovered_staged_paths
        .iter()
        .map(|path| StagedPathOutcome {
            path: path.clone(),
            status: StagedPathStatus::Completed,
            reason: None,
        })
        .chain(completed_legacy_roots.into_iter().map(|path| StagedPathOutcome {
            path,
            status: StagedPathStatus::Completed,
            reason: None,
        }))
        .chain(unrecovered_staged_paths.iter().map(|path| StagedPathOutcome {
            path: path.clone(),
            status: StagedPathStatus::RequiresAttention,
            reason: depth_capped.contains(path).then_some(StagedPathReason::StagedTreeDepth),
        }))
        .collect::<Vec<_>>();
    staged_path_outcomes.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(WorktreePruneResult {
        #[cfg(unix)]
        cleanup_recovery: recovery.outcomes,
        #[cfg(not(unix))]
        cleanup_recovery: Vec::new(),
        pruned_registrations: pruned,
        recovered_staged_paths,
        unrecovered_staged_paths,
        staged_path_outcomes,
    })
}

fn recover_staged_removals(
    common: &Path,
    checkout_parents: &mut HashSet<PathBuf>,
    unproved_listing_parents: &mut HashSet<PathBuf>,
    before_recovery: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<StagedRemovalRecovery, Error> {
    let recovery = common.join(REMOVAL_RECOVERY_DIRECTORY);
    match std::fs::symlink_metadata(&recovery) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Ok(StagedRemovalRecovery {
                unrecovered: vec![path_as_string(&recovery, PRUNE_OPERATION)?],
                ..StagedRemovalRecovery::default()
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StagedRemovalRecovery::default());
        }
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
    let entries = std::fs::read_dir(&recovery).map_err(prune_error)?;
    let mut recovered = Vec::new();
    let mut unrecovered = Vec::new();
    let mut depth_capped = Vec::new();
    let mut in_progress = HashSet::new();
    for entry in entries {
        let entry = entry.map_err(prune_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(REMOVAL_STAGING_PREFIX)
            && !name.starts_with(REMOVAL_ADMIN_STAGING_PREFIX)
        {
            continue;
        }
        let marker = entry.path();
        let record = read_removal_record(&marker);
        #[cfg(unix)]
        let mut quarantine_paths = Vec::new();
        #[cfg(not(unix))]
        let quarantine_paths: Vec<String> = Vec::new();
        let result = match record {
            RemovalRecordRead::Checkout(record)
                if removal_record_matches(common, &marker, &record) =>
            {
                if staged_removal_in_progress(&record.staging)? {
                    in_progress.insert(entry.file_name());
                    continue;
                }
                let parent = record.checkout.parent().ok_or_else(|| {
                    invalid_worktree(PRUNE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT)
                })?;
                checkout_parents.insert(parent.to_path_buf());
                unproved_listing_parents.insert(parent.to_path_buf());
                before_recovery(&record.staging).map_err(prune_error)?;
                let result = record_staged_depth_refusal(
                    recover_staged_removal(&record, &marker, before_recovery),
                    &marker,
                    &mut depth_capped,
                )?;
                #[cfg(unix)]
                if result.is_none()
                    && let Some(quarantine) = &record.quarantine
                {
                    append_existing_quarantine_paths(quarantine, &mut quarantine_paths)?;
                }
                result
            }
            RemovalRecordRead::Admin(record)
                if admin_removal_record_matches(common, &marker, &record) =>
            {
                let parent = record.checkout.parent().ok_or_else(|| {
                    invalid_worktree(PRUNE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT)
                })?;
                checkout_parents.insert(parent.to_path_buf());
                unproved_listing_parents.insert(parent.to_path_buf());
                recover_staged_admin(&record, &marker)?
            }
            RemovalRecordRead::Provenance(provenance) => {
                let result = record_staged_depth_refusal(
                    recover_provenance_removal(
                        common,
                        &marker,
                        &provenance,
                        checkout_parents,
                        unproved_listing_parents,
                        before_recovery,
                    ),
                    &marker,
                    &mut depth_capped,
                )?;
                #[cfg(unix)]
                if result.is_none()
                    && let Some(quarantine) = &provenance.quarantine
                {
                    append_existing_quarantine_paths(quarantine, &mut quarantine_paths)?;
                }
                result
            }
            _ => None,
        };
        match result {
            Some(path) => recovered.push(path),
            None => {
                unrecovered.extend(quarantine_paths);
                if !matches!(
                    std::fs::symlink_metadata(&marker),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound
                ) {
                    unrecovered.push(path_as_string(&marker, PRUNE_OPERATION)?);
                }
            }
        }
    }
    recovered.sort();
    unrecovered.sort();
    Ok(StagedRemovalRecovery { recovered, unrecovered, depth_capped, in_progress })
}

#[derive(Default)]
struct StagedRemovalRecovery {
    recovered: Vec<String>,
    unrecovered: Vec<String>,
    depth_capped: Vec<String>,
    in_progress: HashSet<std::ffi::OsString>,
}

fn read_removal_record(path: &Path) -> RemovalRecordRead {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return RemovalRecordRead::Invalid;
    };
    if !metadata.is_file() || metadata.len() > MAX_REMOVAL_RECORD_BYTES {
        return RemovalRecordRead::Invalid;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return RemovalRecordRead::Invalid;
    };
    let Ok(opened) = file.metadata() else {
        return RemovalRecordRead::Invalid;
    };
    if !opened.is_file() {
        return RemovalRecordRead::Invalid;
    }
    #[cfg(unix)]
    if metadata.dev() != opened.dev() || metadata.ino() != opened.ino() {
        return RemovalRecordRead::Invalid;
    }
    let mut bytes = Vec::new();
    if file.take(MAX_REMOVAL_RECORD_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return RemovalRecordRead::Invalid;
    }
    if bytes.len() as u64 > MAX_REMOVAL_RECORD_BYTES {
        return RemovalRecordRead::Invalid;
    }
    let Some(name) = path.file_name() else {
        return RemovalRecordRead::Invalid;
    };
    if name.to_string_lossy().starts_with(REMOVAL_ADMIN_STAGING_PREFIX) {
        match serde_json::from_slice(&bytes) {
            Ok(record) => RemovalRecordRead::Admin(record),
            Err(_) => RemovalRecordRead::Invalid,
        }
    } else {
        match serde_json::from_slice::<RemovalRecord>(&bytes) {
            Ok(record) => RemovalRecordRead::Checkout(record),
            Err(_) if bytes.len() as u64 <= MAX_REMOVAL_PROVENANCE_BYTES => {
                match serde_json::from_slice(&bytes) {
                    Ok(provenance) => RemovalRecordRead::Provenance(provenance),
                    Err(_) => RemovalRecordRead::Invalid,
                }
            }
            Err(_) => RemovalRecordRead::Invalid,
        }
    }
}

fn removal_record_matches(common: &Path, marker: &Path, record: &RemovalRecord) -> bool {
    let Some(checkout_parent) = record.checkout.parent() else {
        return false;
    };
    let Some(admin_name) = record.admin.file_name() else {
        return false;
    };
    let legacy_staging_root = checkout_parent.join(REMOVAL_STAGING_DIRECTORY);
    record.version == REMOVAL_RECORD_VERSION
        && record.staging.file_name() != Some(std::ffi::OsStr::new(REMOVAL_STAGING_DIRECTORY))
        && (record.staging.parent() == Some(checkout_parent)
            || (record.provenance_file && record.staging.parent() == Some(common))
            || (record.staging.parent() == Some(legacy_staging_root.as_path())
                && std::fs::symlink_metadata(&legacy_staging_root)
                    .is_ok_and(|metadata| metadata.is_dir())))
        && record.checkout.is_absolute()
        && record.staging.is_absolute()
        && record.admin.is_absolute()
        && record.staged_admin.is_absolute()
        && ![&record.checkout, &record.staging, &record.admin, &record.staged_admin]
            .iter()
            .any(|path| has_parent_component(path))
        && record.staging.file_name() == marker.file_name()
        && removal_path_matches(&record.admin, &common.join(WORKTREE_ADMIN_DIR).join(admin_name))
        && record.staged_admin.parent().is_some_and(|parent| removal_path_matches(parent, common))
        && record
            .staged_admin
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(REMOVAL_ADMIN_STAGING_PREFIX))
}

fn admin_removal_record_matches(common: &Path, marker: &Path, record: &AdminRemovalRecord) -> bool {
    let Some(admin_name) = record.admin.file_name() else {
        return false;
    };
    record.version == REMOVAL_RECORD_VERSION
        && record.checkout.is_absolute()
        && record.checkout.parent().is_some()
        && record.admin.is_absolute()
        && record.staged_admin.is_absolute()
        && ![&record.checkout, &record.admin, &record.staged_admin]
            .iter()
            .any(|path| has_parent_component(path))
        && removal_path_matches(&record.admin, &common.join(WORKTREE_ADMIN_DIR).join(admin_name))
        && record.staged_admin.parent().is_some_and(|parent| removal_path_matches(parent, common))
        && record.staged_admin.file_name() == marker.file_name()
}

fn recover_staged_admin(
    record: &AdminRemovalRecord,
    marker: &Path,
) -> Result<Option<String>, Error> {
    let admin = match_removal_directory(&record.admin, &record.admin_identity)?;
    let staged_admin = match_removal_directory(&record.staged_admin, &record.admin_identity)?;
    if (!record.registration_only
        && !matches!(observe_removal_directory(&record.checkout)?, RemovalObservation::Missing))
        || admin == RemovalMatch::Mismatch
        || staged_admin == RemovalMatch::Mismatch
        || (admin == RemovalMatch::Present && staged_admin == RemovalMatch::Present)
    {
        return Ok(None);
    }
    if record.registration_only {
        let checkout_accessible = match std::fs::read_dir(&record.checkout) {
            Ok(_) => true,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                ) =>
            {
                false
            }
            Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
        };
        if checkout_accessible {
            let expected_gitdir = format!("{GITDIR_PREFIX}{}", record.admin.display());
            let checkout_gitlink = record.checkout.join(GITLINK_FILE);
            let expected_gitlink = path_as_string(&checkout_gitlink, PRUNE_OPERATION)?;
            let registered_admin = if staged_admin == RemovalMatch::Present {
                &record.staged_admin
            } else if admin == RemovalMatch::Present {
                &record.admin
            } else {
                return Ok(None);
            };
            if !removal_link_matches(&checkout_gitlink, &expected_gitdir, false)
                || !removal_link_matches(
                    &registered_admin.join(GITDIR_FILE),
                    &expected_gitlink,
                    false,
                )
            {
                return Ok(None);
            }
            if staged_admin == RemovalMatch::Present {
                std::fs::rename(&record.staged_admin, &record.admin).map_err(prune_error)?;
            }
            remove_removal_record(marker, PRUNE_OPERATION)?;
            return Ok(Some(path_as_string(&record.staged_admin, PRUNE_OPERATION)?));
        }
    }
    if admin == RemovalMatch::Present {
        let expected = record.checkout.join(GITLINK_FILE);
        let matches = if record.registration_only {
            inaccessible_registration_link_matches(
                &record.admin.join(GITDIR_FILE),
                &expected,
                false,
            )
        } else {
            removal_link_matches(
                &record.admin.join(GITDIR_FILE),
                &path_as_string(&expected, PRUNE_OPERATION)?,
                false,
            )
        };
        if !matches {
            return Ok(None);
        }
        if record.registration_only && admin_modules_present(&record.admin)? {
            return Err(worktree_err(PRUNE_OPERATION, NESTED_REPOSITORY_BLOCKER));
        }
        std::fs::rename(&record.admin, &record.staged_admin).map_err(prune_error)?;
    }
    if staged_admin == RemovalMatch::Present || admin == RemovalMatch::Present {
        let expected = record.checkout.join(GITLINK_FILE);
        let matches = if record.registration_only {
            inaccessible_registration_link_matches(
                &record.staged_admin.join(GITDIR_FILE),
                &expected,
                true,
            )
        } else {
            removal_link_matches(
                &record.staged_admin.join(GITDIR_FILE),
                &path_as_string(&expected, PRUNE_OPERATION)?,
                true,
            )
        };
        if staged_admin == RemovalMatch::Present && !matches {
            return Ok(None);
        }
        if record.registration_only && admin_modules_present(&record.staged_admin)? {
            return Err(worktree_err(PRUNE_OPERATION, NESTED_REPOSITORY_BLOCKER));
        }
        remove_staged_directory(&record.staged_admin).map_err(prune_error)?;
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&record.staged_admin, PRUNE_OPERATION)?))
}

fn recover_staged_removal(
    record: &RemovalRecord,
    marker: &Path,
    before_attempt: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<Option<String>, Error> {
    #[cfg(not(unix))]
    let _ = before_attempt;
    #[cfg(unix)]
    if let Some(quarantine) = &record.quarantine {
        match reconcile_recorded_checkout_quarantine(marker, record, quarantine)? {
            crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                return Ok(None);
            }
            crate::staged_directory_removal::QuarantineReconciliation::Removed
                if quarantine.snapshot_checkout =>
            {
                clear_snapshot_checkout_quarantine(
                    marker,
                    &record.staging.join(STAGED_CHECKOUT_DIRECTORY),
                    (record.checkout_identity.device, record.checkout_identity.inode),
                    true,
                )
                .map_err(prune_error)?;
            }
            _ => {}
        }
    }
    let staged = record.staging.join(STAGED_CHECKOUT_DIRECTORY);
    let mut checkout = match_removal_directory(&record.checkout, &record.checkout_identity)?;
    let staging = match_removal_directory(&record.staging, &record.staging_identity)?;
    let staged_checkout = match_removal_directory(&staged, &record.checkout_identity)?;
    let mut admin = match_removal_directory(&record.admin, &record.admin_identity)?;
    let staged_admin = match_removal_directory(&record.staged_admin, &record.admin_identity)?;
    let gitlink = format!("{GITDIR_PREFIX}{}", record.admin.display());
    if staged_admin == RemovalMatch::Missing {
        let added_again = checkout == RemovalMatch::Mismatch
            && removal_link_matches(&record.checkout.join(GITLINK_FILE), &gitlink, false);
        if admin == RemovalMatch::Mismatch || added_again {
            admin = RemovalMatch::Missing;
        }
        if admin == RemovalMatch::Missing && checkout == RemovalMatch::Mismatch {
            checkout = RemovalMatch::Missing;
        }
    }
    if [&checkout, &staging, &staged_checkout, &admin, &staged_admin]
        .iter()
        .any(|state| **state == RemovalMatch::Mismatch)
        || (checkout == RemovalMatch::Present && staged_checkout == RemovalMatch::Present)
        || (admin == RemovalMatch::Present && staged_admin == RemovalMatch::Present)
        || (staged_checkout == RemovalMatch::Present && staging == RemovalMatch::Missing)
        || (staging == RemovalMatch::Present
            && record.provenance_file
            && !staging_provenance_matches(&record.staging, marker)?)
    {
        return Ok(None);
    }
    let expected_admin_link = path_as_string(&record.checkout.join(GITLINK_FILE), PRUNE_OPERATION)?;
    if admin == RemovalMatch::Present
        && !removal_link_matches(&record.admin.join(GITDIR_FILE), &expected_admin_link, false)
    {
        return Ok(None);
    }
    if staged_admin == RemovalMatch::Present
        && !removal_link_matches(&record.staged_admin.join(GITDIR_FILE), &expected_admin_link, true)
    {
        return Ok(None);
    }
    if staged_checkout == RemovalMatch::Present
        && !removal_link_matches(
            &staged.join(GITLINK_FILE),
            &gitlink,
            admin == RemovalMatch::Missing,
        )
    {
        return Ok(None);
    }
    if checkout == RemovalMatch::Present {
        if staged_admin == RemovalMatch::Present || admin == RemovalMatch::Missing {
            return Ok(None);
        }
        if staging == RemovalMatch::Present && !remove_recorded_staging_directory(record, marker)? {
            return Ok(None);
        }
        remove_removal_record(marker, PRUNE_OPERATION)?;
        return Ok(Some(path_as_string(&record.staging, PRUNE_OPERATION)?));
    }
    if admin == RemovalMatch::Present && admin_modules_present(&record.admin)?
        || staged_admin == RemovalMatch::Present && admin_modules_present(&record.staged_admin)?
    {
        return Ok(None);
    }
    if admin == RemovalMatch::Present {
        std::fs::rename(&record.admin, &record.staged_admin).map_err(prune_error)?;
    }
    if staged_checkout == RemovalMatch::Present {
        #[cfg(unix)]
        let removal = remove_recorded_checkout_with(record, marker, before_attempt);
        #[cfg(not(unix))]
        let removal = remove_recorded_checkout(record, marker);
        match removal {
            Ok(()) => {}
            #[cfg(unix)]
            Err(error) if crate::merge_cleanup::is_staged_tree_depth_error(&error) => {
                return Err(staged_tree_io_error(&record.staging, &error));
            }
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                return Ok(None);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::InvalidData
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(staged_tree_io_error(&record.staging, &error)),
        }
    }
    if staging == RemovalMatch::Present && !remove_recorded_staging_directory(record, marker)? {
        return Ok(None);
    }
    if staged_admin == RemovalMatch::Present || admin == RemovalMatch::Present {
        remove_staged_directory(&record.staged_admin).map_err(prune_error)?;
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&record.staging, PRUNE_OPERATION)?))
}

fn staging_contents_match(path: &Path, provenance_name: Option<&str>) -> Result<bool, Error> {
    let Some(entries) = present(std::fs::read_dir(path))? else {
        return Ok(false);
    };
    for entry in entries {
        let entry = entry.map_err(prune_error)?;
        let name = entry.file_name();
        if name.as_os_str() == std::ffi::OsStr::new(STAGED_CHECKOUT_DIRECTORY) {
            continue;
        }
        if (name.as_os_str() != std::ffi::OsStr::new(MACOS_FINDER_FILE)
            && !provenance_name
                .is_some_and(|provenance| name.as_os_str() == std::ffi::OsStr::new(provenance))
            && !provenance_name.is_some_and(|_| {
                name.as_os_str() == std::ffi::OsStr::new(REMOVAL_REPOSITORY_IDENTITY_FILE)
            }))
            || !entry.file_type().map_err(prune_error)?.is_file()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn staging_provenance_matches(staging: &Path, marker: &Path) -> Result<bool, Error> {
    let token = staging.join(REMOVAL_PROVENANCE_FILE);
    let Some(name) = staging.file_name() else {
        return Ok(false);
    };
    let metadata = match std::fs::symlink_metadata(&token) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    };
    if !metadata.is_file() || metadata.len() != name.as_encoded_bytes().len() as u64 {
        return Ok(false);
    }
    let bytes = std::fs::read(&token).map_err(prune_error)?;
    if bytes.as_slice() != name.as_encoded_bytes() {
        return Ok(false);
    }
    let identity = staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
    match std::fs::symlink_metadata(&identity) {
        Ok(_) => {
            let common = marker
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
            staging_repository_identity_matches(&identity, common)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
}

#[cfg(unix)]
fn staged_tree_depth_refusal(staging_path: &Path, error: &std::io::Error) -> Option<Error> {
    let deep_path = crate::merge_cleanup::staged_tree_depth_path(error)?;
    Some(Error::WorktreeStagedDeletionFailed {
        staging_path: staging_path.to_path_buf(),
        detail: format!(
            "{STAGED_TREE_DEPTH_REFUSAL} of {} components at {}",
            crate::staged_directory_removal::MAX_STAGED_TREE_DEPTH,
            deep_path.display()
        ),
        cause: StagedDeletionCause::StagedTreeDepth,
    })
}

fn staged_deletion_failure(staging_path: &Path, error: &std::io::Error) -> Error {
    #[cfg(unix)]
    if let Some(refusal) = staged_tree_depth_refusal(staging_path, error) {
        return refusal;
    }
    Error::WorktreeStagedDeletionFailed {
        staging_path: staging_path.to_path_buf(),
        detail: format!("{}: {error}", staging_path.display()),
        cause: StagedDeletionCause::Other,
    }
}

fn staged_tree_io_error(staging_path: &Path, error: &std::io::Error) -> Error {
    #[cfg(unix)]
    if let Some(refusal) = staged_tree_depth_refusal(staging_path, error) {
        return refusal;
    }
    #[cfg(not(unix))]
    let _ = staging_path;
    worktree_err(PRUNE_OPERATION, &error.to_string())
}

fn record_staged_depth_refusal(
    result: Result<Option<String>, Error>,
    marker: &Path,
    depth_capped: &mut Vec<String>,
) -> Result<Option<String>, Error> {
    match result {
        Err(Error::WorktreeStagedDeletionFailed {
            cause: StagedDeletionCause::StagedTreeDepth,
            ..
        }) => {
            depth_capped.push(path_as_string(marker, PRUNE_OPERATION)?);
            Ok(None)
        }
        other => other,
    }
}

fn remove_recorded_staging_directory(record: &RemovalRecord, marker: &Path) -> Result<bool, Error> {
    remove_staging_repository_identity(&record.staging, marker)?;
    #[cfg(not(unix))]
    let _ = marker;
    #[cfg(unix)]
    let snapshot_removed = !record.provenance_file
        || !staging_contents_match(&record.staging, Some(REMOVAL_PROVENANCE_FILE))?;
    #[cfg(unix)]
    let removed = if snapshot_removed {
        remove_identity_bound_staging_tree(
            &record.staging,
            (record.staging_identity.device, record.staging_identity.inode),
            record.provenance_file.then_some(REMOVAL_PROVENANCE_FILE),
            marker,
        )
    } else {
        crate::staged_directory_removal::remove_staged_directory_until_done(|| {
            crate::staged_directory_removal::remove_staged_directory_without_checkout_recorded(
                &record.staging,
                REMOVAL_PROVENANCE_FILE,
                MACOS_FINDER_FILE,
                (record.staging_identity.device, record.staging_identity.inode),
                |path, identity| record_removal_record_quarantine(marker, record, path, identity),
            )
        })
    };
    #[cfg(not(unix))]
    let removed = crate::staged_directory_removal::remove_staged_directory_without_checkout(
        &record.staging,
        record.provenance_file.then_some(REMOVAL_PROVENANCE_FILE),
        MACOS_FINDER_FILE,
    );
    let removed = removed.map_err(|error| staged_tree_io_error(&record.staging, &error))?;
    #[cfg(unix)]
    if removed {
        let RemovalRecordRead::Checkout(updated) = read_removal_record(marker) else {
            return Ok(false);
        };
        if let Some(quarantine) = &updated.quarantine
            && !matches!(
                reconcile_recorded_checkout_quarantine(marker, &updated, quarantine)?,
                crate::staged_directory_removal::QuarantineReconciliation::Removed
            )
        {
            return Ok(false);
        }
    }
    Ok(removed)
}

#[cfg(unix)]
fn remove_identity_bound_staging_tree(
    staging: &Path,
    stage_identity: (u64, u64),
    protected: Option<&str>,
    marker: &Path,
) -> std::io::Result<bool> {
    let parent = staging.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let name = staging
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    crate::staged_directory_removal::remove_staged_directory_until_done(|| {
        let attempt = || -> std::io::Result<()> {
            let recorded = match read_removal_record(marker) {
                RemovalRecordRead::Checkout(record) => record.quarantine,
                RemovalRecordRead::Provenance(provenance) => provenance.quarantine,
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            };
            if let Some(quarantine) = recorded
                && quarantine.snapshot_tree
                && !quarantine.snapshot_checkout
            {
                if (quarantine.staging_device, quarantine.staging_inode) != stage_identity {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                let reconciliation = if quarantine_is_pending(&quarantine) {
                    crate::staged_directory_removal::reconcile_pending_quarantine(
                        staging,
                        &quarantine.path,
                        stage_identity,
                        false,
                    )?
                } else {
                    crate::staged_directory_removal::reconcile_snapshot_quarantine(
                        staging,
                        &quarantine.path,
                        &recorded_quarantine_identity(&quarantine),
                        Some(STAGED_CHECKOUT_DIRECTORY),
                        false,
                    )?
                };
                match reconciliation {
                    crate::staged_directory_removal::QuarantineReconciliation::Removed => {
                        return Ok(());
                    }
                    crate::staged_directory_removal::QuarantineReconciliation::Staged => {}
                    crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                }
            }
            let parent_metadata = std::fs::symlink_metadata(parent)?;
            if !parent_metadata.is_dir() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            let parent_identity = (parent_metadata.dev(), parent_metadata.ino());
            let entries = crate::staged_directory_removal::record_staged_checkout_snapshot(
                parent,
                name,
                parent_identity,
                stage_identity,
            )?;
            crate::staged_directory_removal::remove_snapshot_directory_bound_all_recorded(
                staging,
                &entries,
                parent_identity,
                stage_identity,
                protected,
                |path, identity| record_snapshot_quarantine(marker, path, identity, false),
            )
        };
        match attempt() {
            Ok(()) => Ok(true),
            Err(error) if is_declined_removal_attempt(&error) => Ok(false),
            Err(error) => Err(error),
        }
    })
}

fn remove_staging_repository_identity(staging: &Path, marker: &Path) -> Result<(), Error> {
    let path = staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
    let common = marker
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    if !staging_repository_identity_matches(&path, common)? {
        return Ok(());
    }
    std::fs::remove_file(path).map_err(prune_error)
}

fn recover_provenance_removal(
    common: &Path,
    marker: &Path,
    provenance: &RemovalProvenance,
    checkout_parents: &mut HashSet<PathBuf>,
    unproved_listing_parents: &mut HashSet<PathBuf>,
    before_recovery: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<Option<String>, Error> {
    if !provenance_paths_match(common, marker, provenance)? {
        return Ok(None);
    }
    if provenance.setup_pending {
        return recover_pending_removal_setup(marker, provenance, before_recovery);
    }
    let parent = provenance
        .original_checkout
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    checkout_parents.insert(parent.to_path_buf());
    unproved_listing_parents.insert(parent.to_path_buf());
    #[cfg(unix)]
    if let Some(quarantine) = &provenance.quarantine {
        let quarantine_present = present(std::fs::symlink_metadata(&quarantine.path))?.is_some();
        if quarantine_present && !quarantine_provenance_is_verifiable(provenance, quarantine)? {
            return Ok(None);
        }
        match reconcile_recorded_removal_quarantine(marker, provenance, quarantine)
            .map_err(prune_error)?
        {
            crate::staged_directory_removal::QuarantineReconciliation::Staged => {}
            crate::staged_directory_removal::QuarantineReconciliation::Removed => {
                if quarantine.snapshot_checkout {
                    clear_snapshot_checkout_quarantine(
                        marker,
                        &provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY),
                        (quarantine.staging_device, quarantine.staging_inode),
                        true,
                    )
                    .map_err(prune_error)?;
                } else {
                    remove_removal_record(marker, PRUNE_OPERATION)?;
                    return Ok(Some(path_as_string(
                        &provenance.staging_directory,
                        PRUNE_OPERATION,
                    )?));
                }
            }
            crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                return Ok(None);
            }
        }
    }
    let Some(validated) = validated_staged_provenance(provenance)? else {
        return Ok(None);
    };
    before_recovery(&provenance.staging_directory).map_err(prune_error)?;
    if validated.staged_checkout_present {
        #[cfg(unix)]
        if !recover_staged_checkout(
            &provenance.staging_directory,
            &validated,
            marker,
            before_recovery,
        )? {
            return Ok(None);
        }
        #[cfg(not(unix))]
        return Ok(None);
    }
    let identity = provenance.staging_directory.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
    match std::fs::symlink_metadata(&identity) {
        Ok(_) => {
            if !staging_repository_identity_matches(&identity, common)? {
                return Ok(None);
            }
            remove_staging_repository_identity(&provenance.staging_directory, marker)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
    #[cfg(unix)]
    let snapshot_removed =
        !staging_contents_match(&provenance.staging_directory, Some(REMOVAL_PROVENANCE_FILE))?;
    #[cfg(unix)]
    let removed = if snapshot_removed {
        remove_identity_bound_staging_tree(
            &provenance.staging_directory,
            validated.staging_identity,
            Some(REMOVAL_PROVENANCE_FILE),
            marker,
        )
    } else {
        crate::staged_directory_removal::remove_staged_directory_until_done(|| {
            crate::staged_directory_removal::remove_staged_directory_without_checkout_recorded(
                &provenance.staging_directory,
                REMOVAL_PROVENANCE_FILE,
                MACOS_FINDER_FILE,
                validated.staging_identity,
                |path, identity| record_removal_quarantine(marker, provenance, path, identity),
            )
        })
    };
    #[cfg(not(unix))]
    let removed = crate::staged_directory_removal::remove_staged_directory_without_checkout(
        &provenance.staging_directory,
        Some(REMOVAL_PROVENANCE_FILE),
        MACOS_FINDER_FILE,
    );
    if !removed.map_err(|error| staged_tree_io_error(&provenance.staging_directory, &error))? {
        return Ok(None);
    }
    #[cfg(unix)]
    if let RemovalRecordRead::Provenance(recorded) = read_removal_record(marker) {
        if let Some(quarantine) = &recorded.quarantine
            && !matches!(
                reconcile_recorded_removal_quarantine(marker, &recorded, quarantine)
                    .map_err(prune_error)?,
                crate::staged_directory_removal::QuarantineReconciliation::Removed
            )
        {
            return Ok(None);
        }
    } else {
        return Ok(None);
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&provenance.staging_directory, PRUNE_OPERATION)?))
}

fn recover_pending_removal_setup(
    marker: &Path,
    provenance: &RemovalProvenance,
    before_recovery: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<Option<String>, Error> {
    let recoverable = match observe_removal_directory(&provenance.admin)? {
        RemovalObservation::Missing => true,
        RemovalObservation::Directory(_) => {
            matches!(
                observe_removal_directory(&provenance.original_checkout)?,
                RemovalObservation::Directory(_)
            ) && worktree_links_match(&provenance.admin, &provenance.original_checkout)?
        }
        RemovalObservation::Invalid => false,
    };
    if provenance.quarantine.is_some() || !recoverable {
        return Ok(None);
    }
    before_recovery(&provenance.staging_directory).map_err(prune_error)?;
    #[cfg(unix)]
    let mut stage_identity = None;
    let removed = crate::staged_directory_removal::remove_staged_directory_until_done(|| {
        match std::fs::symlink_metadata(&provenance.staging_directory) {
            Ok(metadata) if metadata.is_dir() => {
                #[cfg(unix)]
                {
                    let identity = (metadata.dev(), metadata.ino());
                    if stage_identity.is_some_and(|recorded| recorded != identity) {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                    stage_identity = Some(identity);
                }
            }
            Ok(_) => return Err(std::io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(error),
        }
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(&provenance.staging_directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if ![REMOVAL_PROVENANCE_FILE, REMOVAL_REPOSITORY_IDENTITY_FILE, MACOS_FINDER_FILE]
                .iter()
                .any(|allowed| name == std::ffi::OsStr::new(*allowed))
                || !entry.file_type()?.is_file()
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            paths.push(entry.path());
        }
        for path in paths {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        before_recovery(&provenance.staging_directory)?;
        #[cfg(unix)]
        {
            let metadata = std::fs::symlink_metadata(&provenance.staging_directory)?;
            if !metadata.is_dir() || stage_identity != Some((metadata.dev(), metadata.ino())) {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        }
        match std::fs::remove_dir(&provenance.staging_directory) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(false),
            Err(error) => Err(error),
        }
    });
    match removed {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Ok(None),
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
    #[cfg(unix)]
    {
        let parent = provenance
            .staging_directory
            .parent()
            .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_STAGING_DIRECTORY))?;
        std::fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(prune_error)?;
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&provenance.staging_directory, PRUNE_OPERATION)?))
}

#[cfg(unix)]
fn recover_staged_checkout(
    staging: &Path,
    validated: &ValidatedRemovalProvenance,
    marker: &Path,
    before_attempt: &mut impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<bool, Error> {
    let Some(checkout_identity) = validated.checkout_identity else {
        return Ok(false);
    };
    match remove_checkout_with_retry(
        staging,
        validated.staging_identity,
        checkout_identity,
        Some(&validated.checkout_entries),
        None,
        marker,
        before_attempt,
    ) {
        Ok(()) => Ok(true),
        Err(error) if crate::merge_cleanup::is_staged_tree_depth_error(&error) => {
            Err(staged_tree_io_error(staging, &error))
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidData
                    | std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::NotADirectory
                    | std::io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(staged_tree_io_error(staging, &error)),
    }
}

fn provenance_paths_match(
    common: &Path,
    marker: &Path,
    provenance: &RemovalProvenance,
) -> Result<bool, Error> {
    let marker_name = marker.file_name().and_then(|name| name.to_str());
    let Some(name) = marker_name.filter(|name| name.starts_with(REMOVAL_STAGING_PREFIX)) else {
        return Ok(false);
    };
    if name == REMOVAL_STAGING_DIRECTORY {
        return Ok(false);
    }
    if provenance.repository_identity.as_path() != common
        || provenance.token != name
        || provenance.staging_directory.file_name().and_then(|name| name.to_str()) != Some(name)
        || !provenance.original_checkout.parent().is_some_and(|parent| {
            provenance.staging_directory.parent() == Some(parent)
                || provenance.staging_directory.parent()
                    == Some(parent.join(REMOVAL_STAGING_DIRECTORY).as_path())
                || provenance.staging_directory.parent() == Some(common)
        })
        || provenance.admin.parent() != Some(common.join(WORKTREE_ADMIN_DIR).as_path())
        || !absolute_normal_path(&provenance.original_checkout)
        || !absolute_normal_path(&provenance.admin)
        || !absolute_normal_path(&provenance.staging_directory)
        || provenance.quarantine.as_ref().is_some_and(|quarantine| {
            quarantine.path.parent()
                != if quarantine.snapshot_checkout {
                    Some(provenance.staging_directory.as_path())
                } else {
                    provenance.staging_directory.parent()
                }
                || (quarantine.snapshot_checkout && !quarantine.snapshot_tree)
                || !quarantine.path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                    name.starts_with(
                        crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX,
                    )
                })
                || !absolute_normal_path(&quarantine.path)
                || quarantine.path == provenance.staging_directory
                || quarantine.path == provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY)
                || quarantine.staging_device == 0
                || quarantine.staging_inode == 0
                || !quarantine_identity_is_valid(quarantine)
                || quarantine
                    .stage_token_identity
                    .is_some_and(|(device, inode)| device == 0 || inode == 0)
                || quarantine
                    .sidecar_identity
                    .is_some_and(|(device, inode)| device == 0 || inode == 0)
                || quarantine.holder.as_ref().is_some_and(|holder| {
                    holder.path.parent() != quarantine.path.parent()
                        || !holder.path.file_name().and_then(|name| name.to_str()).is_some_and(
                            |name| {
                                name.starts_with(
                                    crate::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX,
                                )
                            },
                        )
                        || !absolute_normal_path(&holder.path)
                        || holder.identity.0 == 0
                        || holder.identity.1 == 0
                })
        })
    {
        return Ok(false);
    }
    let staging_root = provenance
        .staging_directory
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let Some(root_metadata) = present(std::fs::symlink_metadata(staging_root))? else {
        return Ok(false);
    };
    if !root_metadata.is_dir() {
        return Ok(false);
    }
    let checkout_parent = provenance
        .original_checkout
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let Some(canonical_parent) = present(checkout_parent.canonicalize())? else {
        return Ok(false);
    };
    let Some(canonical_staging_root) = present(staging_root.canonicalize())? else {
        return Ok(false);
    };
    if canonical_staging_root != canonical_parent
        && canonical_staging_root != canonical_parent.join(REMOVAL_STAGING_DIRECTORY)
        && canonical_staging_root != common
    {
        return Ok(false);
    }
    Ok(true)
}

fn validated_staged_provenance(
    provenance: &RemovalProvenance,
) -> Result<Option<ValidatedRemovalProvenance>, Error> {
    validated_removal_provenance_at(
        provenance,
        &provenance.staging_directory,
        &provenance.staging_directory,
    )
}

#[cfg(unix)]
fn quarantine_provenance_is_verifiable(
    provenance: &RemovalProvenance,
    quarantine: &RemovalQuarantine,
) -> Result<bool, Error> {
    if quarantine.snapshot_tree {
        return Ok(true);
    }
    let expected = (quarantine.staging_device, quarantine.staging_inode);
    let staged = &provenance.staging_directory;
    if quarantine_is_pending(quarantine) {
        return Ok(validated_removal_provenance_at(provenance, staged, staged)?
            .is_some_and(|validated| validated.staging_identity == expected));
    }
    if validated_removal_provenance_at(provenance, staged, staged)?
        .is_some_and(|validated| validated.staging_identity == expected)
    {
        return Ok(true);
    }
    let moved = quarantine.path.join(&provenance.token);
    for token_directory in [&moved, &quarantine.path] {
        if validated_removal_provenance_at(provenance, &moved, token_directory)?
            .is_some_and(|validated| validated.staging_identity == expected)
        {
            return Ok(true);
        }
    }
    crate::staged_directory_removal::recorded_token_only_quarantine_is_verifiable(
        staged,
        &quarantine.path,
        &recorded_quarantine_identity(quarantine),
    )
    .map_err(prune_error)
}

fn validated_removal_provenance_at(
    provenance: &RemovalProvenance,
    staging_directory: &Path,
    token_directory: &Path,
) -> Result<Option<ValidatedRemovalProvenance>, Error> {
    let staging_root = staging_directory
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let Some(root_metadata) = present(std::fs::symlink_metadata(staging_root))? else {
        return Ok(None);
    };
    let Some(staging_metadata) = present(std::fs::symlink_metadata(staging_directory))? else {
        return Ok(None);
    };
    if !root_metadata.is_dir() || !staging_metadata.is_dir() {
        return Ok(None);
    }
    let token_path = token_directory.join(REMOVAL_PROVENANCE_FILE);
    let Some(token_metadata) = present(std::fs::symlink_metadata(&token_path))? else {
        return Ok(None);
    };
    if !token_metadata.is_file() || token_metadata.len() != provenance.token.len() as u64 {
        return Ok(None);
    }
    let Some(token) = present(std::fs::read_to_string(&token_path))? else {
        return Ok(None);
    };
    if token != provenance.token {
        return Ok(None);
    }
    let staged_checkout = staging_directory.join(STAGED_CHECKOUT_DIRECTORY);
    #[cfg(unix)]
    let mut checkout_identity = None;
    #[cfg(unix)]
    let mut checkout_entries = Vec::new();
    let staged_checkout_present = match std::fs::symlink_metadata(&staged_checkout) {
        Ok(metadata) if metadata.is_dir() => {
            #[cfg(unix)]
            {
                checkout_identity = Some((metadata.dev(), metadata.ino()));
            }
            if !staged_checkout_gitlink_matches(
                &staged_checkout.join(GITLINK_FILE),
                &provenance.admin,
            )? {
                return Ok(None);
            }
            #[cfg(unix)]
            {
                let recorded = crate::staged_directory_removal::record_staged_checkout_snapshot(
                    staging_directory,
                    STAGED_CHECKOUT_DIRECTORY,
                    (staging_metadata.dev(), staging_metadata.ino()),
                    (metadata.dev(), metadata.ino()),
                );
                checkout_entries = match recorded {
                    Ok(entries) => entries,
                    Err(error) if crate::merge_cleanup::is_staged_tree_depth_error(&error) => {
                        return Err(staged_tree_io_error(staging_directory, &error));
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::InvalidData
                                | std::io::ErrorKind::NotFound
                                | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        return Ok(None);
                    }
                    Err(error) => return Err(staged_tree_io_error(staging_directory, &error)),
                };
            }
            true
        }
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    };
    Ok(Some(ValidatedRemovalProvenance {
        staged_checkout_present,
        #[cfg(unix)]
        staging_identity: (staging_metadata.dev(), staging_metadata.ino()),
        #[cfg(unix)]
        checkout_identity,
        #[cfg(unix)]
        checkout_entries,
    }))
}

fn staged_checkout_gitlink_matches(gitlink_path: &Path, admin: &Path) -> Result<bool, Error> {
    let Some(metadata) = present(std::fs::symlink_metadata(gitlink_path))? else {
        return Ok(false);
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    let Some(bytes) = read_link_bytes(gitlink_path, PRUNE_OPERATION)? else {
        return Ok(false);
    };
    if bytes.len() > MAX_WORKTREE_LINK_BYTES {
        return Ok(false);
    }
    let Ok(link) = String::from_utf8(bytes) else {
        return Ok(false);
    };
    Ok(link
        .trim_end_matches('\n')
        .strip_prefix(GITDIR_PREFIX)
        .is_some_and(|path| removal_path_matches(Path::new(path), admin)))
}

fn absolute_normal_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
}

fn list_unrecovered_staged_removals(
    common: &Path,
    checkout_parents: &HashSet<PathBuf>,
    unproved_listing_parents: &HashSet<PathBuf>,
) -> Result<Vec<String>, Error> {
    let mut paths = HashSet::new();
    for entry in std::fs::read_dir(common).map_err(prune_error)? {
        let entry = entry.map_err(prune_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(REMOVAL_ADMIN_STAGING_PREFIX)
            || (name != REMOVAL_RECOVERY_DIRECTORY
                && name != REMOVAL_STAGING_DIRECTORY
                && name.starts_with(REMOVAL_STAGING_PREFIX)
                && listed_staging_belongs_to_repository(common, &entry.path(), &name, false)?)
        {
            paths.insert(path_as_string(&entry.path(), PRUNE_OPERATION)?);
        }
    }
    for parent in checkout_parents {
        let staging_root = parent.join(REMOVAL_STAGING_DIRECTORY);
        let staging_root_is_directory = match std::fs::symlink_metadata(&staging_root) {
            Ok(metadata) if metadata.is_dir() => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Ok(_) => false,
            Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
        };
        for root in [parent.as_path(), staging_root.as_path()] {
            if root == staging_root.as_path() && !staging_root_is_directory {
                continue;
            }
            let Some(entries) = present(std::fs::read_dir(root))? else {
                continue;
            };
            for entry in entries {
                let entry = entry.map_err(prune_error)?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if (!name.starts_with(REMOVAL_STAGING_PREFIX)
                    && !name.starts_with(
                        crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX,
                    )
                    && !name
                        .starts_with(crate::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX))
                    || name == REMOVAL_STAGING_DIRECTORY
                {
                    continue;
                }
                if !listed_staging_belongs_to_repository(
                    common,
                    &entry.path(),
                    &name,
                    root == staging_root.as_path() || !unproved_listing_parents.contains(parent),
                )? {
                    continue;
                }
                paths.insert(path_as_string(&entry.path(), PRUNE_OPERATION)?);
            }
        }
    }
    let mut paths = paths.into_iter().collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

fn listed_staging_belongs_to_repository(
    common: &Path,
    path: &Path,
    name: &str,
    require_proof: bool,
) -> Result<bool, Error> {
    let entry_metadata = std::fs::symlink_metadata(path).map_err(prune_error)?;
    if entry_metadata.is_dir() {
        let identity = path.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
        if present(std::fs::symlink_metadata(&identity))?.is_some() {
            return staging_repository_identity_matches(&identity, common);
        }
    }
    let recovery = common.join(REMOVAL_RECOVERY_DIRECTORY);
    let entries = match std::fs::read_dir(recovery) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    };
    if let Some(entries) = entries {
        for entry in entries {
            let entry = entry.map_err(prune_error)?;
            let marker = entry.path();
            match read_removal_record(&marker) {
                RemovalRecordRead::Checkout(record)
                    if removal_record_matches(common, &marker, &record) =>
                {
                    if record.staging == path
                        || record.quarantine.as_ref().is_some_and(|quarantine| {
                            quarantine.path == path
                                || quarantine
                                    .holder
                                    .as_ref()
                                    .is_some_and(|holder| holder.path == path)
                        })
                    {
                        return Ok(true);
                    }
                }
                RemovalRecordRead::Provenance(record)
                    if provenance_paths_match(common, &marker, &record)?
                        && (record.staging_directory == path
                            || record.quarantine.as_ref().is_some_and(|quarantine| {
                                quarantine.path == path
                                    || quarantine
                                        .holder
                                        .as_ref()
                                        .is_some_and(|holder| holder.path == path)
                            })) =>
                {
                    return Ok(true);
                }
                _ => {}
            }
        }
    }
    if require_proof || !name.starts_with(REMOVAL_STAGING_PREFIX) {
        return Ok(false);
    }
    Ok(present(std::fs::symlink_metadata(path.join(REMOVAL_PROVENANCE_FILE)))?.is_none())
}

fn staging_repository_identity_matches(path: &Path, common: &Path) -> Result<bool, Error> {
    let Some(metadata) = present(std::fs::symlink_metadata(path))? else {
        return Ok(false);
    };
    let expected = common.as_os_str().as_encoded_bytes();
    if !metadata.is_file() || metadata.len() != expected.len() as u64 {
        return Ok(false);
    }
    let file = std::fs::File::open(path).map_err(prune_error)?;
    let opened = file.metadata().map_err(prune_error)?;
    if !opened.is_file() || opened.len() != metadata.len() {
        return Ok(false);
    }
    #[cfg(unix)]
    if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    file.take(expected.len() as u64 + 1).read_to_end(&mut bytes).map_err(prune_error)?;
    Ok(bytes == expected)
}

pub type WorktreeStatusReader =
    dyn Fn(&str, &dyn Fn() -> Result<(), Error>) -> Result<RepositoryStatus, Error> + Sync;

pub fn get_worktree_states_with_hook(
    repo_path: &str,
    paths: &[String],
    before_status: impl Fn(&Path) -> Result<(), Error>,
    read_status: &WorktreeStatusReader,
    checkpoint: &(dyn Fn() -> Result<(), Error> + Sync),
) -> Result<Vec<WorktreeStateRead>, Error> {
    validate_worktree_state_paths(paths)?;
    let repo = open_repository(repo_path)?;
    let current = repo
        .workdir()
        .map(|path| {
            canonicalize_path(path, STATE_OPERATION)
                .and_then(|path| path_as_string(&path, STATE_OPERATION))
        })
        .transpose()?;
    let records: HashMap<String, Worktree> = collect_worktree_records(&repo, false)?
        .into_iter()
        .map(|record| (record.path.clone(), record))
        .collect();
    let records = &records;
    let current = current.as_deref();
    let binding = crate::repository::capture_repository_binding();
    let mut states = Vec::with_capacity(paths.len());
    for batch in paths.chunks(WORKTREE_STATE_PARALLELISM) {
        let prepared = batch
            .iter()
            .map(|path| {
                let prepared = prepare_state_read(path, records, current)?;
                if let PreparedStateRead::Pending(resolved) = &prepared {
                    before_status(Path::new(resolved))?;
                }
                Ok(prepared)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let joined = thread::scope(|scope| {
            prepared
                .iter()
                .filter_map(|item| match item {
                    PreparedStateRead::Pending(resolved) => Some(resolved),
                    PreparedStateRead::Settled(_) => None,
                })
                .map(|resolved| {
                    let binding = binding.clone();
                    scope.spawn(move || {
                        crate::repository::enter_repository_binding(binding);
                        let read = read_worktree_state(
                            records,
                            current,
                            resolved,
                            read_status,
                            checkpoint,
                        );
                        (read, crate::repository::take_read_open_time())
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|handle| handle.join())
                .collect::<Vec<_>>()
        });
        let mut reads = Vec::with_capacity(joined.len());
        for outcome in joined {
            let (read, open_time) =
                outcome.map_err(|_| worktree_err(STATE_OPERATION, WORKTREE_STATE_THREAD_FAILED))?;
            crate::repository::add_read_open_time(open_time);
            reads.push(read);
        }
        let mut reads = reads.into_iter();
        for item in prepared {
            states.push(match item {
                PreparedStateRead::Settled(state) => *state,
                PreparedStateRead::Pending(_) => reads
                    .next()
                    .ok_or_else(|| worktree_err(STATE_OPERATION, WORKTREE_STATE_THREAD_FAILED))??,
            });
        }
    }
    Ok(states)
}

fn prepare_state_read(
    path: &str,
    records: &HashMap<String, Worktree>,
    current: Option<&str>,
) -> Result<PreparedStateRead, Error> {
    let resolved = match current {
        Some(root) => resolve_state_read_path(Path::new(root), path),
        None => PathBuf::from(path),
    };
    let mut resolved = path_as_string(&resolved, STATE_OPERATION)?;
    if records
        .get(&resolved)
        .is_some_and(|record| !record.prunable && record.unavailable_reason.is_none())
    {
        match Path::new(&resolved).canonicalize() {
            Ok(canonical) => resolved = path_as_string(&canonical, STATE_OPERATION)?,
            Err(error) => {
                return Ok(PreparedStateRead::Settled(Box::new(WorktreeStateRead {
                    path: resolved.clone(),
                    state: None,
                    error: Some(worktree_err(STATE_OPERATION, &error.to_string()).to_string()),
                    unavailable_reason: Some(worktree_unavailable_reason(Path::new(&resolved))),
                })));
            }
        }
    }
    Ok(PreparedStateRead::Pending(resolved))
}

enum PreparedStateRead {
    Settled(Box<WorktreeStateRead>),
    Pending(String),
}

fn read_worktree_state(
    records: &HashMap<String, Worktree>,
    current: Option<&str>,
    resolved: &String,
    read_status: &WorktreeStatusReader,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<WorktreeStateRead, Error> {
    let result = match records.get(resolved) {
        Some(record) => {
            let status = if record.prunable || record.unavailable_reason.is_some() {
                Ok(unavailable_status())
            } else {
                directory_missing(Path::new(&resolved), STATE_OPERATION).and_then(|missing| {
                    if missing {
                        Err(Error::RepositoryPathUnavailable { path: PathBuf::from(&resolved) })
                    } else {
                        with_admitted_worktree(Path::new(&resolved), STATE_OPERATION, || {
                            read_status(resolved, checkpoint)
                        })
                    }
                })
            };
            status.map(|status| WorktreeState {
                cleanup_recovery: Vec::new(),
                worktree: Worktree {
                    is_current: current == Some(resolved.as_str()),
                    ..record.clone()
                },
                status,
            })
        }
        None => Err(invalid_worktree(STATE_OPERATION, NO_MATCHING_WORKTREE)),
    };
    match result {
        Ok(state) => Ok(WorktreeStateRead {
            path: resolved.clone(),
            state: Some(state),
            error: None,
            unavailable_reason: None,
        }),
        Err(error @ (Error::RepositoryMetadataChanged { .. } | Error::JobCancelled { .. })) => {
            Err(error)
        }
        Err(error) => Ok(WorktreeStateRead {
            path: resolved.clone(),
            state: None,
            error: Some(error.to_string()),
            unavailable_reason: (error.is_repository_unavailable()
                || matches!(
                    error,
                    Error::RepositoryPathUnavailable { .. }
                        | Error::PreviewSourceUnavailable { .. }
                        | Error::Repo { .. }
                        | Error::Validation { .. }
                        | Error::Git { .. }
                ))
            .then(|| worktree_unavailable_reason(Path::new(&resolved))),
        }),
    }
}

fn resolve_state_read_path(root: &Path, input: &str) -> PathBuf {
    let path = Path::new(input);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let mut resolved = root.to_path_buf();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(segment) => resolved.push(segment),
            Component::RootDir | Component::Prefix(_) => return path.to_path_buf(),
        }
    }
    resolved
}

pub fn validate_worktree_state_paths(paths: &[String]) -> Result<(), Error> {
    if paths.len() > MAX_WORKTREE_STATE_PATHS {
        return Err(Error::Validation {
            reason: format!(
                "worktree state requests accept at most {MAX_WORKTREE_STATE_PATHS} paths"
            ),
        });
    }
    let unique_paths: HashSet<&String> = paths.iter().collect();
    if unique_paths.len() != paths.len() {
        return Err(Error::Validation {
            reason: "worktree state requests must not contain duplicate paths".to_owned(),
        });
    }
    Ok(())
}

fn unavailable_record_at<'a>(records: &'a [Worktree], path: &str) -> Option<&'a Worktree> {
    records.iter().find(|record| record.path == path && record.unavailable_reason.is_some())
}

pub fn get_worktree_state(repo_path: &str, worktree_path: &str) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let records = worktree_records(&repo)?;
    if let Some(record) = unavailable_record_at(&records, worktree_path) {
        return Ok(WorktreeState {
            cleanup_recovery: Vec::new(),
            worktree: record.clone(),
            status: unavailable_status(),
        });
    }
    let target_path = resolve_worktree_path(&repo, worktree_path, STATE_OPERATION)?;

    if let Some(current_path) = repo.workdir()
        && paths_match(current_path, &target_path)?
    {
        return repository_worktree_state(&repo, true);
    }

    if repo.is_worktree() {
        let main = main_repository(&repo)?;
        if paths_match(&repository_workdir(&main)?, &target_path)? {
            return repository_worktree_state(&main, false);
        }
    }

    let worktree = find_worktree_at_path(&repo, &target_path)?;
    worktree_state(&repo, &worktree)
}

fn find_or_create_branch<'repo>(
    repo: &'repo Repository,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(git2::Branch<'repo>, bool), Error> {
    match repo.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => Ok((branch, false)),
        Err(err) if err.code() == ErrorCode::NotFound => {
            let head = repo.head().map_err(|err| git_err(BRANCH_OPERATION, err))?;
            let commit = head.peel_to_commit().map_err(|err| git_err(BRANCH_OPERATION, err))?;
            crate::ref_transaction::create_branch(repo, branch_name, commit.id(), environment)
                .map(|branch| (branch, true))
        }
        Err(err) => Err(git_err(BRANCH_OPERATION, err)),
    }
}

fn create_branch_at_start(
    repo: &Repository,
    repo_path: &str,
    branch_name: &str,
    start_point: &str,
    force: bool,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    if force {
        require_worktree_branch_available(repo, branch_name)?;
    }
    let created = match repo.find_branch(branch_name, BranchType::Local) {
        Ok(_) => false,
        Err(error) if error.code() == ErrorCode::NotFound => true,
        Err(error) => return Err(git_err(ADD_OPERATION, error)),
    };
    // NGG-590: creates the branch directly, unlike checkout::create_branch, so
    create_branch_at_revision(repo_path, repo, branch_name, start_point, force, environment)?;
    Ok(created)
}

// NGG-590: `worktree add` always targets a brand-new path, so any worktree
fn require_worktree_branch_available(repo: &Repository, branch_name: &str) -> Result<(), Error> {
    for worktree in worktree_records(repo)? {
        if worktree.branch_name.as_deref() == Some(branch_name) {
            return Err(Error::WorktreeBranchCheckedOut {
                branch_name: branch_name.to_string(),
                worktree_path: worktree.path,
            });
        }
    }
    Ok(())
}

fn ensure_worktree_name_available(repo: &Repository, name: &str) -> Result<(), Error> {
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    match std::fs::symlink_metadata(&admin) {
        Ok(_) => return Err(invalid_worktree(ADD_OPERATION, EXISTING_WORKTREE_NAME)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(worktree_err(ADD_OPERATION, &error.to_string())),
    }
    match repo.find_worktree(name) {
        Ok(_) => Err(invalid_worktree(ADD_OPERATION, EXISTING_WORKTREE_NAME)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(ADD_OPERATION, err)),
    }
}

fn find_worktree_at_path(repo: &Repository, target_path: &Path) -> Result<GitWorktree, Error> {
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    for name in names.iter() {
        let name = worktree_name(name)?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        if worktree.path() == target_path {
            return Ok(worktree);
        }
        if linked_worktree_access_denied(repo, &worktree)? {
            continue;
        }
        if paths_match(worktree.path(), target_path)? {
            return Ok(worktree);
        }
    }

    Err(invalid_worktree(FIND_OPERATION, NO_MATCHING_WORKTREE))
}

pub(crate) fn worktree_state(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<WorktreeState, Error> {
    worktree_state_with(repo, worktree, get_repository_status)
}

fn removal_state(
    repo: &Repository,
    worktree: &GitWorktree,
    scanned: &mut bool,
) -> Result<WorktreeState, Error> {
    worktree_state_with(repo, worktree, |path| {
        *scanned = true;
        crate::status::get_worktree_status(path)
    })
}

fn worktree_state_with(
    repo: &Repository,
    worktree: &GitWorktree,
    read_status: impl FnOnce(&str) -> Result<RepositoryStatus, Error>,
) -> Result<WorktreeState, Error> {
    let worktree_path = worktree.path();
    let mut record = worktree_record(repo, worktree)?;
    record.is_current = match repo.workdir() {
        Some(current_path) if record.unavailable_reason.is_none() => {
            paths_match(worktree_path, current_path)?
        }
        _ => false,
    };
    // NGG-293: a pruned/moved worktree directory yields a typed empty
    if record.prunable
        || record.unavailable_reason.is_some()
        || directory_missing(worktree_path, STATE_OPERATION)?
    {
        return Ok(unavailable_state(record));
    }
    let path = record.path.clone();
    let status = with_admitted_worktree(Path::new(&path), STATE_OPERATION, || read_status(&path))?;

    Ok(WorktreeState { cleanup_recovery: Vec::new(), worktree: record, status })
}

fn unavailable_state(worktree: Worktree) -> WorktreeState {
    WorktreeState { cleanup_recovery: Vec::new(), worktree, status: unavailable_status() }
}

fn unavailable_status() -> shared_types::RepositoryStatus {
    shared_types::RepositoryStatus {
        head: None,
        head_sha: None,
        detached: false,
        merge_state: None,
        entries: Vec::new(),
    }
}

fn registration_prunable(worktree: &GitWorktree) -> Result<bool, Error> {
    if worktree.is_prunable(None).map_err(|err| git_err(PRUNE_OPERATION, err))? {
        return Ok(true);
    }
    if !directory_missing(worktree.path(), PRUNE_OPERATION)? {
        return Ok(false);
    }
    let status = worktree.is_locked().map_err(|err| git_err(PRUNE_OPERATION, err))?;
    Ok(matches!(status, WorktreeLockStatus::Unlocked))
}

fn worktree_record(repo: &Repository, worktree: &GitWorktree) -> Result<Worktree, Error> {
    let (locked, lock_reason, lock_unavailable) = match worktree.is_locked() {
        Ok(WorktreeLockStatus::Unlocked) => (false, None, false),
        Ok(WorktreeLockStatus::Locked(reason)) => (true, reason, false),
        Err(error) => {
            eprintln!("worktree lock state unavailable: {}: {error}", worktree.path().display());
            (false, None, true)
        }
    };
    if linked_worktree_access_denied(repo, worktree)? {
        let name = worktree
            .name()
            .map_err(|err| git_err(STATE_OPERATION, err))?
            .ok_or_else(|| invalid_worktree(STATE_OPERATION, MISSING_WORKTREE_NAME))?;
        let (branch_name, head_oid) = if admin_worktree_access_denied(repo, name)? {
            (None, None)
        } else {
            match admin_head_details(repo, worktree) {
                Ok(details) => details,
                Err(error @ (Error::Worktree { .. } | Error::Git { .. })) => {
                    eprintln!(
                        "worktree metadata unavailable: {}: {error}",
                        worktree.path().display()
                    );
                    (None, None)
                }
                Err(error) => return Err(error),
            }
        };
        return Ok(Worktree {
            path: path_as_string(worktree.path(), STATE_OPERATION)?,
            branch_name,
            head_oid,
            locked,
            lock_reason,
            prunable: false,
            is_current: false,
            unavailable_reason: Some(WorktreeUnavailableReason::PermissionDenied),
        });
    }
    let (prunable, metadata_unavailable) = match worktree.is_prunable(None) {
        Ok(prunable) => (prunable, false),
        Err(error) => {
            eprintln!("worktree prune state unavailable: {}: {error}", worktree.path().display());
            (false, true)
        }
    };
    // see NGG-501
    let missing = directory_missing(worktree.path(), STATE_OPERATION)?;
    let ((branch_name, head_oid), head_unavailable) = match admin_head_details(repo, worktree) {
        Ok(details) => (details, false),
        Err(error @ (Error::Worktree { .. } | Error::Git { .. })) => {
            eprintln!("worktree metadata unavailable: {}: {error}", worktree.path().display());
            ((None, None), true)
        }
        Err(error) => return Err(error),
    };
    let canonical = if prunable || missing {
        worktree.path().to_path_buf()
    } else {
        canonicalize_path(worktree.path(), STATE_OPERATION)?
    };
    let prunable = prunable || (missing && !locked);
    let unavailable_reason = if missing {
        Some(WorktreeUnavailableReason::Missing)
    } else if lock_unavailable
        || metadata_unavailable
        || head_unavailable
        || prunable
        || gitlink_target_missing(worktree.path())?
    {
        Some(worktree_unavailable_reason(worktree.path()))
    } else {
        None
    };
    Ok(Worktree {
        path: path_as_string(&canonical, STATE_OPERATION)?,
        branch_name,
        head_oid,
        locked,
        lock_reason,
        prunable,
        is_current: false,
        unavailable_reason,
    })
}

fn worktree_unavailable_reason(path: &Path) -> WorktreeUnavailableReason {
    crate::repository_unavailable_reason(path).into()
}

fn repository_worktree_state(repo: &Repository, is_current: bool) -> Result<WorktreeState, Error> {
    let path = path_as_string(
        &canonicalize_path(&repository_workdir(repo)?, STATE_OPERATION)?,
        STATE_OPERATION,
    )?;
    let status =
        with_admitted_worktree(Path::new(&path), STATE_OPERATION, || get_repository_status(&path))?;

    Ok(WorktreeState {
        cleanup_recovery: Vec::new(),
        worktree: repository_worktree_record(repo, is_current)?,
        status,
    })
}

fn repository_worktree_record(repo: &Repository, is_current: bool) -> Result<Worktree, Error> {
    let (branch_name, head_oid) = head_details(repo)?;

    Ok(Worktree {
        path: path_as_string(
            &canonicalize_path(&repository_workdir(repo)?, STATE_OPERATION)?,
            STATE_OPERATION,
        )?,
        branch_name,
        head_oid,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current,
        unavailable_reason: None,
    })
}

fn gitlink_target_missing(worktree: &Path) -> Result<bool, Error> {
    let Ok(link) = std::fs::read_to_string(worktree.join(GITLINK_FILE)) else {
        return Ok(true);
    };
    let Some(target) = link.trim().strip_prefix(GITDIR_PREFIX) else {
        return Ok(true);
    };
    directory_missing(&worktree.join(target.trim()), STATE_OPERATION)
}

pub(crate) fn linked_worktree_access_denied(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<bool, Error> {
    let name = worktree
        .name()
        .map_err(|err| git_err(STATE_OPERATION, err))?
        .ok_or_else(|| invalid_worktree(STATE_OPERATION, MISSING_WORKTREE_NAME))?;
    if admin_worktree_access_denied(repo, name)? {
        return Ok(true);
    }
    file_access_denied(&worktree.path().join(GITLINK_FILE))
}

pub(crate) fn admin_worktree_access_denied(repo: &Repository, name: &str) -> Result<bool, Error> {
    let directory = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    match std::fs::read_dir(&directory) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(worktree_err(STATE_OPERATION, &err.to_string())),
    }
    let paths =
        [directory.join(COMMONDIR_FILE), directory.join(GITDIR_FILE), directory.join(HEAD_FILE)];
    for path in paths {
        if file_access_denied(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn file_access_denied(path: &Path) -> Result<bool, Error> {
    match std::fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(invalid_worktree(STATE_OPERATION, INVALID_WORKTREE_METADATA_FILE));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(worktree_err(STATE_OPERATION, &err.to_string())),
    }
    match std::fs::File::open(path) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Ok(true),
        Err(err) => Err(worktree_err(STATE_OPERATION, &err.to_string())),
    }
}

// NGG-398: a prunable worktree cannot be opened, so its branch comes from the
fn admin_head_details(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<(Option<String>, Option<String>), Error> {
    let name = worktree
        .name()
        .map_err(|err| git_err(STATE_OPERATION, err))?
        .ok_or_else(|| invalid_worktree(STATE_OPERATION, MISSING_WORKTREE_NAME))?;
    let head_path = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name).join(HEAD_FILE);
    let head = match std::fs::read_to_string(&head_path) {
        Ok(head) => head,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(err) => return Err(worktree_err(STATE_OPERATION, &err.to_string())),
    };
    let head = head.trim();
    let Some(reference) = head.strip_prefix(SYMBOLIC_REF_PREFIX) else {
        return match crate::validation::parse_repository_oid(repo, head) {
            Ok(oid) => Ok((None, Some(oid.to_string()))),
            Err(_) => Err(invalid_worktree(STATE_OPERATION, MALFORMED_WORKTREE_HEAD)),
        };
    };
    let branch_name = match reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(short) => short.to_string(),
        None => reference.to_string(),
    };
    let head_oid = match repo.refname_to_id(reference) {
        Ok(oid) => Some(oid.to_string()),
        Err(err) if err.code() == ErrorCode::NotFound => None,
        Err(err) => return Err(git_err(STATE_OPERATION, err)),
    };
    Ok((Some(branch_name), head_oid))
}

fn head_details(repo: &Repository) -> Result<(Option<String>, Option<String>), Error> {
    match repo.head() {
        Ok(head) => {
            let detached = repo.head_detached().map_err(|err| git_err(STATE_OPERATION, err))?;
            let head_oid = head.target().map(|oid| oid.to_string());
            let branch_name = if detached {
                None
            } else {
                Some(head.shorthand().map_err(|err| git_err(STATE_OPERATION, err))?.to_string())
            };
            Ok((branch_name, head_oid))
        }
        Err(err) if err.code() == ErrorCode::UnbornBranch || err.code() == ErrorCode::NotFound => {
            Ok((None, None))
        }
        Err(err) => Err(git_err(STATE_OPERATION, err)),
    }
}

fn worktree_name(name: Result<&str, git2::Error>) -> Result<&str, Error> {
    name.map_err(|err| git_err(LIST_OPERATION, err))
}

fn add_rollback_result(failures: Vec<String>) -> Result<(), Error> {
    if failures.is_empty() {
        Ok(())
    } else {
        Err(worktree_err(ADD_OPERATION, &failures.join(BLOCKER_SEPARATOR)))
    }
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
        // NGG-293: a deleted registered worktree resolves by its record path.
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

fn resolve_add_worktree_path(
    repo: &Repository,
    input: &str,
    placement: AddPlacement,
) -> Result<PathBuf, Error> {
    let target = match placement {
        AddPlacement::Public(WorktreePlacement::ContainedInRepository) => {
            let target = validated_repo_path(repo, input)
                .map_err(|err| invalid_worktree(ADD_OPERATION, &err.to_string()))?;
            canonicalize_missing_target(&target, ADD_OPERATION)?
        }
        AddPlacement::Public(WorktreePlacement::UserChosenPath) => {
            resolve_user_chosen_path(repo, input, ADD_OPERATION)?
        }
        AddPlacement::Public(WorktreePlacement::OutsideRepository) => {
            resolve_outside_repository_path(repo, input, ADD_OPERATION)?
        }
        AddPlacement::Agent(run_id) => {
            let expected = agent_checkout_path(repo, run_id)?;
            if Path::new(input) != expected {
                return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA));
            }
            let target = canonicalize_missing_target(&expected, ADD_OPERATION)?;
            if target != expected {
                return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA));
            }
            target
        }
    };
    match placement {
        AddPlacement::Agent(_) => reject_registered_agent_target(repo, &target)?,
        AddPlacement::Public(public) => reject_conflicting_worktree_path(
            &worktree_records(repo)?,
            &target,
            matches!(public, WorktreePlacement::OutsideRepository),
        )?,
    }
    let gitdir = if repo.is_worktree() {
        let main = main_repository(repo)?;
        canonicalize_path(main.path(), ADD_OPERATION)?
    } else {
        canonicalize_path(repo.path(), ADD_OPERATION)?
    };
    let root = canonicalize_path(&repository_workdir(repo)?, ADD_OPERATION)?;
    if (target.starts_with(&gitdir) && !matches!(placement, AddPlacement::Agent(_)))
        || target == root
    {
        return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA));
    }
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_NOT_EMPTY_DIRECTORY))
        }
        Ok(_) => {
            let mut entries = std::fs::read_dir(&target).map_err(add_error)?;
            if entries.next().is_some() {
                return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_NOT_EMPTY_DIRECTORY));
            }
            Ok(target)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(worktree_err(ADD_OPERATION, &error.to_string())),
    }
}

fn resolve_user_chosen_path(
    repo: &Repository,
    input: &str,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    let input_path = checked_input_path(input, operation)?;
    let root = canonicalize_path(&repository_workdir(repo)?, operation)?;
    let candidate =
        if input_path.is_absolute() { input_path.to_path_buf() } else { root.join(input_path) };
    canonicalize_missing_target(&candidate, operation)
}

fn resolve_outside_repository_path(
    repo: &Repository,
    input: &str,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    let input_path = checked_input_path(input, operation)?;
    if input_path.components().any(|component| component == Component::ParentDir) {
        return Err(invalid_worktree(operation, WORKTREE_PATH_TRAVERSAL));
    }
    let root = if repo.is_worktree() {
        let main = main_repository(repo)?;
        canonicalize_path(&repository_workdir(&main)?, operation)?
    } else {
        canonicalize_path(&repository_workdir(repo)?, operation)?
    };
    let candidate = if input_path.is_absolute() {
        input_path.to_path_buf()
    } else {
        root.parent()
            .ok_or_else(|| invalid_worktree(operation, WORKTREE_PATH_HAS_NO_PARENT))?
            .join(input_path)
    };
    let target = canonicalize_missing_target(&candidate, operation)?;
    if target.starts_with(&root) {
        return Err(invalid_worktree(operation, WORKTREE_PATH_INSIDE_REPOSITORY));
    }
    Ok(target)
}

fn reject_registered_agent_target(repo: &Repository, target: &Path) -> Result<(), Error> {
    let expected_link = target.join(GITLINK_FILE);
    let Some(entries) = present(std::fs::read_dir(repo.commondir().join(WORKTREE_ADMIN_DIR)))?
    else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry.map_err(|err| worktree_err(ADD_OPERATION, &err.to_string()))?;
        if registered_gitlink(&entry.path())?.as_deref() != Some(expected_link.as_path()) {
            continue;
        }
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| worktree_err(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA))?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        let record = worktree_record(repo, &worktree)?;
        return reject_conflicting_worktree_path(&[record], target, false);
    }
    Ok(())
}

fn registered_gitlink(admin: &Path) -> Result<Option<PathBuf>, Error> {
    let Some(bytes) = read_link_bytes(&admin.join(GITDIR_FILE), ADD_OPERATION)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_WORKTREE_LINK_BYTES {
        return Ok(None);
    }
    let link = Path::new(std::ffi::OsStr::from_bytes(bytes.trim_ascii_end()));
    let mut resolved = PathBuf::new();
    for component in canonicalize_path(admin, ADD_OPERATION)?.join(link).components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            other => resolved.push(other),
        }
    }
    Ok(Some(resolved))
}

fn reject_conflicting_worktree_path(
    records: &[Worktree],
    target: &Path,
    reject_nested: bool,
) -> Result<(), Error> {
    for record in records {
        let recorded = Path::new(&record.path);
        let registered = match record.unavailable_reason {
            Some(
                WorktreeUnavailableReason::Missing | WorktreeUnavailableReason::InvalidRepository,
            ) => canonicalize_missing_target_or_absent(recorded, ADD_OPERATION)?,
            Some(WorktreeUnavailableReason::PermissionDenied) | None => {
                Some(recorded.to_path_buf())
            }
        };
        if registered.as_deref() == Some(target) {
            return Err(Error::WorktreePathRegistered {
                operation: ADD_OPERATION,
                state: match record.unavailable_reason {
                    Some(WorktreeUnavailableReason::Missing) => WorktreePathState::Missing,
                    _ => WorktreePathState::Occupied,
                },
                worktree_path: record.path.clone(),
                branch_name: record.branch_name.clone(),
                head_oid: record.head_oid.clone(),
            });
        }
        if reject_nested && target.starts_with(recorded) {
            return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_INSIDE_LINKED_WORKTREE));
        }
    }
    Ok(())
}

fn canonicalize_missing_target(
    candidate: &Path,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    canonicalize_missing_target_or_absent(candidate, operation)?
        .ok_or_else(|| worktree_err(operation, WORKTREE_PATH_ANCESTOR_MISSING))
}

fn canonicalize_missing_target_or_absent(
    candidate: &Path,
    operation: &'static str,
) -> Result<Option<PathBuf>, Error> {
    let mut missing = Vec::new();
    let mut ancestor = candidate;
    loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = ancestor.file_name().ok_or_else(|| {
                    invalid_worktree(operation, WORKTREE_PATH_MUST_NAME_DIRECTORY)
                })?;
                missing.push(name.to_os_string());
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| invalid_worktree(operation, WORKTREE_PATH_HAS_NO_PARENT))?;
            }
            Err(error) => return Err(worktree_err(operation, &error.to_string())),
        }
    }
    let Some(mut resolved) = canonicalize_or_missing(ancestor, operation)? else {
        return Ok(None);
    };
    for name in missing.iter().rev() {
        resolved.push(name);
    }
    Ok(Some(resolved))
}

fn main_repository(repo: &Repository) -> Result<Repository, Error> {
    let git_dir = canonicalize_path(repo.path(), LIST_OPERATION)?;
    let commondir_path = git_dir.join(COMMONDIR_FILE);
    let commondir = std::fs::read_to_string(&commondir_path).map_err(list_error)?;
    let commondir = Path::new(commondir.trim_end_matches(['\r', '\n']));
    if commondir.as_os_str().is_empty() {
        return Err(invalid_worktree(LIST_OPERATION, INVALID_WORKTREE_COMMON_DIRECTORY));
    }

    let common_dir = if commondir.is_absolute() {
        canonicalize_path(commondir, LIST_OPERATION)?
    } else {
        canonicalize_path(&git_dir.join(commondir), LIST_OPERATION)?
    };
    if !git_dir.starts_with(&common_dir) {
        return Err(invalid_worktree(LIST_OPERATION, INVALID_WORKTREE_COMMON_DIRECTORY_LOCATION));
    }

    crate::repository::open_repository_directory(&common_dir, LIST_OPERATION)
}

fn push_repository_worktree_record(
    records: &mut Vec<Worktree>,
    repo: &Repository,
    is_current: bool,
) -> Result<(), Error> {
    let record = repository_worktree_record(repo, is_current)?;
    if !records.iter().any(|listed| listed.path == record.path) {
        records.push(record);
    }
    Ok(())
}

fn repository_workdir(repo: &Repository) -> Result<PathBuf, Error> {
    repo.workdir()
        .map(Path::to_path_buf)
        .ok_or_else(|| worktree_err(CURRENT_WORKTREE_OPERATION, BARE_REPOSITORY_WORKTREE))
}

fn canonicalize_path(path: &Path, operation: &'static str) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|err| worktree_err(operation, &err.to_string()))
}

// NGG-293: a worktree directory that no longer exists cannot canonicalize;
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

fn inspect_worktree_removal(
    repo: &Repository,
    request: &WorktreeRemoveWithBranchRequest,
    operation: &'static str,
    force: u8,
) -> Result<(WorktreeState, Vec<ConsequenceBlocker>, Oid), Error> {
    validate_deletable_branch_name(&request.branch_name, operation)?;
    let target_path = resolve_worktree_path(repo, &request.worktree_path, operation)?;
    if is_main_worktree_path(repo, &target_path)? {
        return Err(Error::BranchMutationRefused {
            branch_name: request.branch_name.clone(),
            detail: MAIN_WORKTREE_NOT_REMOVABLE.to_string(),
        });
    }
    let worktree =
        require_linked_worktree(repo, &target_path, operation, MAIN_WORKTREE_NOT_REMOVABLE)?;
    let mut scanned = false;
    let state = removal_state(repo, &worktree, &mut scanned)?;
    let branch = require_local_branch(repo, &request.branch_name, operation)?;
    let tip = branch.get().peel_to_commit().map_err(|err| git_err(operation, err))?.id();
    let entries = scanned.then_some(state.status.entries.as_slice());
    let blockers =
        worktree_removal_blockers(repo, &state, entries, &branch, &request.branch_name, force)?;

    Ok((state, blockers, tip))
}

fn worktree_removal_blockers(
    repo: &Repository,
    state: &WorktreeState,
    scanned: Option<&[StatusEntry]>,
    branch: &Branch<'_>,
    branch_name: &str,
    force: u8,
) -> Result<Vec<ConsequenceBlocker>, Error> {
    let mut blockers = Vec::new();

    if state.worktree.is_current {
        blockers.push(ConsequenceBlocker::WorktreeIsCurrent);
    }
    if state.worktree.locked && force < FORCE_OVERRIDE_LOCKED {
        blockers.push(ConsequenceBlocker::WorktreeLocked);
    }
    if force < FORCE_OVERRIDE_DIRTY {
        let linked =
            open_admitted_linked_worktree(Path::new(&state.worktree.path), STATE_OPERATION)?;
        let (nested, modified, untracked) =
            worktree_removal_status(&linked, Path::new(&state.worktree.path), scanned)?;
        if let Some(block) = nested {
            blockers.push(ConsequenceBlocker::NestedRepository {
                path: block.path.display().to_string(),
                reason: block.reason,
            });
        } else if modified + untracked > 0 {
            blockers.push(ConsequenceBlocker::DirtyWorktree);
        }
    }
    for record in worktree_records(repo)? {
        if record.branch_name.as_deref() == Some(branch_name) && record.path != state.worktree.path
        {
            blockers
                .push(ConsequenceBlocker::BranchCheckedOutElsewhere { worktree_path: record.path });
        }
    }
    let (merged, checked_ref) =
        crate::checkout::branch_merge_status(repo, branch, BRANCH_OPERATION)?;
    if !merged {
        blockers.push(ConsequenceBlocker::BranchUnmerged {
            branch_name: branch_name.to_string(),
            checked_ref,
        });
    }

    Ok(blockers)
}

fn require_local_branch<'repo>(
    repo: &'repo Repository,
    branch_name: &str,
    operation: &'static str,
) -> Result<Branch<'repo>, Error> {
    match repo.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => Ok(branch),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(Error::GitRefNotFound { operation, git_ref: branch_name.to_string() })
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn require_linked_worktree(
    repo: &Repository,
    target_path: &Path,
    operation: &'static str,
    main_worktree_detail: &'static str,
) -> Result<GitWorktree, Error> {
    match find_worktree_at_path(repo, target_path) {
        Ok(worktree) => Ok(worktree),
        Err(err) => {
            if is_main_worktree_path(repo, target_path)? {
                return Err(invalid_worktree(operation, main_worktree_detail));
            }
            Err(err)
        }
    }
}

fn is_main_worktree_path(repo: &Repository, target_path: &Path) -> Result<bool, Error> {
    if repo.is_worktree() {
        let main = main_repository(repo)?;
        return match main.workdir() {
            Some(workdir) => paths_match(workdir, target_path),
            None => Ok(false),
        };
    }
    match repo.workdir() {
        Some(workdir) => paths_match(workdir, target_path),
        None => Ok(false),
    }
}

fn validated_lock_reason(
    worktree_path: &str,
    locked: bool,
    reason: Option<&str>,
) -> Result<Option<String>, Error> {
    match (locked, reason) {
        (false, Some(_)) => Err(lock_refused(worktree_path, UNLOCK_CARRIES_REASON)),
        (false, None) | (true, None) => Ok(None),
        (true, Some(reason)) => {
            let trimmed = reason.trim();
            if trimmed.is_empty() {
                return Err(lock_refused(worktree_path, EMPTY_LOCK_REASON));
            }
            if trimmed.chars().any(char::is_control) {
                return Err(lock_refused(worktree_path, CONTROL_LOCK_REASON));
            }
            if trimmed.chars().count() > MAX_LOCK_REASON_LENGTH {
                return Err(lock_refused(
                    worktree_path,
                    &format!("lock reason exceeds {MAX_LOCK_REASON_LENGTH} characters"),
                ));
            }
            Ok(Some(trimmed.to_string()))
        }
    }
}

fn validate_deletable_branch_name(name: &str, operation: &'static str) -> Result<(), Error> {
    if name.is_empty()
        || !local_branch_name_is_valid(name).map_err(|err| git_err(operation, err))?
    {
        return Err(invalid_worktree(operation, INVALID_BRANCH_NAME));
    }
    Ok(())
}

fn lock_refused(worktree_path: &str, detail: &str) -> Error {
    Error::WorktreeLockRefused {
        worktree_path: worktree_path.to_string(),
        detail: detail.to_string(),
    }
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

#[cfg(all(test, unix))]
#[path = "../tests/unit/worktrees.rs"]
mod tests;

#[cfg(unix)]
fn is_late_write(error: &std::io::Error) -> bool {
    matches!(
        error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()),
        Some(Error::MergeCleanupValidation {
            check: MergeCleanupCheck::WrittenAfterVerification,
            ..
        })
    )
}

#[cfg(unix)]
fn is_declined_removal_attempt(error: &std::io::Error) -> bool {
    !crate::merge_cleanup::is_staged_tree_depth_error(error)
        && !is_late_write(error)
        && matches!(
            error.kind(),
            std::io::ErrorKind::DirectoryNotEmpty
                | std::io::ErrorKind::InvalidData
                | std::io::ErrorKind::NotFound
        )
}
