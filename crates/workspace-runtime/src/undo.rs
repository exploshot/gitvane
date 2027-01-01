use engine_git::{GitEnvironmentPolicy, PendingUndo, UndoScope};
use shared_errors::{Error, UndoRejection};
use shared_types::{MergeCleanupRecoveryOutcome, ResetMode, StagedPathStatus, UndoKind};

use crate::mutations::{MutationOperation, MutationResult};
use crate::transport::TransportOperation;

const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const LABEL_CHARACTERS: usize = 72;
const SHORT_OID_CHARACTERS: usize = 8;
const NO_LABEL: &str = "";

pub(crate) fn begin(
    path: &str,
    scope: UndoScope,
    environment: GitEnvironmentPolicy,
) -> Option<PendingUndo> {
    match engine_git::begin_undo(path, scope, environment) {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(%error, "undo journal begin failed");
            None
        }
    }
}

pub(crate) fn finish(path: &str, pending: PendingUndo, environment: GitEnvironmentPolicy) {
    if let Err(error) = engine_git::finish_undo(path, pending, environment) {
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

// a branch deletion needs a recorded undo step.
pub(crate) fn journalled_mutation(
    path: &str,
    scope: Option<UndoScope>,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<MutationResult, Error>,
) -> Result<Journalled, Error> {
    let scope = match scope {
        Some(scope) if scope.kind == UndoKind::DeleteBranch => scope,
        scope => {
            let pending = scope.and_then(|scope| begin(path, scope, environment));
            let outcome = run();
            if let Some(mut pending) = pending {
                if let Ok(MutationResult::ResetBranch(reset)) = &outcome {
                    pending.record_discard(&reset.discard);
                }
                finish(path, pending, environment);
            }
            return outcome.map(|result| (result, None));
        }
    };
    let pending = engine_git::begin_undo(path, scope, environment).map_err(|error| {
        Error::Undo { reason: UndoRejection::DeletionNotRecordable { detail: error.to_string() } }
    })?;
    let Some(pending) = pending else {
        return run().map(|result| (result, None));
    };
    let deleted = pending.first_branch_tip();
    let outcome = run();
    let finished = engine_git::finish_undo(path, pending, environment)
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
    repository: &str,
    result: &mut MutationResult,
    missing: UndoRejection,
) -> Result<(), Error> {
    let recovery = match &missing {
        UndoRejection::DeletedWithoutUndo { branch, tip } => {
            result.cleanup_recovery_mut().map(|slot| {
                (
                    slot,
                    branch.clone(),
                    [
                        "gv",
                        "--repo",
                        repository,
                        "branch",
                        "create",
                        branch.as_str(),
                        "--start",
                        tip.as_str(),
                    ]
                    .map(str::to_owned),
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
    branch_scope(UndoKind::Merge, name, vec![name.to_owned()])
}

fn scope(kind: UndoKind, label: &str) -> UndoScope {
    UndoScope {
        kind,
        label: label.trim_start_matches(LOCAL_BRANCH_PREFIX).to_owned(),
        head: false,
        branches: Vec::new(),
        tags: Vec::new(),
        stash: false,
        continuation: false,
    }
}

fn subject(message: &str) -> String {
    message.trim_start().lines().take(1).flat_map(str::chars).take(LABEL_CHARACTERS).collect()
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
    UndoScope { continuation: true, ..scope(UndoKind::Rebase, NO_LABEL) }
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
        MutationOperation::CreateCommit { request } => {
            Some(head_scope(UndoKind::Commit, &subject(&request.message)))
        }
        MutationOperation::AmendCommit { request, .. } if request.message.is_empty() => {
            engine_git::head_commit_message(path)?
                .map(|kept| head_scope(UndoKind::Amend, &subject(&kept)))
        }
        MutationOperation::AmendCommit { request, .. } => {
            Some(head_scope(UndoKind::Amend, &subject(&request.message)))
        }
        MutationOperation::ResetBranch { request } => {
            let kind = match request.mode {
                ResetMode::Soft => UndoKind::ResetSoft,
                ResetMode::Mixed => UndoKind::ResetMixed,
                ResetMode::Hard => UndoKind::ResetHard,
            };
            Some(head_scope(kind, &request.branch_name))
        }
        MutationOperation::StartMerge { revision, .. } => {
            Some(head_scope(UndoKind::Merge, revision))
        }
        MutationOperation::ContinueMerge { .. } | MutationOperation::AbortMerge { .. } => {
            Some(continuation_scope())
        }
        MutationOperation::ExecuteRebase { .. } | MutationOperation::ContinueRebase { .. } => {
            Some(head_scope(UndoKind::Rebase, NO_LABEL))
        }
        MutationOperation::RunNativeRebase { upstream_oid, .. } => Some(UndoScope {
            branches: engine_git::undo_rebase_branches(path, Some(upstream_oid))?,
            ..head_scope(UndoKind::Rebase, NO_LABEL)
        }),
        MutationOperation::ContinueNativeRebase { .. }
        | MutationOperation::SkipNativeRebase {}
        | MutationOperation::AbortNativeRebase { .. }
        | MutationOperation::AbortRebase { .. }
        | MutationOperation::ResolveConflicts { .. } => Some(continuation_scope()),
        MutationOperation::Checkout { request } => {
            Some(head_scope(UndoKind::Checkout, &request.target))
        }
        MutationOperation::CheckoutCommit { commit_oid } => {
            let label: String = commit_oid.chars().take(SHORT_OID_CHARACTERS).collect();
            Some(head_scope(UndoKind::Checkout, &label))
        }
        MutationOperation::CreateBranch { request } => Some(branch_scope(
            UndoKind::CreateBranch,
            &request.branch_name,
            vec![request.branch_name.clone()],
        )),
        MutationOperation::DeleteBranch { request } => Some(branch_scope(
            UndoKind::DeleteBranch,
            &request.branch_name,
            vec![request.branch_name.clone()],
        )),
        MutationOperation::RenameBranch { request } => Some(branch_scope(
            UndoKind::RenameBranch,
            &format!("{} → {}", request.current_name, request.new_name),
            vec![request.current_name.clone(), request.new_name.clone()],
        )),
        MutationOperation::CreateTag { request } => {
            Some(tag_scope(UndoKind::CreateTag, &request.tag_name, request.tag_name.clone()))
        }
        MutationOperation::DeleteTag { name } => {
            Some(tag_scope(UndoKind::DeleteTag, name, name.clone()))
        }
        MutationOperation::SaveStash { request } => {
            let label: String = request.message.iter().map(|message| subject(message)).collect();
            Some(stash_scope(UndoKind::StashSave, &label))
        }
        MutationOperation::ApplyStash { .. } => Some(stash_scope(UndoKind::StashApply, NO_LABEL)),
        MutationOperation::PopStash { .. } => Some(stash_scope(UndoKind::StashPop, NO_LABEL)),
        MutationOperation::DropStash { .. } => Some(stash_scope(UndoKind::StashDrop, NO_LABEL)),
        MutationOperation::KeepConflictMarkers { operation } => try_undo_scope(path, operation)?,
        MutationOperation::MergeWithChanges { operation, .. } => {
            try_undo_scope(path, operation)?.map(|scope| UndoScope { stash: true, ..scope })
        }
        MutationOperation::SwitchWithChanges { request } => {
            Some(UndoScope { stash: true, ..head_scope(UndoKind::Checkout, &request.target) })
        }
        MutationOperation::CleanupBranch { candidate, .. } => Some(branch_scope(
            UndoKind::DeleteBranch,
            &candidate.branch_name,
            vec![candidate.branch_name.clone()],
        )),
        MutationOperation::RemoveBranchAndWorktree { request, .. } => Some(branch_scope(
            UndoKind::DeleteBranch,
            &request.branch_name,
            vec![request.branch_name.clone()],
        )),
        MutationOperation::RemoveWorktreeWithBranch { request, .. } => Some(branch_scope(
            UndoKind::DeleteBranch,
            &request.branch_name,
            vec![request.branch_name.clone()],
        )),
        MutationOperation::PromoteBranch { request } => {
            let branch = request.target_ref.trim_start_matches(LOCAL_BRANCH_PREFIX).to_owned();
            Some(branch_scope(UndoKind::Merge, &branch, vec![branch.clone()]))
        }
        MutationOperation::FastForwardBranch { request } => Some(branch_scope(
            UndoKind::Merge,
            &request.branch_name,
            vec![request.branch_name.clone()],
        )),
        MutationOperation::CherryPickCommits { .. } => {
            Some(head_scope(UndoKind::CherryPick, NO_LABEL))
        }
        MutationOperation::ContinueCherryPick {}
        | MutationOperation::AbortCherryPick {}
        | MutationOperation::SkipCherryPick {}
        | MutationOperation::ForgetSequence {} => Some(continuation_scope()),
        MutationOperation::RevertCommit { .. }
        | MutationOperation::RevertCommitRecoverable { .. }
        | MutationOperation::RevertNoCommit { .. } => Some(head_scope(UndoKind::Revert, NO_LABEL)),
        MutationOperation::ContinueRevert {} | MutationOperation::AbortRevert {} => {
            Some(continuation_scope())
        }
        MutationOperation::HistoryEdit { .. } => Some(head_scope(UndoKind::HistoryEdit, NO_LABEL)),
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
        MutationOperation::CreateSplitCommits { .. }
        | MutationOperation::EditCommit { .. }
        | MutationOperation::StoreLfsObject { .. }
        | MutationOperation::FillLfsPointers {}
        | MutationOperation::Undo { .. }
        | MutationOperation::Redo { .. }
        | MutationOperation::SaveWorkingFile { .. }
        | MutationOperation::ApplySuggestion { .. }
        | MutationOperation::IgnoreFile { .. }
        | MutationOperation::IgnorePaths { .. }
        | MutationOperation::WriteProjectConfig { .. }
        | MutationOperation::WriteDependencyBump { .. }
        | MutationOperation::DiscardHunk { .. }
        | MutationOperation::RestorePaths { .. }
        | MutationOperation::RestoreDiscard { .. }
        | MutationOperation::DeleteDiscard { .. }
        | MutationOperation::ApplyPatch { .. }
        | MutationOperation::RevertHunk { .. }
        | MutationOperation::RevertFile { .. }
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
        | MutationOperation::PruneWorktrees { .. }
        | MutationOperation::StartBisect { .. }
        | MutationOperation::StepBisect { .. }
        | MutationOperation::StopBisect { .. }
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
        | MutationOperation::PreparePullRequestBranch { .. }
        | MutationOperation::AddRemote { .. }
        | MutationOperation::RemoveRemote { .. }
        | MutationOperation::RenameRemote { .. }
        | MutationOperation::SetRemoteUrl { .. }
        | MutationOperation::InitSubmodule { .. }
        | MutationOperation::SyncSubmoduleUrl { .. }
        | MutationOperation::SetSubmoduleUrl { .. }
        | MutationOperation::UpdateSubmoduleToRecordedCommit { .. }
        | MutationOperation::RemoveSubmodule { .. }
        | MutationOperation::CheckoutSubmoduleCommit { .. }
        | MutationOperation::ClearIndexMarks { .. } => None,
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
        | TransportOperation::PullAbortingConflicts { request }
        | TransportOperation::PullWithChanges { request, .. } => {
            let policy = if request.target.is_some() {
                match engine_git::configured_pull_policy(path, None, environment)? {
                    Some(policy) => policy,
                    None => request.policy,
                }
            } else {
                request.policy
            };
            let label: String = request
                .target
                .iter()
                .map(|target| format!("{}/{}", target.remote_name, target.branch_name))
                .collect();
            let mut scope = head_scope(UndoKind::Merge, &label);
            scope.stash |= matches!(operation, TransportOperation::PullWithChanges { .. });
            if policy == shared_types::PullPolicy::Rebase {
                let upstream = request.target.as_ref().map(|target| {
                    format!("refs/remotes/{}/{}", target.remote_name, target.branch_name)
                });
                scope.kind = UndoKind::Rebase;
                scope.branches = engine_git::undo_rebase_branches(path, upstream.as_deref())?;
            }
            Some(scope)
        }
        TransportOperation::Fetch { .. }
        | TransportOperation::Unshallow { .. }
        | TransportOperation::FetchMissing { .. }
        | TransportOperation::UpdateSubmodule { .. }
        | TransportOperation::AddSubmodule { .. }
        | TransportOperation::Push { .. }
        | TransportOperation::PushRefspec { .. }
        | TransportOperation::PushSubtree { .. }
        | TransportOperation::AddSubtree { .. }
        | TransportOperation::PullSubtree { .. }
        | TransportOperation::DeleteRemoteBranch { .. }
        | TransportOperation::RemoteTip { .. }
        | TransportOperation::RemoteRefs { .. }
        | TransportOperation::TeamDocumentSync { .. } => None,
    })
}
