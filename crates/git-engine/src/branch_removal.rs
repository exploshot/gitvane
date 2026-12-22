use crate::ref_transaction::{RefTransaction as Transaction, transaction};
use git2::{BranchType, ErrorCode, Oid, Reference, Repository};
use shared_errors::{BranchRemovalRejection, BranchVerdictKind, Error};
use shared_types::{
    BranchGoneUniqueContentEvidence, BranchHygieneVerdict, BranchRemovalOutcome,
    BranchRemovalRequest, BranchRemovalUndo,
};

use crate::{
    branch_hygiene::{BranchHygieneLimits, classify_local_branch},
    checkout::require_clean_operation,
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    repository::{git_err, open_repository},
    validation::local_branch_name_is_valid,
    worktrees::{
        StagedWorktreeRemoval, finish_staged_worktree_removal, get_worktree_state, list_worktrees,
        stage_worktree_removal,
    },
};

// see NGG-445
pub use crate::branch_hygiene::BRANCH_REMOVAL_BACKUP_REF_PREFIX;
pub const BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH: usize = 3;

const REMOVE_OPERATION: &str = "remove_branch_and_worktree";
const UNDO_OPERATION: &str = "undo_branch_removal";
const REFLOG_MESSAGE: &str = "gitvane: branch removal backup";
const REF_NAME_NOT_UTF8: &str = "branch removal ref name is not valid UTF-8";
const BACKUP_REF_NAME_INVALID: &str = "derived branch removal backup ref name is invalid";

