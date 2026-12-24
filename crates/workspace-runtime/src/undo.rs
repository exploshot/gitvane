use git_engine::{GitEnvironmentPolicy, PendingUndo, UndoScope};
use shared_errors::{Error, UndoRejection};
use shared_types::{MergeCleanupRecoveryOutcome, ResetMode, StagedPathStatus, UndoKind};

use crate::mutations::{MutationOperation, MutationResult};
use crate::transport::TransportOperation;

const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";

pub(crate) fn begin(
    path: &str,
    scope: UndoScope,
    environment: GitEnvironmentPolicy,
) -> Option<PendingUndo> {
    match git_engine::begin_undo(path, scope, environment) {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(%error, "undo journal begin failed");
            None
        }
    }
}

pub(crate) fn finish(path: &str, pending: PendingUndo, environment: GitEnvironmentPolicy) {
    if let Err(error) = git_engine::finish_undo(path, pending, environment) {
        tracing::warn!(%error, "undo journal finish failed");
    }
}

pub(crate) fn journalled<T>(
    path: &str,
    scope: Option<UndoScope>,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let Some(scope) = scope else {
        return run();
    };
    let pending = begin(path, scope, environment);
    let outcome = run();
    if let Some(pending) = pending {
        finish(path, pending, environment);
    }
    outcome
}

pub(crate) type Journalled = (MutationResult, Option<UndoRejection>);

// NGG-4364: a branch deletion needs a recorded undo step.
pub(crate) fn journalled_mutation(
    path: &str,
    scope: Option<UndoScope>,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<MutationResult, Error>,
) -> Result<Journalled, Error> {
    let scope = match scope {
        Some(scope) if scope.kind == UndoKind::DeleteBranch => scope,
        scope => return journalled(path, scope, environment, run).map(|result| (result, None)),
    };
    let pending = git_engine::begin_undo(path, scope, environment).map_err(|error| {
        Error::Undo { reason: UndoRejection::DeletionNotRecordable { detail: error.to_string() } }
    })?;
    let Some(pending) = pending else {
        return run().map(|result| (result, None));
    };
    let deleted = pending.first_branch_tip();
    let outcome = run();
    let finished = git_engine::finish_undo(path, pending, environment)
        .inspect_err(|error| tracing::warn!(%error, "undo journal finish failed"));
    let result = outcome?;
    if finished.is_ok() {
        return Ok((result, None));
    }
    let kept = matches!(&result, MutationResult::CleanupBranch(cleanup) if !cleanup.branch_deleted);
    let missing = deleted
        .filter(|_| !kept)
        .map(|(branch, tip)| UndoRejection::DeletedWithoutUndo { branch, tip });
    Ok((result, missing))
}

pub(crate) fn report_missing_step(
    result: &mut MutationResult,
    missing: UndoRejection,
) -> Result<(), Error> {
    let recovery = match &missing {
        UndoRejection::DeletedWithoutUndo { branch, tip } => {
            result.cleanup_recovery_mut().map(|slot| {
                (
                    slot,
                    branch.clone(),
                    ["git", "branch", branch.as_str(), tip.as_str()].map(str::to_owned),
                )
            })
        }
        _ => None,
    };
    let Some((slot, path, command)) = recovery else {
        return Err(Error::Undo { reason: missing });
    };
    slot.push(MergeCleanupRecoveryOutcome {
        path,
        status: StagedPathStatus::RequiresAttention,
        error_code: None,
        detail: Some(missing.to_string()),
        recovery_command: command.to_vec(),
    });
    Ok(())
}

pub(crate) fn local_merge_scope(target_branch: &str) -> UndoScope {
    let name = target_branch.trim_start_matches(LOCAL_BRANCH_PREFIX);
    branch_scope(UndoKind::Merge, "Merge pull request", vec![name.to_owned()])
}

fn scope(kind: UndoKind, label: &str) -> UndoScope {
    UndoScope {
        kind,
        label: label.to_owned(),
        head: false,
        branches: Vec::new(),
        tags: Vec::new(),
        stash: false,
        continuation: false,
    }
}

fn head_scope(kind: UndoKind, label: &str) -> UndoScope {
    UndoScope { head: true, ..scope(kind, label) }
}

fn branch_scope(kind: UndoKind, label: &str, names: Vec<String>) -> UndoScope {
    UndoScope { branches: names, ..scope(kind, label) }
}

fn tag_scope(kind: UndoKind, label: &str, name: String) -> UndoScope {
    UndoScope { tags: vec![name], ..scope(kind, label) }
}

fn stash_scope(kind: UndoKind, label: &str) -> UndoScope {
    UndoScope { stash: true, head: true, ..scope(kind, label) }
}

fn continuation_scope() -> UndoScope {
    UndoScope { continuation: true, ..scope(UndoKind::Rebase, "Continue") }
}

pub(crate) fn undo_scope(path: &str, operation: &MutationOperation) -> Option<UndoScope> {
    match try_undo_scope(path, operation) {
        Ok(scope) => scope,
        Err(error) => {
            tracing::warn!(%error, "undo journal scope failed");
            None
        }
    }
}

