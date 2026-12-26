use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "macos"))]
use git2::build::CheckoutBuilder;
use git2::{DiffOptions, ErrorCode, ObjectType, Oid, Repository, Status, StatusOptions};
use shared_errors::{Error, StackRejection};
use shared_types::{StackOperationId, StackRefreshedCheckout};

use crate::checkout::folded_names_replaced;
#[cfg(not(target_os = "macos"))]
use crate::checkout_filters::guarded_checkout;
use crate::checkout_filters::{refresh_stamps, require_working_filters};
use crate::discard::marked_changes;
use crate::external_filter::{comparing_edits, filtered_statuses};
use crate::git_environment::GitEnvironmentPolicy;
use crate::native_rebase::added_path_collision;
use crate::path_identity::encode;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{LinkedWorktreeWriteGuard, git_err};
use crate::stack_graph::rejected;
use crate::status::SparsePatterns;
use crate::tree_switch::{index_diff_paths, restore_sparse_flags, sparse_split};
use crate::validation::canonical_input_path;
use crate::worktrees::{directory_missing, list_worktrees};

pub const STACK_RESTACK_BACKUP_REF_PREFIX: &str = "refs/ngg/stack/";
pub const STACK_RESTACK_PICK_REF_PREFIX: &str = "refs/ngg/stack-pick/";
pub const STACK_RESTACK_BASE_REF_PREFIX: &str = "refs/ngg/stack-base/";
pub const STACK_RESTACK_SECONDARY_REF_PREFIX: &str = "refs/ngg/stack-secondary/";
pub const STACK_RESTACK_RESTORE_REF_PREFIX: &str = "refs/ngg/stack-restore/";
pub const STACK_RESTACK_REPAUSE_PICK_REF_PREFIX: &str = "refs/ngg/stack-repause-pick/";
pub const STACK_RESTACK_REPAUSE_BASE_REF_PREFIX: &str = "refs/ngg/stack-repause-base/";
pub const STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX: &str = "refs/ngg/stack-repause-secondary/";
pub const STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX: &str = "refs/ngg/stack-repause-picked/";
pub const STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX: &str = "refs/ngg/stack-repause-carry/";
pub const STACK_RESTACK_CARRY_REF_PREFIX: &str = "refs/ngg/stack-carry/";
pub const STACK_RESTACK_CANCELLED_REF_PREFIX: &str = "refs/ngg/stack-cancelled/";
pub const STACK_RESTACK_PROVISIONAL_REF_PREFIX: &str = "refs/ngg/stack-provisional/";
pub const STACK_OPERATION_ID_MAX_BYTES: usize = 64;

pub(super) const OPERATION: &str = "stack_restack_refs";
const REFLOG_MESSAGE: &str = "gitvane: stack restack";
const OPERATION_ID_INVALID: &str =
    "stack operation id must be 1-64 ASCII letters, digits, '-' or '_'";
const BACKUP_ALREADY_PRESENT: &str = "stack operation already holds a backup ref for this branch";
const REF_NAME_INVALID: &str = "derived stack restack ref name is invalid";
const RESTORE_REF_MALFORMED: &str = "stack restore ref name is not a scoped branch path";
const PROVISIONAL_REF_MALFORMED: &str = "stack provisional ref name is not a scoped branch path";
const RESTORE_REF_SYMBOLIC: &str = "stack restore ref does not resolve to a commit";
const CHECKOUT_WORKDIR_REQUIRED: &str = "checkout refresh requires a working repository";
const CHECKOUT_PATH_NON_UTF8: &str = "checkout path is not UTF-8";
const ABORT_RESIDUE_REF_PREFIXES: [&str; 13] = [
    STACK_RESTACK_BACKUP_REF_PREFIX,
    STACK_RESTACK_PICK_REF_PREFIX,
    STACK_RESTACK_BASE_REF_PREFIX,
    STACK_RESTACK_SECONDARY_REF_PREFIX,
    STACK_RESTACK_RESTORE_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICK_REF_PREFIX,
    STACK_RESTACK_REPAUSE_BASE_REF_PREFIX,
    STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
    STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
    STACK_RESTACK_CARRY_REF_PREFIX,
    STACK_RESTACK_CANCELLED_REF_PREFIX,
    STACK_RESTACK_PROVISIONAL_REF_PREFIX,
];

#[derive(Clone)]
pub(super) struct BranchMove {
    pub branch_name: String,
    pub expected: Oid,
    pub target: Oid,
}