pub fn remove_branch_and_worktree(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<BranchRemovalOutcome, Error> {
    remove_branch_and_worktree_with(repo_path, base_ref, request, || {}, environment)
}

pub fn stage_branch_and_worktree_removal(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    environment: crate::GitEnvironmentPolicy,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<BranchRemovalOutcome, Error> {
    stage_removal(repo_path, base_ref, request, || {}, environment, staged)
}

pub fn remove_branch_and_worktree_with(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    before_worktree_removal: impl FnOnce(),
    environment: crate::GitEnvironmentPolicy,
) -> Result<BranchRemovalOutcome, Error> {
    let mut staged = None;
    let removed = stage_removal(
        repo_path,
        base_ref,
        request,
        before_worktree_removal,
        environment,
        &mut staged,
    );
    finish_staged_worktree_removal(removed, staged)
}

fn stage_removal(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    before_worktree_removal: impl FnOnce(),
    environment: crate::GitEnvironmentPolicy,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<BranchRemovalOutcome, Error> {
    if base_ref.is_empty() || base_ref.chars().any(char::is_control) {
        return Err(rejected(BranchRemovalRejection::BaseRefMalformed));
    }
    let repository = open_repository(repo_path)?;
    let base_reference = match repository.resolve_reference_from_short_name(base_ref) {
        Ok(reference) => reference,
        Err(err) if err.code() == ErrorCode::NotFound || err.code() == ErrorCode::InvalidSpec => {
            return Err(rejected(BranchRemovalRejection::BaseRefUnresolved {
                base_ref: base_ref.to_string(),
            }));
        }
        Err(err) => return Err(git_err(REMOVE_OPERATION, err)),
    };
    let base_reference = base_reference.resolve().map_err(|err| git_err(REMOVE_OPERATION, err))?;
    let base_ref_name = resolved_ref_name(&base_reference)?;

    let branch_name = request.branch_name.as_str();
    let full_branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    if full_branch_ref == base_ref_name {
        return Err(rejected(BranchRemovalRejection::BranchIsBaseRef {
            branch_name: branch_name.to_string(),
        }));
    }

    if !local_branch_name_is_valid(branch_name).map_err(|err| git_err(REMOVE_OPERATION, err))? {
        return Err(rejected(BranchRemovalRejection::BranchNotFound {
            branch_name: branch_name.to_string(),
        }));
    }
    let branch = match repository.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => branch,
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Err(rejected(BranchRemovalRejection::BranchNotFound {
                branch_name: branch_name.to_string(),
            }));
        }
        Err(err) => return Err(git_err(REMOVE_OPERATION, err)),
    };
    let current_tip = branch.get().target().ok_or_else(|| Error::GitRefNotFound {
        operation: REMOVE_OPERATION,
        git_ref: full_branch_ref.clone(),
    })?;
    if current_tip.to_string() != request.observed_tip_oid {
        return Err(rejected(BranchRemovalRejection::ClassificationStale {
            branch_name: branch_name.to_string(),
            observed_tip_oid: request.observed_tip_oid.clone(),
            current_tip_oid: current_tip.to_string(),
        }));
    }

    let observed_kind = verdict_kind(&request.observed_verdict);
    match observed_kind {
        BranchVerdictKind::Fresh
        | BranchVerdictKind::Landed
        | BranchVerdictKind::Superseded
        | BranchVerdictKind::Gone => {}
        BranchVerdictKind::Diverged => {
            return Err(rejected(BranchRemovalRejection::VerdictDiverged {
                branch_name: branch_name.to_string(),
            }));
        }
        BranchVerdictKind::Unclassified => {
            return Err(rejected(BranchRemovalRejection::VerdictUnclassified {
                branch_name: branch_name.to_string(),
            }));
        }
    }

    // see NGG-398, NGG-426
    let bound_worktree = list_worktrees(repo_path)?
        .into_iter()
        .find(|worktree| worktree.branch_name.as_deref() == Some(branch_name));
    if let Some(worktree) = &bound_worktree {
        if worktree.locked {
            return Err(rejected(BranchRemovalRejection::WorktreeLocked {
                branch_name: branch_name.to_string(),
                worktree_path: worktree.path.clone(),
            }));
        }
        let state = get_worktree_state(repo_path, &worktree.path)?;
        if state.worktree.is_current {
            return Err(rejected(BranchRemovalRejection::BranchCheckedOut {
                branch_name: branch_name.to_string(),
                worktree_path: worktree.path.clone(),
            }));
        }
        if !state.status.entries.is_empty() {
            return Err(rejected(BranchRemovalRejection::WorktreeDirty {
                branch_name: branch_name.to_string(),
                worktree_path: worktree.path.clone(),
            }));
        }
    }

    let mut transaction = transaction(&repository, environment, REMOVE_OPERATION)?;
    transaction.lock_ref(&base_ref_name)?;
    let transaction = lock_branch_if_tip(&repository, branch_name, current_tip, transaction)?;

    // see NGG-444
    let recomputed_verdict = classify_local_branch(
        repo_path,
        &base_ref_name,
        branch_name,
        BranchHygieneLimits::standard(),
    )?;
    let recomputed_kind = verdict_kind(&recomputed_verdict);
    let fresh_tip_matches_base = if observed_kind == BranchVerdictKind::Fresh {
        let base_tip = repository
            .find_reference(&base_ref_name)
            .map_err(|err| git_err(REMOVE_OPERATION, err))?
            .peel_to_commit()
            .map_err(|err| git_err(REMOVE_OPERATION, err))?
            .id();
        current_tip == base_tip
    } else {
        true
    };
    if !fresh_tip_matches_base
        || !kind_is_removable(recomputed_kind)
        || recomputed_kind != observed_kind
    {
        return Err(rejected(BranchRemovalRejection::VerdictMismatch {
            branch_name: branch_name.to_string(),
            tip_oid: current_tip.to_string(),
            observed_verdict: observed_kind,
            recomputed_verdict: recomputed_kind,
        }));
    }
    if let Some(evidence) = gone_unique_content_evidence(&recomputed_verdict) {
        return Err(rejected(BranchRemovalRejection::GoneBranchHasUniqueContent {
            branch_name: branch_name.to_string(),
            commit_oid: evidence.unreachable_commit_oid.clone(),
        }));
    }

    require_clean_operation(&repository)?;
    let backup_ref = write_removal_backup(&repository, branch_name, current_tip)?;
    prune_removal_backups(&repository, branch_name, environment)?;

    refuse_branch_claim(&repository, branch_name)?;
    let removed_worktree_path = match &bound_worktree {
        Some(worktree) => {
            before_worktree_removal();
            stage_worktree_removal(repo_path, &worktree.path, 0, staged)?;
            Some(worktree.path.clone())
        }
        None => None,
    };

    delete_locked_branch(&repository, branch_name, transaction).map_err(|err| {
        match &removed_worktree_path {
            Some(worktree_path) => Error::WorktreeRemovalPartiallySucceeded {
                worktree_path: worktree_path.clone(),
                branch_name: branch_name.to_string(),
                detail: err.to_string(),
            },
            None => err,
        }
    })?;

    Ok(BranchRemovalOutcome {
        branch_name: branch_name.to_string(),
        removed_worktree_path,
        backup_ref,
        cleanup_recovery: Vec::new(),
    })
}

pub fn delete_branch_if_tip(
    repo_path: &str,
    branch_name: &str,
    backed_up_tip: Oid,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    if !local_branch_name_is_valid(branch_name).map_err(|err| git_err(REMOVE_OPERATION, err))? {
        return Err(rejected(BranchRemovalRejection::BranchNotFound {
            branch_name: branch_name.to_string(),
        }));
    }
    let repository = open_repository(repo_path)?;
    let transaction = transaction(&repository, environment, REMOVE_OPERATION)?;
    let transaction = lock_branch_if_tip(&repository, branch_name, backed_up_tip, transaction)?;
    delete_locked_branch(&repository, branch_name, transaction)
}

fn lock_branch_if_tip<'repo>(
    repository: &'repo Repository,
    branch_name: &str,
    backed_up_tip: Oid,
    mut transaction: Transaction<'repo>,
) -> Result<Transaction<'repo>, Error> {
    let full_branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    transaction.lock_ref(&full_branch_ref)?;
    let current = repository.find_reference(&full_branch_ref).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            rejected(BranchRemovalRejection::BranchNotFound {
                branch_name: branch_name.to_string(),
            })
        } else {
            git_err(REMOVE_OPERATION, err)
        }
    })?;
    let current_tip = current.target().ok_or_else(|| Error::GitRefNotFound {
        operation: REMOVE_OPERATION,
        git_ref: full_branch_ref.clone(),
    })?;
    if current_tip != backed_up_tip {
        return Err(rejected(BranchRemovalRejection::ClassificationStale {
            branch_name: branch_name.to_string(),
            observed_tip_oid: backed_up_tip.to_string(),
            current_tip_oid: current_tip.to_string(),
        }));
    }
    Ok(transaction)
}