fn try_undo_scope(path: &str, operation: &MutationOperation) -> Result<Option<UndoScope>, Error> {
    Ok(match operation {
        MutationOperation::CreateCommit { .. } => Some(head_scope(UndoKind::Commit, "Commit")),
        MutationOperation::AmendCommit { .. } => Some(head_scope(UndoKind::Amend, "Amend commit")),
        MutationOperation::ResetBranch { request } => {
            let (kind, label) = match request.mode {
                ResetMode::Soft => (UndoKind::ResetSoft, "Reset (soft)"),
                ResetMode::Mixed => (UndoKind::ResetMixed, "Reset (mixed)"),
                ResetMode::Hard => (UndoKind::ResetHard, "Reset (hard)"),
            };
            Some(head_scope(kind, label))
        }
        MutationOperation::StartMerge { .. } => Some(head_scope(UndoKind::Merge, "Merge")),
        MutationOperation::ContinueMerge { .. } | MutationOperation::AbortMerge { .. } => {
            Some(continuation_scope())
        }
        MutationOperation::ExecuteRebase { .. } | MutationOperation::ContinueRebase { .. } => {
            Some(head_scope(UndoKind::Rebase, "Rebase"))
        }
        MutationOperation::RunNativeRebase { upstream_oid, .. } => Some(UndoScope {
            branches: git_engine::undo_rebase_branches(path, Some(upstream_oid))?,
            ..head_scope(UndoKind::Rebase, "Rebase")
        }),
        MutationOperation::ContinueNativeRebase {}
        | MutationOperation::SkipNativeRebase {}
        | MutationOperation::AbortNativeRebase {}
        | MutationOperation::AbortRebase { .. }
        | MutationOperation::ResolveConflicts { .. } => Some(continuation_scope()),
        MutationOperation::Checkout { .. } | MutationOperation::CheckoutCommit { .. } => {
            Some(head_scope(UndoKind::Checkout, "Checkout"))
        }
        MutationOperation::CreateBranch { request } => Some(branch_scope(
            UndoKind::CreateBranch,
            "Create branch",
            vec![request.branch_name.clone()],
        )),
        MutationOperation::DeleteBranch { request } => Some(branch_scope(
            UndoKind::DeleteBranch,
            "Delete branch",
            vec![request.branch_name.clone()],
        )),
        MutationOperation::RenameBranch { request } => Some(branch_scope(
            UndoKind::RenameBranch,
            "Rename branch",
            vec![request.current_name.clone(), request.new_name.clone()],
        )),
        MutationOperation::CreateTag { request } => {
            Some(tag_scope(UndoKind::CreateTag, "Create tag", request.tag_name.clone()))
        }
        MutationOperation::DeleteTag { name } => {
            Some(tag_scope(UndoKind::DeleteTag, "Delete tag", name.clone()))
        }
        MutationOperation::SaveStash { .. } => Some(stash_scope(UndoKind::StashSave, "Stash")),
        MutationOperation::ApplyStash { .. } => {
            Some(stash_scope(UndoKind::StashApply, "Apply stash"))
        }
        MutationOperation::PopStash { .. } => Some(stash_scope(UndoKind::StashPop, "Pop stash")),
        MutationOperation::DropStash { .. } => Some(stash_scope(UndoKind::StashDrop, "Drop stash")),
        MutationOperation::SwitchWithChanges { .. } => {
            Some(UndoScope { stash: true, ..head_scope(UndoKind::Checkout, "Checkout") })
        }
        MutationOperation::CleanupBranch { candidate, .. } => Some(branch_scope(
            UndoKind::DeleteBranch,
            "Delete branch",
            vec![candidate.branch_name.clone()],
        )),
        MutationOperation::RemoveBranchAndWorktree { request, .. } => Some(branch_scope(
            UndoKind::DeleteBranch,
            "Delete branch",
            vec![request.branch_name.clone()],
        )),
        MutationOperation::FastForwardBranch { request } => {
            Some(branch_scope(UndoKind::Merge, "Fast-forward", vec![request.branch_name.clone()]))
        }
        MutationOperation::CherryPickCommits { .. } => {
            Some(head_scope(UndoKind::CherryPick, "Cherry-pick"))
        }
        MutationOperation::ContinueCherryPick {}
        | MutationOperation::AbortCherryPick {}
        | MutationOperation::SkipCherryPick {}
        | MutationOperation::ForgetSequence {} => Some(continuation_scope()),
        MutationOperation::RevertCommit { .. }
        | MutationOperation::RevertCommitRecoverable { .. }
        | MutationOperation::RevertNoCommit { .. } => Some(head_scope(UndoKind::Revert, "Revert")),
        MutationOperation::ContinueRevert {} | MutationOperation::AbortRevert {} => {
            Some(continuation_scope())
        }
        MutationOperation::HistoryEdit { .. } => {
            Some(head_scope(UndoKind::HistoryEdit, "Edit history"))
        }
        MutationOperation::IntegrateBranches { request }
        | MutationOperation::ContinueBranchIntegrationMerge { request, .. }
        | MutationOperation::ContinueBranchIntegrationRebase { request, .. } => {
            let rebase = request.operation == shared_types::BranchIntegrationOperation::Rebase;
            let branch = if rebase { &request.source_ref } else { &request.target_ref };
            Some(UndoScope {
                head: true,
                ..branch_scope(
                    if rebase { UndoKind::Rebase } else { UndoKind::Merge },
                    branch,
                    vec![branch.trim_start_matches(LOCAL_BRANCH_PREFIX).to_owned()],
                )
            })
        }
        MutationOperation::Undo { .. }
        | MutationOperation::Redo { .. }
        | MutationOperation::SaveWorkingFile { .. }
        | MutationOperation::ApplySuggestion { .. }
        | MutationOperation::IgnoreFile { .. }
        | MutationOperation::WriteProjectConfig { .. }
        | MutationOperation::WriteDependencyBump { .. }
        | MutationOperation::DiscardHunk { .. }
        | MutationOperation::RestorePaths { .. }
        | MutationOperation::RestoreDiscard { .. }
        | MutationOperation::DeleteDiscard { .. }
        | MutationOperation::ApplyPatch { .. }
        | MutationOperation::RevertHunk { .. }
        | MutationOperation::ResolveBranchIntegrationConflicts { .. }
        | MutationOperation::AbortBranchIntegrationMerge { .. }
        | MutationOperation::AbortBranchIntegrationRebase { .. }
        | MutationOperation::AddWorktree { .. }
        | MutationOperation::AddWorktreeFromStart { .. }
        | MutationOperation::AddWorktreeAtRevision { .. }
        | MutationOperation::AddDetachedWorktree { .. }
        | MutationOperation::RemoveWorktree { .. }
        | MutationOperation::RemoveWorktreeRegistration { .. }
        | MutationOperation::WorktreeLock { .. }
        | MutationOperation::RemoveWorktreeWithBranch { .. }
        | MutationOperation::PruneWorktrees { .. }
        | MutationOperation::BundleCreate { .. }
        | MutationOperation::BundleFetch { .. }
        | MutationOperation::SetRef { .. }
        | MutationOperation::DeleteRef { .. }
        | MutationOperation::MergeLocalPullRequest { .. }
        | MutationOperation::PurgeHistory { .. }
        | MutationOperation::UndoHistoryPurge { .. }
        | MutationOperation::FinalizeHistoryPurge { .. }
        | MutationOperation::StageFile { .. }
        | MutationOperation::UnstageFile { .. }
        | MutationOperation::UnstagePaths { .. }
        | MutationOperation::IntentToAddPaths { .. }
        | MutationOperation::StagePathspec { .. }
        | MutationOperation::StageHunk { .. }
        | MutationOperation::UnstageHunk { .. }
        | MutationOperation::SetBranchUpstream { .. }
        | MutationOperation::AddRemote { .. }
        | MutationOperation::RemoveRemote { .. }
        | MutationOperation::RenameRemote { .. }
        | MutationOperation::InitSubmodule { .. }
        | MutationOperation::SyncSubmoduleUrl { .. }
        | MutationOperation::UpdateSubmoduleToRecordedCommit { .. }
        | MutationOperation::RemoveSubmodule { .. }
        | MutationOperation::CheckoutSubmoduleCommit { .. }
        | MutationOperation::AddSubtree { .. }
        | MutationOperation::PullSubtree { .. } => None,
    })
}