pub(super) enum CheckoutPresence {
    Present,
    Prunable,
    Missing,
}

pub(super) struct CheckedOutBranch {
    pub branch_name: String,
    pub worktree_path: PathBuf,
    pub presence: CheckoutPresence,
}

pub(crate) fn validate_operation_id(operation_id: &StackOperationId) -> Result<(), Error> {
    let value = operation_id.as_str();
    let well_formed = !value.is_empty()
        && value.len() <= STACK_OPERATION_ID_MAX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !well_formed {
        return Err(Error::Validation { reason: OPERATION_ID_INVALID.to_string() });
    }
    Ok(())
}

pub(super) fn branch_ref(branch_name: &str) -> String {
    format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}")
}

pub(super) fn backup_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_BACKUP_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

fn provisional_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub(super) fn provisional_targets(
    repository: &Repository,
    operation_id: &StackOperationId,
) -> Result<BTreeMap<String, Oid>, Error> {
    let scope = format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{}/", operation_id.as_str());
    refs_under(repository, &scope)?
        .into_iter()
        .map(|(name, tip)| {
            let branch_name = name.strip_prefix(&scope).ok_or_else(|| Error::Validation {
                reason: PROVISIONAL_REF_MALFORMED.to_string(),
            })?;
            Ok((branch_name.to_string(), tip))
        })
        .collect()
}

pub(super) fn stage_provisional(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    moves: &[BranchMove],
) -> Result<(), Error> {
    let targets: Vec<_> = moves
        .iter()
        .map(|branch_move| {
            (provisional_ref(operation_id, &branch_move.branch_name), Some(branch_move.target))
        })
        .collect();
    transaction(repository, &targets)?.finish()
}

pub(super) fn delete_provisional(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
) -> Result<(), Error> {
    let scope = format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{}/", operation_id.as_str());
    let targets: Vec<_> =
        refs_under(repository, &scope)?.into_iter().map(|(name, _)| (name, None)).collect();
    transaction(repository, &targets)?.finish()
}

pub(super) fn pick_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_PICK_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub(super) fn base_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_BASE_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub(super) fn secondary_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_SECONDARY_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub(super) fn carry_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_CARRY_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub(super) fn cancelled_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_CANCELLED_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub(super) fn write_cancelled_pause(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    branch_name: &str,
    original: Oid,
) -> Result<(), Error> {
    create_ref(repository, cancelled_ref(operation_id, branch_name), original)
}

pub(super) fn ref_tip(repository: &Repository, ref_name: &str) -> Result<Option<Oid>, Error> {
    match repository.refname_to_id(ref_name) {
        Ok(oid) => Ok(Some(oid)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(OPERATION, err)),
    }
}

pub(super) fn branch_tip(repository: &Repository, branch_name: &str) -> Result<Oid, Error> {
    let ref_name = branch_ref(branch_name);
    ref_tip(repository, &ref_name)?
        .ok_or(Error::GitRefNotFound { operation: OPERATION, git_ref: ref_name })
}

pub(super) fn require_tip(
    repository: &Repository,
    branch_name: &str,
    expected: Oid,
) -> Result<(), Error> {
    let observed = branch_tip(repository, branch_name)?;
    if observed != expected {
        return Err(tip_mismatch(branch_name, expected, observed));
    }
    Ok(())
}

pub(super) fn tip_mismatch(branch_name: &str, expected: Oid, observed: Oid) -> Error {
    rejected(StackRejection::ExpectedTipMismatch {
        branch_name: branch_name.to_string(),
        expected_oid: expected.to_string(),
        observed_oid: observed.to_string(),
    })
}

pub(super) fn write_backups(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    backups: &[(String, Oid)],
) -> Result<(), Error> {
    let targets: Vec<_> =
        backups.iter().map(|(name, oid)| (backup_ref(operation_id, name), Some(*oid))).collect();
    let transaction = transaction(repository, &targets)?;
    for (name, _) in &targets {
        if ref_tip(repository, name)?.is_some() {
            return Err(Error::Validation { reason: BACKUP_ALREADY_PRESENT.to_string() });
        }
    }
    transaction.finish()
}

pub(super) fn delete_backups(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    branch_names: &[String],
) -> Result<(), Error> {
    let targets: Vec<_> =
        branch_names.iter().map(|name| (backup_ref(operation_id, name), None)).collect();
    transaction(repository, &targets)?.finish()
}