fn delete_locked_branch(
    repository: &Repository,
    branch_name: &str,
    mut transaction: Transaction<'_>,
) -> Result<(), Error> {
    require_clean_operation(repository)?;
    let full_branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    refuse_checked_out_or_claimed_branch(repository, branch_name)?;

    transaction.remove(&full_branch_ref)?;
    transaction.finish()
}

pub fn undo_branch_removal(repo_path: &str, branch_name: &str) -> Result<BranchRemovalUndo, Error> {
    let repository = open_repository(repo_path)?;
    let scope = backup_scope(branch_name);
    let glob = format!("{scope}*");
    let references =
        repository.references_glob(&glob).map_err(|err| git_err(UNDO_OPERATION, err))?;

    let mut latest: Option<(u128, Oid)> = None;
    for reference in references {
        let reference = reference.map_err(|err| git_err(UNDO_OPERATION, err))?;
        let sequence = backup_sequence(&reference, &scope)?;
        let ref_name = resolved_ref_name(&reference)?;
        let target = reference
            .target()
            .ok_or(Error::GitRefNotFound { operation: UNDO_OPERATION, git_ref: ref_name })?;
        let is_newer = match latest {
            Some((newest, _)) => sequence > newest,
            None => true,
        };
        if is_newer {
            latest = Some((sequence, target));
        }
    }
    let Some((_, tip)) = latest else {
        return Err(rejected(BranchRemovalRejection::BackupNotFound {
            branch_name: branch_name.to_string(),
        }));
    };

    if repository.find_branch(branch_name, BranchType::Local).is_ok() {
        return Err(rejected(BranchRemovalRejection::BranchAlreadyExists {
            branch_name: branch_name.to_string(),
        }));
    }

    let commit = repository.find_commit(tip).map_err(|err| git_err(UNDO_OPERATION, err))?;
    repository.branch(branch_name, &commit, false).map_err(|err| {
        if err.code() == ErrorCode::Exists {
            rejected(BranchRemovalRejection::BranchAlreadyExists {
                branch_name: branch_name.to_string(),
            })
        } else {
            git_err(UNDO_OPERATION, err)
        }
    })?;

    Ok(BranchRemovalUndo {
        branch_name: branch_name.to_string(),
        restored_tip_oid: tip.to_string(),
    })
}

fn write_removal_backup(
    repository: &Repository,
    branch_name: &str,
    tip: Oid,
) -> Result<String, Error> {
    let sequence = next_backup_sequence(repository, branch_name)?;
    let ref_name = backup_ref_name(branch_name, sequence);
    if !Reference::is_valid_name(&ref_name) {
        return Err(Error::Validation { reason: BACKUP_REF_NAME_INVALID.to_string() });
    }
    repository.reference(&ref_name, tip, false, REFLOG_MESSAGE).map_err(|err| {
        if backup_ref_name_is_taken(err.code()) {
            rejected(BranchRemovalRejection::BackupRefCollision {
                branch_name: branch_name.to_string(),
                ref_name: ref_name.clone(),
            })
        } else {
            git_err(REMOVE_OPERATION, err)
        }
    })?;
    Ok(ref_name)
}

// see NGG-443
fn backup_ref_name_is_taken(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Exists | ErrorCode::Locked)
}

