use crate::ref_transaction::{RefTransaction as Transaction, transaction};
use git2::{BranchType, ErrorCode, Oid, Reference, Repository};
use shared_errors::{BranchRemovalRejection, BranchVerdictKind, Error};
use shared_types::{
    BranchGoneUniqueContentEvidence, BranchHygieneVerdict, BranchRemovalOutcome,
    BranchRemovalRequest,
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

const REMOVE_OPERATION: &str = "remove_branch_and_worktree";
const REF_NAME_NOT_UTF8: &str = "branch removal ref name is not valid UTF-8";

pub fn remove_branch_and_worktree(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<BranchRemovalOutcome, Error> {
    let mut staged = None;
    let removed = stage_removal(repo_path, base_ref, request, environment, &mut staged);
    finish_staged_worktree_removal(removed, staged)
}

pub fn stage_branch_and_worktree_removal(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    environment: crate::GitEnvironmentPolicy,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<BranchRemovalOutcome, Error> {
    stage_removal(repo_path, base_ref, request, environment, staged)
}

fn stage_removal(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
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

    refuse_branch_claim(&repository, branch_name)?;
    let removed_worktree_path = match &bound_worktree {
        Some(worktree) => {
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
    crate::checkout::remove_branch_config(&repository, branch_name)?;

    Ok(BranchRemovalOutcome {
        branch_name: branch_name.to_string(),
        removed_worktree_path,
        cleanup_recovery: Vec::new(),
    })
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

fn gone_unique_content_evidence(
    verdict: &BranchHygieneVerdict,
) -> Option<&BranchGoneUniqueContentEvidence> {
    match verdict {
        BranchHygieneVerdict::Gone { unique_content: Some(evidence), .. } => Some(evidence),
        _ => None,
    }
}
