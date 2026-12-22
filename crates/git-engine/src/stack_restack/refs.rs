use crate::ref_transaction::transaction;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "macos"))]
use git2::build::CheckoutBuilder;
use git2::{DiffOptions, ErrorCode, ObjectType, Oid, Repository, Status, StatusOptions};
use shared_errors::{Error, StackRejection};
use shared_types::{StackOperationId, StackRefreshedCheckout};

use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{LinkedWorktreeWriteGuard, git_err};
use crate::stack_graph::rejected;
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
    repository: &Repository,
    operation_id: &StackOperationId,
    moves: &[BranchMove],
) -> Result<(), Error> {
    if moves.is_empty() {
        return Ok(());
    }
    let names = moves
        .iter()
        .map(|branch_move| {
            checked_ref_name(provisional_ref(operation_id, &branch_move.branch_name))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for name in &names {
        transaction.lock_ref(name).map_err(|err| git_err(OPERATION, err))?;
    }
    for (name, branch_move) in names.iter().zip(moves) {
        transaction
            .set_target(name, branch_move.target, None, REFLOG_MESSAGE)
            .map_err(|err| git_err(OPERATION, err))?;
    }
    transaction.commit()
}

pub(super) fn delete_provisional(
    repository: &Repository,
    operation_id: &StackOperationId,
) -> Result<(), Error> {
    let scope = format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{}/", operation_id.as_str());
    let names: Vec<String> =
        refs_under(repository, &scope)?.into_iter().map(|(name, _)| name).collect();
    if names.is_empty() {
        return Ok(());
    }
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for name in &names {
        transaction.lock_ref(name).map_err(|err| git_err(OPERATION, err))?;
    }
    for name in &names {
        transaction.remove(name).map_err(|err| git_err(OPERATION, err))?;
    }
    transaction.commit()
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
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_name: &str,
    original: Oid,
) -> Result<(), Error> {
    let name = checked_ref_name(cancelled_ref(operation_id, branch_name))?;
    repository
        .reference(&name, original, false, REFLOG_MESSAGE)
        .map_err(|err| git_err(OPERATION, err))?;
    Ok(())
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
    repository: &Repository,
    operation_id: &StackOperationId,
    backups: &[(String, Oid)],
) -> Result<(), Error> {
    if backups.is_empty() {
        return Ok(());
    }
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for (branch_name, _) in backups {
        let ref_name = checked_ref_name(backup_ref(operation_id, branch_name))?;
        transaction.lock_ref(&ref_name).map_err(|err| git_err(OPERATION, err))?;
        if ref_tip(repository, &ref_name)?.is_some() {
            return Err(Error::Validation { reason: BACKUP_ALREADY_PRESENT.to_string() });
        }
    }
    for (branch_name, original) in backups {
        transaction
            .set_target(&backup_ref(operation_id, branch_name), *original, None, REFLOG_MESSAGE)
            .map_err(|err| git_err(OPERATION, err))?;
    }
    transaction.commit()
}

pub(super) fn delete_backups(
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_names: &[String],
) -> Result<(), Error> {
    if branch_names.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = branch_names
        .iter()
        .map(|branch_name| checked_ref_name(backup_ref(operation_id, branch_name)))
        .collect::<Result<_, _>>()?;
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for name in &names {
        transaction.lock_ref(name).map_err(|err| git_err(OPERATION, err))?;
    }
    for name in &names {
        if ref_tip(repository, name)?.is_some() {
            transaction.remove(name).map_err(|err| git_err(OPERATION, err))?;
        }
    }
    transaction.commit()
}

pub(super) fn delete_abort_refs(
    repository: &Repository,
    operation_id: &StackOperationId,
) -> Result<(), Error> {
    let mut names = Vec::new();
    for prefix in ABORT_RESIDUE_REF_PREFIXES {
        let scope = format!("{prefix}{}/", operation_id.as_str());
        names.extend(refs_under(repository, &scope)?.into_iter().map(|(name, _)| name));
    }
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for name in &names {
        transaction.lock_ref(name).map_err(|err| git_err(OPERATION, err))?;
    }
    for name in &names {
        if ref_tip(repository, name)?.is_some() {
            transaction.remove(name).map_err(|err| git_err(OPERATION, err))?;
        }
    }
    transaction.commit()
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

pub(super) fn move_branches(repository: &Repository, moves: &[BranchMove]) -> Result<(), Error> {
    if moves.is_empty() {
        return Ok(());
    }
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for branch_move in moves {
        transaction
            .lock_ref(&branch_ref(&branch_move.branch_name))
            .map_err(|err| git_err(OPERATION, err))?;
    }
    for branch_move in moves {
        require_tip(repository, &branch_move.branch_name, branch_move.expected)?;
    }
    for branch_move in moves {
        transaction
            .set_target(
                &branch_ref(&branch_move.branch_name),
                branch_move.target,
                None,
                REFLOG_MESSAGE,
            )
            .map_err(|err| git_err(OPERATION, err))?;
    }
    transaction.commit()
}

pub(super) fn write_pause_site(
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_name: &str,
    site: &PauseRefs,
) -> Result<(), Error> {
    let pick_name = checked_ref_name(pick_ref(operation_id, branch_name))?;
    let base_name = checked_ref_name(base_ref(operation_id, branch_name))?;
    let secondary_name = checked_ref_name(secondary_ref(operation_id, branch_name))?;
    let carry_name = checked_ref_name(carry_ref(operation_id, branch_name))?;
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    transaction.lock_ref(&pick_name).map_err(|err| git_err(OPERATION, err))?;
    transaction.lock_ref(&base_name).map_err(|err| git_err(OPERATION, err))?;
    transaction.lock_ref(&carry_name).map_err(|err| git_err(OPERATION, err))?;
    if site.secondary_tip.is_some() {
        transaction.lock_ref(&secondary_name).map_err(|err| git_err(OPERATION, err))?;
    }
    transaction
        .set_target(&pick_name, site.picked, None, REFLOG_MESSAGE)
        .map_err(|err| git_err(OPERATION, err))?;
    transaction
        .set_target(&base_name, site.base, None, REFLOG_MESSAGE)
        .map_err(|err| git_err(OPERATION, err))?;
    if let Some(tip) = site.secondary_tip {
        transaction
            .set_target(&secondary_name, tip, None, REFLOG_MESSAGE)
            .map_err(|err| git_err(OPERATION, err))?;
    }
    match site.carry {
        Some(tip) => transaction
            .set_target(&carry_name, tip, None, REFLOG_MESSAGE)
            .map_err(|err| git_err(OPERATION, err))?,
        None if ref_tip(repository, &carry_name)?.is_some() => {
            transaction.remove(&carry_name).map_err(|err| git_err(OPERATION, err))?
        }
        None => {}
    }
    transaction.commit()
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

// see NGG-500: the base ref is written last and alone, so its presence is the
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
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_name: &str,
    intent: &PauseRefs,
) -> Result<(), Error> {
    delete_repause_intent(repository, operation_id, branch_name)?;
    let mut targets = vec![(
        checked_ref_name(repause_ref(
            STACK_RESTACK_REPAUSE_PICK_REF_PREFIX,
            operation_id,
            branch_name,
        ))?,
        intent.picked,
    )];
    if let Some(secondary) = intent.secondary_tip {
        targets.push((
            checked_ref_name(repause_ref(
                STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX,
                operation_id,
                branch_name,
            ))?,
            secondary,
        ));
    }
    if let Some(carry) = intent.carry {
        targets.push((
            checked_ref_name(repause_ref(
                STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
                operation_id,
                branch_name,
            ))?,
            carry,
        ));
    }
    let base_name = checked_ref_name(repause_ref(
        STACK_RESTACK_REPAUSE_BASE_REF_PREFIX,
        operation_id,
        branch_name,
    ))?;
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for (name, _) in &targets {
        transaction.lock_ref(name).map_err(|err| git_err(OPERATION, err))?;
    }
    for (name, target) in &targets {
        transaction
            .set_target(name, *target, None, REFLOG_MESSAGE)
            .map_err(|err| git_err(OPERATION, err))?;
    }
    transaction.commit()?;
    repository
        .reference(&base_name, intent.base, false, REFLOG_MESSAGE)
        .map_err(|err| git_err(OPERATION, err))?;
    Ok(())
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
    repository: &Repository,
    operation_id: &StackOperationId,
    branch_name: &str,
    picked: Oid,
) -> Result<(), Error> {
    let marker = checked_ref_name(repause_ref(
        STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
        operation_id,
        branch_name,
    ))?;
    repository
        .reference(&marker, picked, true, REFLOG_MESSAGE)
        .map_err(|err| git_err(OPERATION, err))?;
    Ok(())
}

pub(super) fn delete_repause_intent(
    repository: &Repository,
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

pub(super) fn delete_ref(repository: &Repository, ref_name: &str) -> Result<(), Error> {
    match repository.find_reference(ref_name) {
        Ok(reference) => crate::ref_transaction::delete_reference(
            repository,
            &reference,
            crate::GitEnvironmentPolicy::ScrubInherited,
        ),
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

// see NGG-501: a locked worktree with a missing directory still binds its
// branch; listing and mutation both refuse it the same typed way.
fn missing_checkout_rejection(checkout: &CheckedOutBranch) -> Error {
    rejected(StackRejection::CheckedOutBranchMissing {
        branch_name: checkout.branch_name.clone(),
        worktree_path: checkout.worktree_path.display().to_string(),
    })
}

// see NGG-501: only a prunable entry has no checkout to protect; a locked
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

// see NGG-501: the listing path needs the same refusal as mutation without
// opening a repository for every checkout that is already known present.
pub(super) fn require_present_checkouts(checkouts: &[CheckedOutBranch]) -> Result<(), Error> {
    for checkout in checkouts {
        if matches!(checkout.presence, CheckoutPresence::Missing) {
            return Err(missing_checkout_rejection(checkout));
        }
    }
    Ok(())
}

pub(super) fn require_clean_checkouts(checkouts: &[CheckedOutBranch]) -> Result<(), Error> {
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
        let statuses =
            repository.statuses(Some(&mut options)).map_err(|err| git_err(OPERATION, err))?;
        if statuses.iter().any(|entry| entry.status() != Status::CURRENT) {
            return Err(rejected(StackRejection::CheckedOutBranchDirty {
                branch_name: checkout.branch_name.clone(),
                worktree_path: checkout.worktree_path.display().to_string(),
            }));
        }
    }
    Ok(())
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

// see NGG-426: a checkout whose ref a partly applied restore already moved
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
        // see NGG-430/NGG-501: a worktree without a directory holds no tree.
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

// see NGG-430: mirrors the refusals of refresh_stale_checkouts, so the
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

// see NGG-426: validate every checkout before discarding any working tree.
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

fn force_checkout_head(
    repository: &Repository,
    guard: &LinkedWorktreeWriteGuard,
) -> Result<(), Error> {
    force_checkout_head_with_step(repository, guard, || {})
}

fn force_checkout_head_with_step(
    repository: &Repository,
    guard: &LinkedWorktreeWriteGuard,
    before_checkout: impl FnOnce(),
) -> Result<(), Error> {
    guard.verify()?;
    guard.attach_index(repository)?;
    #[cfg(target_os = "macos")]
    super::checkout::checkout_head(repository, guard, before_checkout)?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = before_checkout;
        let mut builder = CheckoutBuilder::new();
        let checkout_path = guard.checkout_path()?;
        builder.force().target_dir(&checkout_path);
        guard.verify()?;
        repository.checkout_head(Some(&mut builder)).map_err(|err| git_err(OPERATION, err))?;
        guard.confirm_checkout_path(&checkout_path)?;
    }
    guard.verify()?;
    let head_tree = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(OPERATION, err))?;
    let mut index = repository.index().map_err(|err| git_err(OPERATION, err))?;
    index.read_tree(&head_tree).map_err(|err| git_err(OPERATION, err))?;
    guard.verify()?;
    index.write().map_err(|err| git_err(OPERATION, err))?;
    guard.verify()
}

#[cfg(test)]
#[path = "../../tests/unit/stack_restack_checkout.rs"]
mod tests;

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
    let diff = repository
        .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut diff_options))
        .map_err(|err| git_err(OPERATION, err))?;
    let workdir_holds_stale = diff.deltas().next().is_none();
    let head_tree = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(OPERATION, err))?;
    let index_holds_stale = repository
        .index()
        .and_then(|mut index| index.write_tree_to(repository))
        .map_err(|err| git_err(OPERATION, err))?
        == tree.id();
    let workdir_holds_head = repository
        .diff_tree_to_workdir(Some(&head_tree), Some(&mut diff_options))
        .map_err(|err| git_err(OPERATION, err))?
        .deltas()
        .next()
        .is_none();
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
    repository: &Repository,
    operation_id: &StackOperationId,
    originals: &[(String, Oid)],
) -> Result<(), Error> {
    if originals.is_empty() {
        return Ok(());
    }
    let mut names = Vec::with_capacity(originals.len());
    for (branch_name, _) in originals {
        names.push(checked_ref_name(restore_ref(operation_id, branch_name))?);
    }
    let mut transaction = transaction(repository, crate::GitEnvironmentPolicy::ScrubInherited)
        .map_err(|err| git_err(OPERATION, err))?;
    for ref_name in &names {
        transaction.lock_ref(ref_name).map_err(|err| git_err(OPERATION, err))?;
    }
    for (ref_name, (_, original)) in names.iter().zip(originals) {
        transaction
            .set_target(ref_name, *original, None, REFLOG_MESSAGE)
            .map_err(|err| git_err(OPERATION, err))?;
    }
    transaction.commit()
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

// see NGG-417: deletes every restore ref for one operation, refusing rather
// than silently skipping a ref that fails to delete.
pub(super) fn delete_restore_scope(
    repository: &Repository,
    operation_id: &StackOperationId,
) -> Result<(), Error> {
    let scope = restore_scope(operation_id);
    for (ref_name, _) in refs_under(repository, &scope)? {
        delete_ref(repository, &ref_name)?;
    }
    Ok(())
}

// see NGG-417: enumerates the operation ids that currently hold a restore
// point, for retention pruning and for `delete_stack_impl` cleanup.
pub(super) fn restore_point_operation_ids(
    repository: &Repository,
) -> Result<BTreeSet<String>, Error> {
    let mut ids = BTreeSet::new();
    for (ref_name, _) in refs_under(repository, STACK_RESTACK_RESTORE_REF_PREFIX)? {
        let remainder = ref_name
            .strip_prefix(STACK_RESTACK_RESTORE_REF_PREFIX)
            .ok_or_else(|| Error::Validation { reason: RESTORE_REF_MALFORMED.to_string() })?;
        let (operation_id, _) = remainder
            .split_once('/')
            .ok_or_else(|| Error::Validation { reason: RESTORE_REF_MALFORMED.to_string() })?;
        ids.insert(operation_id.to_string());
    }
    Ok(ids)
}