pub(crate) fn transport_undo_scope(
    path: &str,
    operation: &TransportOperation,
    environment: GitEnvironmentPolicy,
) -> Option<UndoScope> {
    match try_transport_undo_scope(path, operation, environment) {
        Ok(scope) => scope,
        Err(error) => {
            tracing::warn!(%error, "undo journal scope failed");
            None
        }
    }
}

fn try_transport_undo_scope(
    path: &str,
    operation: &TransportOperation,
    environment: GitEnvironmentPolicy,
) -> Result<Option<UndoScope>, Error> {
    Ok(match operation {
        TransportOperation::Pull { request }
        | TransportOperation::PullAbortingConflicts { request } => {
            let policy = if request.target.is_some() {
                match git_engine::configured_pull_policy(path, None, environment)? {
                    Some(policy) => policy,
                    None => request.policy,
                }
            } else {
                request.policy
            };
            let mut scope = head_scope(UndoKind::Merge, "Pull");
            if policy == shared_types::PullPolicy::Rebase {
                let upstream = request.target.as_ref().map(|target| {
                    format!("refs/remotes/{}/{}", target.remote_name, target.branch_name)
                });
                scope.kind = UndoKind::Rebase;
                scope.branches = git_engine::undo_rebase_branches(path, upstream.as_deref())?;
            }
            Some(scope)
        }
        TransportOperation::Fetch { .. }
        | TransportOperation::UpdateSubmodule { .. }
        | TransportOperation::Push { .. }
        | TransportOperation::PushRefspec { .. }
        | TransportOperation::PushSubtree { .. }
        | TransportOperation::DeleteRemoteBranch { .. }
        | TransportOperation::RemoteTip { .. }
        | TransportOperation::TeamDocumentSync { .. } => None,
    })
}