fn next_backup_sequence(repository: &Repository, branch_name: &str) -> Result<u128, Error> {
    let scope = backup_scope(branch_name);
    let glob = format!("{scope}*");
    let references =
        repository.references_glob(&glob).map_err(|err| git_err(REMOVE_OPERATION, err))?;

    let mut highest: Option<u128> = None;
    for reference in references {
        let reference = reference.map_err(|err| git_err(REMOVE_OPERATION, err))?;
        let sequence = backup_sequence(&reference, &scope)?;
        highest = Some(match highest {
            Some(current) => current.max(sequence),
            None => sequence,
        });
    }
    Ok(match highest {
        Some(value) => value.saturating_add(1),
        None => 0,
    })
}

fn prune_removal_backups(
    repository: &Repository,
    branch_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let scope = backup_scope(branch_name);
    let glob = format!("{scope}*");
    let references =
        repository.references_glob(&glob).map_err(|err| git_err(REMOVE_OPERATION, err))?;

    let mut backups: Vec<(u128, Reference<'_>)> = Vec::new();
    for reference in references {
        let reference = reference.map_err(|err| git_err(REMOVE_OPERATION, err))?;
        let sequence = backup_sequence(&reference, &scope)?;
        backups.push((sequence, reference));
    }
    backups.sort_by_key(|left| std::cmp::Reverse(left.0));
    for (_, reference) in backups.into_iter().skip(BRANCH_REMOVAL_BACKUP_RETENTION_PER_BRANCH) {
        crate::ref_transaction::delete_reference(repository, &reference, environment)?;
    }
    Ok(())
}

fn backup_scope(branch_name: &str) -> String {
    format!("{BRANCH_REMOVAL_BACKUP_REF_PREFIX}{branch_name}/")
}

fn backup_ref_name(branch_name: &str, sequence: u128) -> String {
    format!("{}{sequence}", backup_scope(branch_name))
}

fn backup_sequence(reference: &Reference<'_>, scope: &str) -> Result<u128, Error> {
    let ref_name = resolved_ref_name(reference)?;
    let suffix = ref_name
        .strip_prefix(scope)
        .ok_or_else(|| Error::Validation { reason: BACKUP_REF_NAME_INVALID.to_string() })?;
    suffix
        .parse::<u128>()
        .map_err(|source| Error::BranchRemovalBackupRefMalformed { ref_name, source })
}

fn resolved_ref_name(reference: &Reference<'_>) -> Result<String, Error> {
    match reference.name() {
        Ok(name) => Ok(name.to_string()),
        Err(_) => Err(Error::Validation { reason: REF_NAME_NOT_UTF8.to_string() }),
    }
}

fn rejected(reason: BranchRemovalRejection) -> Error {
    Error::BranchRemoval { reason: Box::new(reason) }
}

fn refuse_checked_out_or_claimed_branch(
    repository: &Repository,
    branch_name: &str,
) -> Result<(), Error> {
    map_worktree_conflict(crate::ref_transaction::refuse_branch_deletion(
        repository,
        branch_name,
        |_| false,
    ))
}

fn refuse_branch_claim(repository: &Repository, branch_name: &str) -> Result<(), Error> {
    map_worktree_conflict(crate::ref_transaction::refuse_branch_deletion(
        repository,
        branch_name,
        |_| true,
    ))
}

fn map_worktree_conflict(result: Result<(), Error>) -> Result<(), Error> {
    result.map_err(|error| match error {
        Error::WorktreeBranchCheckedOut { branch_name, worktree_path } => {
            rejected(BranchRemovalRejection::BranchCheckedOut { branch_name, worktree_path })
        }
        error => error,
    })
}

fn verdict_kind(verdict: &BranchHygieneVerdict) -> BranchVerdictKind {
    match verdict {
        BranchHygieneVerdict::Fresh => BranchVerdictKind::Fresh,
        BranchHygieneVerdict::Landed { .. } => BranchVerdictKind::Landed,
        BranchHygieneVerdict::Superseded { .. } => BranchVerdictKind::Superseded,
        BranchHygieneVerdict::Gone { .. } => BranchVerdictKind::Gone,
        BranchHygieneVerdict::Diverged { .. } => BranchVerdictKind::Diverged,
        BranchHygieneVerdict::Unclassified { .. } => BranchVerdictKind::Unclassified,
    }
}

fn kind_is_removable(kind: BranchVerdictKind) -> bool {
    matches!(
        kind,
        BranchVerdictKind::Fresh
            | BranchVerdictKind::Landed
            | BranchVerdictKind::Superseded
            | BranchVerdictKind::Gone
    )
}

// see NGG-445
fn gone_unique_content_evidence(
    verdict: &BranchHygieneVerdict,
) -> Option<&BranchGoneUniqueContentEvidence> {
    match verdict {
        BranchHygieneVerdict::Gone { unique_content: Some(evidence), .. } => Some(evidence),
        _ => None,
    }
}