pub(super) fn delete_abort_refs(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
) -> Result<(), Error> {
    let mut targets = Vec::new();
    for prefix in ABORT_RESIDUE_REF_PREFIXES {
        let scope = format!("{prefix}{}/", operation_id.as_str());
        targets.extend(refs_under(repository, &scope)?.into_iter().map(|(name, _)| (name, None)));
    }
    transaction(repository, &targets)?.finish()
}

pub(super) fn abort_ref_residue_present(
    repository: &Repository,
    operation_id: &StackOperationId,
) -> Result<bool, Error> {
    for prefix in ABORT_RESIDUE_REF_PREFIXES {
        let scope = format!("{prefix}{}/", operation_id.as_str());
        if !refs_under(repository, &scope)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn move_branches(
    repository: &RestackRepository,
    moves: &[BranchMove],
) -> Result<(), Error> {
    let targets: Vec<_> = moves
        .iter()
        .map(|branch_move| (branch_ref(&branch_move.branch_name), Some(branch_move.target)))
        .collect();
    let transaction = transaction(repository, &targets)?;
    for branch_move in moves {
        crate::ref_transaction::refuse_branch_use(repository, &branch_move.branch_name, |_| true)?;
        require_tip(repository, &branch_move.branch_name, branch_move.expected)?;
    }
    transaction.finish()
}

pub(super) fn write_pause_site(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    branch_name: &str,
    site: &PauseRefs,
) -> Result<(), Error> {
    let mut targets = vec![
        (pick_ref(operation_id, branch_name), Some(site.picked)),
        (base_ref(operation_id, branch_name), Some(site.base)),
        (carry_ref(operation_id, branch_name), site.carry),
    ];
    if let Some(tip) = site.secondary_tip {
        targets.push((secondary_ref(operation_id, branch_name), Some(tip)));
    }
    transaction(repository, &targets)?.finish()
}

fn repause_ref(prefix: &str, operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{prefix}{}/{branch_name}", operation_id.as_str())
}

pub(super) struct PauseRefs {
    pub picked: Oid,
    pub base: Oid,
    pub secondary_tip: Option<Oid>,
    pub carry: Option<Oid>,
}

// The base ref is written last and alone, so its presence is the
// crash-atomic point at which a re-pause intent is armed.
pub(super) fn repause_intent(
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<Option<PauseRefs>, Error> {
    let Some(base) = ref_tip(
        repository,
        &repause_ref(STACK_RESTACK_REPAUSE_BASE_REF_PREFIX, operation_id, branch_name),
    )?
    else {
        return Ok(None);
    };
    let picked = ref_tip(
        repository,
        &repause_ref(STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, operation_id, branch_name),
    )?
    .ok_or_else(|| Error::Validation { reason: PAUSE_INTENT_INCOMPLETE.to_string() })?;
    let secondary_tip = ref_tip(
        repository,
        &repause_ref(STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX, operation_id, branch_name),
    )?;
    let carry = ref_tip(
        repository,
        &repause_ref(STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX, operation_id, branch_name),
    )?;
    Ok(Some(PauseRefs { picked, base, secondary_tip, carry }))
}

const PAUSE_INTENT_INCOMPLETE: &str = "re-pause intent has incomplete refs";

pub(super) fn write_repause_intent(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    branch_name: &str,
    intent: &PauseRefs,
) -> Result<(), Error> {
    delete_repause_intent(repository, operation_id, branch_name)?;
    let targets: Vec<_> = [
        (STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, Some(intent.picked)),
        (STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX, intent.secondary_tip),
        (STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX, intent.carry),
    ]
    .into_iter()
    .filter_map(|(prefix, tip)| {
        tip.map(|tip| (repause_ref(prefix, operation_id, branch_name), Some(tip)))
    })
    .collect();
    transaction(repository, &targets)?.finish()?;
    create_ref(
        repository,
        repause_ref(STACK_RESTACK_REPAUSE_BASE_REF_PREFIX, operation_id, branch_name),
        intent.base,
    )
}

pub(super) fn repause_picked(
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<bool, Error> {
    let marker = repause_ref(STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX, operation_id, branch_name);
    Ok(ref_tip(repository, &marker)?.is_some())
}

pub(super) fn mark_repause_picked(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    branch_name: &str,
    picked: Oid,
) -> Result<(), Error> {
    let marker = checked_ref_name(repause_ref(
        STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
        operation_id,
        branch_name,
    ))?;
    transaction(repository, &[(marker, Some(picked))])?.finish()
}

pub(super) fn delete_repause_intent(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<(), Error> {
    for prefix in [
        STACK_RESTACK_REPAUSE_BASE_REF_PREFIX,
        STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
        STACK_RESTACK_REPAUSE_PICK_REF_PREFIX,
        STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX,
        STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
    ] {
        delete_ref(repository, &repause_ref(prefix, operation_id, branch_name))?;
    }
    Ok(())
}

pub(super) fn delete_ref(repository: &RestackRepository, ref_name: &str) -> Result<(), Error> {
    match repository.find_reference(ref_name) {
        Ok(reference) => {
            crate::ref_transaction::delete_reference(repository, &reference, repository.environment)
        }
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(OPERATION, err)),
    }
}

pub(super) fn checked_out_branches(
    repo_path: &str,
    branch_names: &BTreeSet<&str>,
) -> Result<Vec<CheckedOutBranch>, Error> {
    let mut checkouts = Vec::new();
    for worktree in list_worktrees(repo_path)? {
        let Some(branch_name) = worktree.branch_name else {
            if worktree.unavailable_reason.is_some() {
                return Err(Error::RepositoryPathUnavailable {
                    path: PathBuf::from(worktree.path),
                });
            }
            continue;
        };
        if !branch_names.contains(branch_name.as_str()) {
            continue;
        }
        let worktree_path = PathBuf::from(worktree.path);
        let missing = directory_missing(&worktree_path, OPERATION)?;
        if !missing && worktree.unavailable_reason.is_some() {
            return Err(Error::RepositoryPathUnavailable { path: worktree_path });
        }
        let presence = match (worktree.prunable, missing) {
            (true, true) => CheckoutPresence::Prunable,
            (false, true) => CheckoutPresence::Missing,
            (_, false) => CheckoutPresence::Present,
        };
        checkouts.push(CheckedOutBranch { branch_name, worktree_path, presence });
    }
    checkouts.sort_by(|left, right| left.worktree_path.cmp(&right.worktree_path));
    Ok(checkouts)
}

// A locked worktree with a missing directory still binds its
// branch; listing and mutation both refuse it the same typed way.
fn missing_checkout_rejection(checkout: &CheckedOutBranch) -> Error {
    rejected(StackRejection::CheckedOutBranchMissing {
        branch_name: checkout.branch_name.clone(),
        worktree_path: checkout.worktree_path.display().to_string(),
    })
}

// Only a prunable entry has no checkout to protect; a locked
// worktree with a missing directory still binds its branch, so it refuses.
fn open_checkout(checkout: &CheckedOutBranch) -> Result<Option<Repository>, Error> {
    match checkout.presence {
        CheckoutPresence::Prunable => Ok(None),
        CheckoutPresence::Missing => Err(missing_checkout_rejection(checkout)),
        CheckoutPresence::Present => {
            crate::repository::open_admitted_linked_worktree(&checkout.worktree_path, OPERATION)
                .map(Some)
        }
    }
}

// The listing path needs the same refusal as mutation without
// opening a repository for every checkout that is already known present.
pub(super) fn require_present_checkouts(checkouts: &[CheckedOutBranch]) -> Result<(), Error> {
    for checkout in checkouts {
        if matches!(checkout.presence, CheckoutPresence::Missing) {
            return Err(missing_checkout_rejection(checkout));
        }
    }
    Ok(())
}

pub(super) fn require_clean_checkouts(
    checkouts: &[CheckedOutBranch],
    moves: &[BranchMove],
) -> Result<(), Error> {
    for checkout in checkouts {
        let Some(repository) = open_checkout(checkout)? else {
            continue;
        };
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .include_ignored(false)
            .recurse_untracked_dirs(true)
            .update_index(false);
        let statuses = filtered_statuses(&repository, OPERATION, &mut options)?;
        if statuses.iter().any(|entry| entry.status() != Status::CURRENT) {
            return Err(rejected(StackRejection::CheckedOutBranchDirty {
                branch_name: checkout.branch_name.clone(),
                worktree_path: checkout.worktree_path.display().to_string(),
            }));
        }
        let index = repository.index().map_err(|err| git_err(OPERATION, err))?;
        let marked = marked_changes(&repository, &index)?;
        if !marked.is_empty() {
            return Err(rejected(StackRejection::CheckedOutBranchMarkedChanges {
                branch_name: checkout.branch_name.clone(),
                worktree_path: checkout.worktree_path.display().to_string(),
                paths: marked.iter().map(|path| encode(path)).collect(),
            }));
        }
        for moved in moves.iter().filter(|moved| moved.branch_name == checkout.branch_name) {
            let head = head_commit(&repository)?;
            let target = repository
                .find_object(moved.target, None)
                .map_err(|err| git_err(OPERATION, err))?;
            let collision = match added_path_collision(&repository, head, &[moved.target])? {
                Some(path) => Some(path),
                None => folded_names_replaced(&repository, Some(&target), None)?
                    .first()
                    .map(|path| PathBuf::from(OsStr::from_bytes(path))),
            };
            if let Some(path) = collision {
                return Err(rejected(StackRejection::StackCheckoutRefreshUntrackedCollision {
                    branch_name: checkout.branch_name.clone(),
                    worktree_path: checkout.worktree_path.display().to_string(),
                    untracked_path: path.display().to_string(),
                }));
            }
            require_working_filters(&repository, head, moved.target)?;
        }
    }
    Ok(())
}

// A failed refresh takes the references back. NGG-4444.
pub(super) fn move_and_refresh(
    repository: &RestackRepository,
    moves: &[BranchMove],
    checkouts: &[CheckedOutBranch],
) -> Result<(), Error> {
    move_branches(repository, moves)?;
    refresh_checkouts(checkouts).map_err(|error| {
        let back: Vec<BranchMove> = moves
            .iter()
            .map(|moved| BranchMove {
                branch_name: moved.branch_name.clone(),
                expected: moved.target,
                target: moved.expected,
            })
            .collect();
        match move_branches(repository, &back).and_then(|()| refresh_checkouts(checkouts)) {
            Ok(()) => error,
            Err(cleanup) => error.with_cleanup(cleanup),
        }
    })
}

pub(super) fn refresh_checkouts(checkouts: &[CheckedOutBranch]) -> Result<(), Error> {
    for checkout in checkouts {
        let (repository, guard) = match checkout.presence {
            CheckoutPresence::Prunable => continue,
            CheckoutPresence::Missing => return Err(missing_checkout_rejection(checkout)),
            CheckoutPresence::Present => {
                crate::repository::open_admitted_linked_worktree_for_write(
                    &checkout.worktree_path,
                    OPERATION,
                )?
            }
        };
        force_checkout_head(&repository, &guard)?;
    }
    Ok(())
}

// A checkout whose ref a partly applied restore already moved
// still holds the pre-restore tree; that is a refresh, not uncommitted work.
pub(super) fn stale_checkouts(
    checkouts: &[CheckedOutBranch],
    stale_tips: &BTreeMap<&str, Oid>,
) -> Result<Vec<StackRefreshedCheckout>, Error> {
    let mut stale = Vec::new();
    for checkout in checkouts {
        let Some(stale_oid) = stale_tips.get(checkout.branch_name.as_str()) else {
            continue;
        };
        // A worktree without a directory holds no tree.
        if !matches!(checkout.presence, CheckoutPresence::Present) {
            continue;
        }
        let repository =
            crate::repository::open_admitted_linked_worktree(&checkout.worktree_path, OPERATION)?;
        if !holds_tree_of(&repository, *stale_oid)? {
            continue;
        }
        stale.push(StackRefreshedCheckout {
            branch_name: checkout.branch_name.clone(),
            worktree_path: checkout.worktree_path.display().to_string(),
            head_oid: head_commit(&repository)?.to_string(),
            stale_oid: stale_oid.to_string(),
        });
    }
    Ok(stale)
}

pub(super) fn require_no_stale_checkouts(
    checkouts: &[CheckedOutBranch],
    stale_tips: &BTreeMap<&str, Oid>,
) -> Result<(), Error> {
    match stale_checkouts(checkouts, stale_tips)?.into_iter().next() {
        Some(stale) => Err(rejected(StackRejection::CheckedOutBranchStale {
            branch_name: stale.branch_name,
            worktree_path: stale.worktree_path,
            head_oid: stale.head_oid,
            stale_oid: stale.stale_oid,
        })),
        None => Ok(()),
    }
}

fn canonical_workdir(workdir: &Path) -> Result<PathBuf, Error> {
    canonical_input_path(
        workdir.to_str().ok_or(Error::Validation { reason: CHECKOUT_PATH_NON_UTF8.to_string() })?,
    )
}

fn refreshable_checkout(
    caller_path: &Path,
    checkout: &StackRefreshedCheckout,
) -> Result<Option<(Repository, PathBuf, LinkedWorktreeWriteGuard)>, Error> {
    let (repository, guard) = crate::repository::open_admitted_linked_worktree_for_write(
        Path::new(&checkout.worktree_path),
        OPERATION,
    )?;
    let target_path = canonical_input_path(&checkout.worktree_path)?;
    if !repository.is_worktree() || target_path == caller_path {
        return Ok(None);
    }
    Ok(Some((repository, target_path, guard)))
}

// Mirrors the refusals of refresh_stale_checkouts, so the
// listing offers a refresh only where one can succeed.
pub(crate) fn stale_checkouts_refreshable(
    caller: &Repository,
    stale: &[StackRefreshedCheckout],
) -> Result<bool, Error> {
    let Some(caller_workdir) = caller.workdir() else {
        return Ok(false);
    };
    let caller_path = canonical_workdir(caller_workdir)?;
    for checkout in stale {
        let Some((repository, _, _)) = refreshable_checkout(&caller_path, checkout)? else {
            return Ok(false);
        };
        match refuse_untracked_target_collisions(
            &repository,
            &checkout.branch_name,
            &checkout.worktree_path,
        ) {
            Ok(()) => {}
            Err(Error::Stack {
                reason: StackRejection::StackCheckoutRefreshUntrackedCollision { .. },
            }) => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

// Validate every checkout before discarding any working tree.
pub(super) fn refresh_stale_checkouts(
    caller: &Repository,
    stale: &[StackRefreshedCheckout],
) -> Result<(), Error> {
    let caller_workdir = caller
        .workdir()
        .ok_or(Error::Validation { reason: CHECKOUT_WORKDIR_REQUIRED.to_string() })?;
    let caller_path = canonical_workdir(caller_workdir)?;
    let mut repositories = Vec::with_capacity(stale.len());
    for checkout in stale {
        let Some((repository, target_path, guard)) = refreshable_checkout(&caller_path, checkout)?
        else {
            return Err(rejected(StackRejection::StackCheckoutRefreshMainWorktree {
                branch_name: checkout.branch_name.clone(),
                worktree_path: checkout.worktree_path.clone(),
            }));
        };
        refuse_untracked_target_collisions(
            &repository,
            &checkout.branch_name,
            &checkout.worktree_path,
        )?;
        let canonical_path = target_path
            .to_str()
            .ok_or(Error::Validation { reason: CHECKOUT_PATH_NON_UTF8.to_string() })?
            .to_string();
        repositories.push((checkout, repository, canonical_path, guard));
    }
    repositories.sort_by(|left, right| left.2.cmp(&right.2));
    let _change = crate::open_change::OpenChange::begin(OPERATION)?;
    let mut completed_paths = Vec::with_capacity(repositories.len());
    for (index, (checkout, repository, canonical_path, guard)) in repositories.iter().enumerate() {
        if let Err(source) = force_checkout_head(repository, guard) {
            let untouched_paths =
                repositories[index + 1..].iter().map(|(_, _, path, _)| path.clone()).collect();
            return Err(Error::StackCheckoutRefreshFailed {
                branch: checkout.branch_name.clone(),
                path: canonical_path.clone(),
                completed_paths,
                untouched_paths,
                source: Box::new(source),
            });
        }
        completed_paths.push(canonical_path.clone());
    }
    Ok(())
}

// A full force checkout would fill a sparse checkout. See NGG-4426.
fn force_checkout_head(
    repository: &Repository,
    guard: &LinkedWorktreeWriteGuard,
) -> Result<(), Error> {
    guard.verify()?;
    guard.attach_index(repository)?;
    let head_tree = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(OPERATION, err))?;
    let mut index = repository.index().map_err(|err| git_err(OPERATION, err))?;
    let sparse = SparsePatterns::read(repository, &index)?;
    let touched = index_diff_paths(repository, &head_tree, &index)?;
    let (included, _) = sparse_split(&sparse, &head_tree, &touched, &BTreeSet::new())?;
    if !included.is_empty() {
        #[cfg(target_os = "macos")]
        super::checkout::checkout_head(repository, guard, &included)?;
        #[cfg(not(target_os = "macos"))]
        {
            let checkout_path = guard.checkout_path()?;
            let mut builder = CheckoutBuilder::new();
            builder.force().target_dir(&checkout_path).disable_pathspec_match(true);
            for path in &included {
                builder.path(path.as_slice()).map_err(|err| git_err(OPERATION, err))?;
            }
            guard.verify()?;
            guarded_checkout(repository, Some(head_tree.as_object()), None, &builder)?.run(
                || {
                    repository
                        .checkout_tree(head_tree.as_object(), Some(&mut builder))
                        .map_err(|err| git_err(OPERATION, err))
                },
            )?;
            guard.confirm_checkout_path(&checkout_path)?;
        }
    }
    guard.verify()?;
    index.read_tree(&head_tree).map_err(|err| git_err(OPERATION, err))?;
    restore_sparse_flags(&mut index, &sparse)?;
    guard.verify()?;
    index.write().map_err(|err| git_err(OPERATION, err))?;
    refresh_stamps(repository, included.iter().map(Vec::as_slice));
    guard.verify()
}

fn holds_tree_of(repository: &Repository, oid: Oid) -> Result<bool, Error> {
    let commit = match repository.find_commit(oid) {
        Ok(commit) => commit,
        Err(err) if err.code() == ErrorCode::NotFound => {
            return match repository.find_object(oid, None) {
                Ok(_) => Err(git_err(OPERATION, err)),
                Err(object_err) if object_err.code() == ErrorCode::NotFound => Ok(false),
                Err(object_err) => Err(git_err(OPERATION, object_err)),
            };
        }
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let tree = match repository.find_tree(commit.tree_id()) {
        Ok(tree) => tree,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(false),
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let mut diff_options = DiffOptions::new();
    diff_options.update_index(false);
    let clean = GitEnvironmentPolicy::ScrubInherited;
    let workdir_holds_stale = comparing_edits(repository, clean, || {
        let diff = repository
            .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut diff_options))
            .map_err(|err| git_err(OPERATION, err))?;
        Ok(diff.deltas().next().is_none())
    })?;
    let head_tree = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(OPERATION, err))?;
    let index_holds_stale = repository
        .index()
        .and_then(|mut index| index.write_tree_to(repository))
        .map_err(|err| git_err(OPERATION, err))?
        == tree.id();
    let workdir_holds_head = comparing_edits(repository, clean, || {
        let diff = repository
            .diff_tree_to_workdir(Some(&head_tree), Some(&mut diff_options))
            .map_err(|err| git_err(OPERATION, err))?;
        Ok(diff.deltas().next().is_none())
    })?;
    if !workdir_holds_stale && !(index_holds_stale && workdir_holds_head) {
        return Ok(false);
    }
    Ok(true)
}

fn refuse_untracked_target_collisions(
    repository: &Repository,
    branch_name: &str,
    worktree_path: &str,
) -> Result<(), Error> {
    let head_tree = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(OPERATION, err))?;
    let replaced = folded_names_replaced(repository, Some(head_tree.as_object()), None)?;
    if let Some(path) = replaced.first() {
        return Err(rejected(StackRejection::StackCheckoutRefreshUntrackedCollision {
            branch_name: branch_name.to_string(),
            worktree_path: worktree_path.to_string(),
            untracked_path: String::from_utf8_lossy(path).into_owned(),
        }));
    }
    let mut status_options = StatusOptions::new();
    status_options
        .include_untracked(true)
        .include_ignored(false)
        .recurse_untracked_dirs(true)
        .update_index(false);
    let statuses =
        repository.statuses(Some(&mut status_options)).map_err(|err| git_err(OPERATION, err))?;
    for entry in statuses.iter() {
        if !entry.status().contains(Status::WT_NEW) {
            continue;
        }
        let path = entry.path().map_err(|err| git_err(OPERATION, err))?;
        let path = Path::new(path);
        for candidate in path.ancestors().filter(|candidate| !candidate.as_os_str().is_empty()) {
            match head_tree.get_path(candidate) {
                Ok(entry) if candidate == path || entry.kind() != Some(ObjectType::Tree) => {
                    return Err(rejected(StackRejection::StackCheckoutRefreshUntrackedCollision {
                        branch_name: branch_name.to_string(),
                        worktree_path: worktree_path.to_string(),
                        untracked_path: path.display().to_string(),
                    }));
                }
                Ok(_) => {}
                Err(err) if err.code() == ErrorCode::NotFound => {}
                Err(err) => return Err(git_err(OPERATION, err)),
            }
        }
    }
    Ok(())
}

fn head_commit(repository: &Repository) -> Result<Oid, Error> {
    let head = repository.head().map_err(|err| git_err(OPERATION, err))?;
    let commit = head.peel_to_commit().map_err(|err| git_err(OPERATION, err))?;
    Ok(commit.id())
}

fn checked_ref_name(ref_name: String) -> Result<String, Error> {
    if !git2::Reference::is_valid_name(&ref_name) {
        return Err(Error::Validation { reason: REF_NAME_INVALID.to_string() });
    }
    Ok(ref_name)
}

pub(super) fn restore_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{}{branch_name}", restore_scope(operation_id))
}

fn restore_scope(operation_id: &StackOperationId) -> String {
    format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{}/", operation_id.as_str())
}

pub(super) fn write_restore_point(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    originals: &[(String, Oid)],
) -> Result<(), Error> {
    let targets: Vec<_> =
        originals.iter().map(|(name, oid)| (restore_ref(operation_id, name), Some(*oid))).collect();
    transaction(repository, &targets)?.finish()
}

pub(super) fn restore_point(
    repository: &Repository,
    operation_id: &StackOperationId,
) -> Result<BTreeMap<String, Oid>, Error> {
    let scope = restore_scope(operation_id);
    let mut recorded = BTreeMap::new();
    for (ref_name, oid) in refs_under(repository, &scope)? {
        let branch_name = ref_name
            .strip_prefix(&scope)
            .ok_or_else(|| Error::Validation { reason: RESTORE_REF_MALFORMED.to_string() })?;
        recorded.insert(branch_name.to_string(), oid);
    }
    Ok(recorded)
}

fn refs_under(repository: &Repository, prefix: &str) -> Result<Vec<(String, Oid)>, Error> {
    let glob = format!("{prefix}*");
    let references = repository.references_glob(&glob).map_err(|err| git_err(OPERATION, err))?;
    let mut found = Vec::new();
    for reference in references {
        let reference = reference.map_err(|err| git_err(OPERATION, err))?;
        let ref_name = reference
            .name()
            .map_err(|_| Error::Validation { reason: RESTORE_REF_MALFORMED.to_string() })?;
        let oid = reference
            .target()
            .ok_or_else(|| Error::Validation { reason: RESTORE_REF_SYMBOLIC.to_string() })?;
        found.push((ref_name.to_string(), oid));
    }
    Ok(found)
}

// Deletes every restore ref for one operation, refusing rather
// than silently skipping a ref that fails to delete.
pub(super) fn delete_restore_scope(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
) -> Result<(), Error> {
    let scope = restore_scope(operation_id);
    for (ref_name, _) in refs_under(repository, &scope)? {
        delete_ref(repository, &ref_name)?;
    }
    Ok(())
}

pub(super) struct RestackRepository {
    repository: Repository,
    environment: crate::GitEnvironmentPolicy,
}

impl RestackRepository {
    pub(super) fn open(
        path: &str,
        environment: crate::GitEnvironmentPolicy,
    ) -> Result<Self, Error> {
        let repository = crate::repository::open_repository(path)?;
        crate::caller_config::apply(&repository, environment)?;
        Ok(Self { repository, environment })
    }
}

impl std::ops::Deref for RestackRepository {
    type Target = Repository;
    fn deref(&self) -> &Repository {
        &self.repository
    }
}

fn transaction<'a>(
    repository: &'a RestackRepository,
    targets: &[(String, Option<Oid>)],
) -> Result<crate::ref_transaction::RefTransaction<'a>, Error> {
    let mut transaction =
        crate::ref_transaction::transaction(repository, repository.environment, OPERATION)?;
    for (name, _) in targets {
        checked_ref_name(name.clone())?;
        transaction.lock_ref(name)?;
    }
    for (name, target) in targets {
        match target {
            Some(oid) => transaction.set_target(name, *oid, None, REFLOG_MESSAGE)?,
            None if ref_tip(repository, name)?.is_some() => transaction.remove(name)?,
            None => {}
        }
    }
    Ok(transaction)
}

fn create_ref(repository: &RestackRepository, name: String, oid: Oid) -> Result<(), Error> {
    checked_ref_name(name.clone())?;
    let zero = crate::validation::repository_zero_oid(repository)
        .map_err(|error| git_err(OPERATION, error))?;
    crate::ref_transaction::update(
        repository,
        repository.environment,
        &name,
        Some(oid),
        zero,
        REFLOG_MESSAGE,
    )
}

#[cfg(all(test, target_os = "macos"))]
#[path = "../../tests/unit/stack_restack_checkout.rs"]
mod tests;
