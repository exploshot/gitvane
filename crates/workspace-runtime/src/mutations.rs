use crate::jobs::{GitOperationKind, GitScheduler};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, BranchRenameRequest, BranchUpstreamRequest,
    CheckoutOutcome, CheckoutRequest, CommitOutcome, CommitRequest, HunkSelection, JobId,
};
use shared_types::{
    ConflictResolution, PatchApplyOutcome, PatchApplyRequest, RebasePause, RebasePlan,
    RebaseRecovery, WorkingFileSave, WorkingFileSaveRequest,
};
use shared_types::{
    HistoryEdit, RebaseExecution, ResetRequest, RevertRequest, TagCreateOutcome, TagCreateRequest,
};
use shared_types::{
    LocalCheckVerdict, LocalCommitOid, LocalMergeRefusal, LocalMergeStrategy,
    MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest,
};
use shared_types::{
    StashApplyRequest, StashDropRequest, StashEntry, StashListing, StashPopRequest,
    StashSaveRequest,
};
use shared_types::{
    SubtreeAddRequest, SubtreeEntry, SubtreePullRequest, Worktree, WorktreeLockRequest,
    WorktreeRemoveWithBranchRequest, WorktreeState,
};
use std::path::PathBuf;
use std::sync::Arc;

const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const RESULT_MISMATCH: &str = "repository mutation response does not match its operation";
const LOCAL_REVIEW_THREAD_COUNT_OVERFLOW: &str =
    "unresolved local review thread count exceeds this platform";
const LOCAL_PULL_REQUEST_REVISION_EXHAUSTED: &str = "local pull request revision exhausted";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "parameters",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MutationOperation {
    SaveWorkingFile {
        request: WorkingFileSaveRequest,
    },
    IgnoreFile {
        file: String,
    },
    DiscardHunk {
        selection: HunkSelection,
    },
    ApplyPatch {
        request: PatchApplyRequest,
    },
    ExecuteRebase {
        plan: RebasePlan,
    },
    ContinueRebase {
        pause: RebasePause,
    },
    ResolveConflicts {
        resolutions: Vec<ConflictResolution>,
    },
    AbortRebase {
        pause: RebasePause,
    },
    StartMerge {
        revision: String,
        no_ff: bool,
        message: Option<String>,
    },
    ContinueMerge {},
    AbortMerge {},

    AddWorktree {
        name: String,
        worktree_path: String,
        branch_name: String,
    },
    AddWorktreeFromStart {
        name: String,
        worktree_path: String,
        branch_name: String,
        start_point: String,
    },
    RemoveWorktree {
        worktree_path: String,
    },
    WorktreeLock {
        request: WorktreeLockRequest,
    },
    RemoveWorktreeWithBranch {
        request: WorktreeRemoveWithBranchRequest,
    },
    PruneWorktrees {},

    CreateTag {
        request: TagCreateRequest,
    },
    ResetBranch {
        request: ResetRequest,
    },
    RevertCommit {
        request: RevertRequest,
    },
    HistoryEdit {
        edit: HistoryEdit,
    },

    StageFile {
        path: String,
    },
    UnstageFile {
        path: String,
    },
    StageHunk {
        selection: HunkSelection,
    },
    UnstageHunk {
        selection: HunkSelection,
    },
    CreateCommit {
        request: CommitRequest,
    },
    AmendCommit {
        request: CommitRequest,
    },
    Checkout {
        request: CheckoutRequest,
    },
    CreateBranch {
        request: BranchCreateRequest,
    },
    DeleteBranch {
        request: BranchDeleteRequest,
    },
    RenameBranch {
        request: BranchRenameRequest,
    },
    SetBranchUpstream {
        request: BranchUpstreamRequest,
    },

    InitSubmodule {
        submodule_path: String,
    },
    SyncSubmoduleUrl {
        submodule_path: String,
    },
    UpdateSubmoduleToRecordedCommit {
        submodule_path: String,
    },
    RemoveSubmodule {
        submodule_path: String,
    },

    AddSubtree {
        request: SubtreeAddRequest,
    },
    PullSubtree {
        request: SubtreePullRequest,
    },

    SaveStash {
        request: StashSaveRequest,
    },
    ApplyStash {
        request: StashApplyRequest,
    },
    PopStash {
        request: StashPopRequest,
    },
    DropStash {
        request: StashDropRequest,
    },
    MergeLocalPullRequest {
        request: MergeLocalPullRequestRequest,
        checks: LocalCheckVerdict,
        unresolved_threads: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum MutationResult {
    SaveWorkingFile(WorkingFileSave),
    IgnoreFile(()),
    DiscardHunk(()),
    ApplyPatch(PatchApplyOutcome),
    ExecuteRebase(RebaseExecution),
    ContinueRebase(RebaseExecution),
    ResolveConflicts(()),
    AbortRebase(RebaseRecovery),
    StartMerge(shared_types::MergeOutcome),
    ContinueMerge(shared_types::MergeOutcome),
    AbortMerge(shared_types::MergeOutcome),

    AddWorktree(WorktreeState),
    AddWorktreeFromStart(WorktreeState),
    RemoveWorktree(WorktreeState),
    WorktreeLock(WorktreeState),
    RemoveWorktreeWithBranch(WorktreeState),
    PruneWorktrees(Vec<Worktree>),

    CreateTag(TagCreateOutcome),
    ResetBranch(CommitOutcome),
    RevertCommit(CommitOutcome),
    HistoryEdit(RebaseExecution),

    StageFile(()),
    UnstageFile(()),
    StageHunk(()),
    UnstageHunk(()),
    CreateCommit(CommitOutcome),
    AmendCommit(CommitOutcome),
    Checkout(CheckoutOutcome),
    CreateBranch(()),
    DeleteBranch(()),
    RenameBranch(()),
    SetBranchUpstream(()),

    InitSubmodule(()),
    SyncSubmoduleUrl(()),
    UpdateSubmoduleToRecordedCommit(()),
    RemoveSubmodule(()),

    AddSubtree(SubtreeEntry),
    PullSubtree(SubtreeEntry),

    SaveStash(StashEntry),
    ApplyStash(StashListing),
    PopStash(StashListing),
    DropStash(StashListing),
    MergeLocalPullRequest(MergeLocalPullRequestOutcome),
}

impl shared_types::remote_protocol::RpcOperation for MutationOperation {
    fn method(&self) -> shared_types::remote_protocol::RpcMethod {
        shared_types::remote_protocol::RpcMethod::RepositoryMutation
    }
}

impl MutationOperation {
    pub fn command_name(&self) -> &'static str {
        match self {
            Self::SaveWorkingFile { .. } => "save_working_file",
            Self::IgnoreFile { .. } => "ignore_file",
            Self::DiscardHunk { .. } => "discard_hunk",
            Self::ApplyPatch { .. } => "apply_patch",
            Self::ExecuteRebase { .. } => "execute_rebase_plan",
            Self::ContinueRebase { .. } => "continue_rebase_plan",
            Self::ResolveConflicts { .. } => "resolve_merge_conflicts",
            Self::AbortRebase { .. } => "abort_rebase",
            Self::StartMerge { .. } => "start_merge",
            Self::ContinueMerge { .. } => "continue_merge",
            Self::AbortMerge { .. } => "abort_merge",
            Self::AddWorktree { .. } => "add_worktree",
            Self::AddWorktreeFromStart { .. } => "add_worktree_from_start",
            Self::RemoveWorktree { .. } => "remove_worktree",
            Self::WorktreeLock { .. } => "set_worktree_lock",
            Self::RemoveWorktreeWithBranch { .. } => "remove_worktree_with_branch",
            Self::PruneWorktrees { .. } => "prune_worktrees",
            Self::CreateTag { .. } => "create_tag",
            Self::ResetBranch { .. } => "reset_branch",
            Self::RevertCommit { .. } => "revert_commit",
            Self::HistoryEdit { .. } => "apply_history_edit",
            Self::StageFile { .. } => "stage_file",
            Self::UnstageFile { .. } => "unstage_file",
            Self::StageHunk { .. } => "stage_hunk",
            Self::UnstageHunk { .. } => "unstage_hunk",
            Self::CreateCommit { .. } => "create_commit",
            Self::AmendCommit { .. } => "amend_commit",
            Self::Checkout { .. } => "checkout_branch",
            Self::CreateBranch { .. } => "create_branch",
            Self::DeleteBranch { .. } => "delete_branch",
            Self::RenameBranch { .. } => "rename_branch",
            Self::SetBranchUpstream { .. } => "set_branch_upstream",
            Self::InitSubmodule { .. } => "init_submodule",
            Self::SyncSubmoduleUrl { .. } => "sync_submodule_url",
            Self::UpdateSubmoduleToRecordedCommit { .. } => "update_submodule_to_recorded_commit",
            Self::RemoveSubmodule { .. } => "remove_submodule",
            Self::AddSubtree { .. } => "add_subtree",
            Self::PullSubtree { .. } => "pull_subtree",
            Self::SaveStash { .. } => "save_stash",
            Self::ApplyStash { .. } => "apply_stash",
            Self::PopStash { .. } => "pop_stash",
            Self::DropStash { .. } => "drop_stash",
            Self::MergeLocalPullRequest { .. } => "merge_local_pull_request",
        }
    }
}

impl MutationResult {
    pub fn into_save_working_file(self) -> Result<WorkingFileSave, Error> {
        match self {
            Self::SaveWorkingFile(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_ignore_file(self) -> Result<(), Error> {
        match self {
            Self::IgnoreFile(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_discard_hunk(self) -> Result<(), Error> {
        match self {
            Self::DiscardHunk(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_apply_patch(self) -> Result<PatchApplyOutcome, Error> {
        match self {
            Self::ApplyPatch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_execute_rebase_plan(self) -> Result<RebaseExecution, Error> {
        match self {
            Self::ExecuteRebase(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_continue_rebase_plan(self) -> Result<RebaseExecution, Error> {
        match self {
            Self::ContinueRebase(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_resolve_merge_conflicts(self) -> Result<(), Error> {
        match self {
            Self::ResolveConflicts(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_abort_rebase(self) -> Result<RebaseRecovery, Error> {
        match self {
            Self::AbortRebase(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_add_worktree(self) -> Result<WorktreeState, Error> {
        match self {
            Self::AddWorktree(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_remove_worktree(self) -> Result<WorktreeState, Error> {
        match self {
            Self::RemoveWorktree(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_set_worktree_lock(self) -> Result<WorktreeState, Error> {
        match self {
            Self::WorktreeLock(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_remove_worktree_with_branch(self) -> Result<WorktreeState, Error> {
        match self {
            Self::RemoveWorktreeWithBranch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_prune_worktrees(self) -> Result<Vec<Worktree>, Error> {
        match self {
            Self::PruneWorktrees(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_create_tag(self) -> Result<TagCreateOutcome, Error> {
        match self {
            Self::CreateTag(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_reset_branch(self) -> Result<CommitOutcome, Error> {
        match self {
            Self::ResetBranch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_revert_commit(self) -> Result<CommitOutcome, Error> {
        match self {
            Self::RevertCommit(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_apply_history_edit(self) -> Result<RebaseExecution, Error> {
        match self {
            Self::HistoryEdit(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn into_merge_local_pull_request(self) -> Result<MergeLocalPullRequestOutcome, Error> {
        match self {
            Self::MergeLocalPullRequest(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }

    pub fn matches(&self, operation: &MutationOperation) -> bool {
        matches!(
            (self, operation),
            (Self::SaveWorkingFile(_), MutationOperation::SaveWorkingFile { .. })
                | (Self::IgnoreFile(_), MutationOperation::IgnoreFile { .. })
                | (Self::DiscardHunk(_), MutationOperation::DiscardHunk { .. })
                | (Self::ApplyPatch(_), MutationOperation::ApplyPatch { .. })
                | (Self::ExecuteRebase(_), MutationOperation::ExecuteRebase { .. })
                | (Self::ContinueRebase(_), MutationOperation::ContinueRebase { .. })
                | (Self::ResolveConflicts(_), MutationOperation::ResolveConflicts { .. })
                | (Self::AbortRebase(_), MutationOperation::AbortRebase { .. })
                | (Self::StartMerge(_), MutationOperation::StartMerge { .. })
                | (Self::ContinueMerge(_), MutationOperation::ContinueMerge { .. })
                | (Self::AbortMerge(_), MutationOperation::AbortMerge { .. })
                | (Self::AddWorktree(_), MutationOperation::AddWorktree { .. })
                | (Self::AddWorktreeFromStart(_), MutationOperation::AddWorktreeFromStart { .. })
                | (Self::RemoveWorktree(_), MutationOperation::RemoveWorktree { .. })
                | (Self::WorktreeLock(_), MutationOperation::WorktreeLock { .. })
                | (
                    Self::RemoveWorktreeWithBranch(_),
                    MutationOperation::RemoveWorktreeWithBranch { .. }
                )
                | (Self::PruneWorktrees(_), MutationOperation::PruneWorktrees { .. })
                | (Self::CreateTag(_), MutationOperation::CreateTag { .. })
                | (Self::ResetBranch(_), MutationOperation::ResetBranch { .. })
                | (Self::RevertCommit(_), MutationOperation::RevertCommit { .. })
                | (Self::HistoryEdit(_), MutationOperation::HistoryEdit { .. })
                | (Self::StageFile(_), MutationOperation::StageFile { .. })
                | (Self::UnstageFile(_), MutationOperation::UnstageFile { .. })
                | (Self::StageHunk(_), MutationOperation::StageHunk { .. })
                | (Self::UnstageHunk(_), MutationOperation::UnstageHunk { .. })
                | (Self::CreateCommit(_), MutationOperation::CreateCommit { .. })
                | (Self::AmendCommit(_), MutationOperation::AmendCommit { .. })
                | (Self::Checkout(_), MutationOperation::Checkout { .. })
                | (Self::CreateBranch(_), MutationOperation::CreateBranch { .. })
                | (Self::DeleteBranch(_), MutationOperation::DeleteBranch { .. })
                | (Self::RenameBranch(_), MutationOperation::RenameBranch { .. })
                | (Self::SetBranchUpstream(_), MutationOperation::SetBranchUpstream { .. })
                | (Self::InitSubmodule(_), MutationOperation::InitSubmodule { .. })
                | (Self::SyncSubmoduleUrl(_), MutationOperation::SyncSubmoduleUrl { .. })
                | (
                    Self::UpdateSubmoduleToRecordedCommit(_),
                    MutationOperation::UpdateSubmoduleToRecordedCommit { .. },
                )
                | (Self::RemoveSubmodule(_), MutationOperation::RemoveSubmodule { .. })
                | (Self::AddSubtree(_), MutationOperation::AddSubtree { .. })
                | (Self::PullSubtree(_), MutationOperation::PullSubtree { .. })
                | (Self::SaveStash(_), MutationOperation::SaveStash { .. })
                | (Self::ApplyStash(_), MutationOperation::ApplyStash { .. })
                | (Self::PopStash(_), MutationOperation::PopStash { .. })
                | (Self::DropStash(_), MutationOperation::DropStash { .. })
                | (Self::MergeLocalPullRequest(_), MutationOperation::MergeLocalPullRequest { .. },)
        )
    }
    pub fn into_stage_file(self) -> Result<(), Error> {
        match self {
            Self::StageFile(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_unstage_file(self) -> Result<(), Error> {
        match self {
            Self::UnstageFile(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_stage_hunk(self) -> Result<(), Error> {
        match self {
            Self::StageHunk(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_unstage_hunk(self) -> Result<(), Error> {
        match self {
            Self::UnstageHunk(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_create_commit(self) -> Result<CommitOutcome, Error> {
        match self {
            Self::CreateCommit(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_amend_commit(self) -> Result<CommitOutcome, Error> {
        match self {
            Self::AmendCommit(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_checkout_branch(self) -> Result<CheckoutOutcome, Error> {
        match self {
            Self::Checkout(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_create_branch(self) -> Result<(), Error> {
        match self {
            Self::CreateBranch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_delete_branch(self) -> Result<(), Error> {
        match self {
            Self::DeleteBranch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_set_branch_upstream(self) -> Result<(), Error> {
        match self {
            Self::SetBranchUpstream(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_rename_branch(self) -> Result<(), Error> {
        match self {
            Self::RenameBranch(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_init_submodule(self) -> Result<(), Error> {
        match self {
            Self::InitSubmodule(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_sync_submodule_url(self) -> Result<(), Error> {
        match self {
            Self::SyncSubmoduleUrl(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_update_submodule_to_recorded_commit(self) -> Result<(), Error> {
        match self {
            Self::UpdateSubmoduleToRecordedCommit(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_remove_submodule(self) -> Result<(), Error> {
        match self {
            Self::RemoveSubmodule(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_add_subtree(self) -> Result<SubtreeEntry, Error> {
        match self {
            Self::AddSubtree(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_pull_subtree(self) -> Result<SubtreeEntry, Error> {
        match self {
            Self::PullSubtree(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_save_stash(self) -> Result<StashEntry, Error> {
        match self {
            Self::SaveStash(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_apply_stash(self) -> Result<StashListing, Error> {
        match self {
            Self::ApplyStash(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_pop_stash(self) -> Result<StashListing, Error> {
        match self {
            Self::PopStash(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
    pub fn into_drop_stash(self) -> Result<StashListing, Error> {
        match self {
            Self::DropStash(value) => Ok(value),
            _ => Err(Error::Validation { reason: RESULT_MISMATCH.to_string() }),
        }
    }
}

pub type MutationPublicationCheckpoint<'a> = dyn Fn() -> Result<(), Error> + 'a;
pub type MutationPublicationOperation<'operation> = dyn for<'checkpoint> FnMut(
        &'checkpoint MutationPublicationCheckpoint<'checkpoint>,
    ) -> Result<(), Error>
    + 'operation;

pub trait MutationGuard: Send {
    fn checkpoint(&self) -> Result<(), Error>;
    fn execute_with_publication(
        self: Box<Self>,
        operation: &mut MutationPublicationOperation<'_>,
    ) -> Result<(), Error>;
}
pub trait MutationAdmission: Send + Sync {
    fn acquire(&self, admission: Arc<RepositoryAdmission>)
        -> Result<Box<dyn MutationGuard>, Error>;
}

// Backend entry requiring the same lease authority used to own worker processes.
pub async fn execute_guarded_mutation(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: MutationOperation,
    job: Option<JobId>,
    gate: Arc<dyn MutationAdmission>,
) -> Result<MutationResult, Error> {
    let admission = Arc::new(scope.admit(&path)?);
    let admission_scope = Arc::clone(&scope);
    let admitted = Arc::clone(&admission);
    scheduler
        .run(GitOperationKind::Read, None, None, move |_| {
            admission_scope.validate_repository_admission(&admitted)?;
            Ok(())
        })
        .await?;
    execute_admitted_guarded_mutation(scope, scheduler, admission, operation, job, gate, || Ok(()))
        .await
}

pub async fn execute_admitted_guarded_mutation<F>(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    admission: Arc<RepositoryAdmission>,
    operation: MutationOperation,
    job: Option<JobId>,
    gate: Arc<dyn MutationAdmission>,
    external_checkpoint: F,
) -> Result<MutationResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
{
    let common = admission.common().to_path_buf();
    scheduler
        .run(GitOperationKind::Mutation, Some(common), job, move |context| {
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            external_checkpoint()?;
            let guard = gate.acquire(Arc::clone(&admission))?;
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_string() })?;
            let mut result = None;
            guard.execute_with_publication(&mut |publication| {
                let checkpoint = || {
                    scope.validate_repository_admission(&admission)?;
                    context.checkpoint()?;
                    external_checkpoint()?;
                    publication()
                };
                result = Some(dispatch_mutation(path, operation.clone(), &checkpoint)?);
                Ok(())
            })?;
            result.ok_or_else(|| Error::Validation {
                reason: "mutation publication returned no result".to_owned(),
            })
        })
        .await
}

fn dispatch_mutation(
    path: &str,
    operation: MutationOperation,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<MutationResult, Error> {
    checkpoint()?;
    match operation {
        MutationOperation::SaveWorkingFile { request } => {
            git_engine::save_working_file(path, &request).map(MutationResult::SaveWorkingFile)
        }
        MutationOperation::IgnoreFile { file } => {
            git_engine::ignore_file(path, &file).map(MutationResult::IgnoreFile)
        }
        MutationOperation::DiscardHunk { selection } => {
            git_engine::discard_hunk(path, &selection).map(MutationResult::DiscardHunk)
        }
        MutationOperation::ApplyPatch { request } => {
            git_engine::apply_patch(path, request).map(MutationResult::ApplyPatch)
        }
        MutationOperation::ExecuteRebase { plan } => {
            git_engine::execute_rebase_plan(path, plan).map(MutationResult::ExecuteRebase)
        }
        MutationOperation::ContinueRebase { pause } => {
            git_engine::continue_rebase_plan(path, pause).map(MutationResult::ContinueRebase)
        }
        MutationOperation::ResolveConflicts { resolutions } => {
            git_engine::resolve_merge_conflicts(path, &resolutions)
                .map(MutationResult::ResolveConflicts)
        }
        MutationOperation::AbortRebase { pause } => {
            git_engine::abort_rebase(path, pause).map(MutationResult::AbortRebase)
        }
        MutationOperation::StartMerge { revision, no_ff, message } => {
            git_engine::start_merge(path, &revision, no_ff, message.as_deref())
                .map(MutationResult::StartMerge)
        }
        MutationOperation::ContinueMerge {} => {
            git_engine::continue_merge(path).map(MutationResult::ContinueMerge)
        }
        MutationOperation::AbortMerge {} => {
            git_engine::abort_merge(path).map(MutationResult::AbortMerge)
        }

        MutationOperation::AddWorktree { name, worktree_path, branch_name } => {
            git_engine::add_worktree(path, &name, &worktree_path, &branch_name)
                .map(MutationResult::AddWorktree)
        }
        MutationOperation::AddWorktreeFromStart {
            name,
            worktree_path,
            branch_name,
            start_point,
        } => git_engine::add_worktree_from_start(
            path,
            &name,
            &worktree_path,
            &branch_name,
            &start_point,
        )
        .map(MutationResult::AddWorktreeFromStart),
        MutationOperation::RemoveWorktree { worktree_path } => {
            git_engine::remove_worktree(path, &worktree_path).map(MutationResult::RemoveWorktree)
        }
        MutationOperation::WorktreeLock { request } => {
            git_engine::set_worktree_lock(path, &request).map(MutationResult::WorktreeLock)
        }
        MutationOperation::RemoveWorktreeWithBranch { request } => {
            git_engine::remove_worktree_with_branch(path, &request)
                .map(MutationResult::RemoveWorktreeWithBranch)
        }
        MutationOperation::PruneWorktrees {} => {
            git_engine::prune_worktrees(path).map(MutationResult::PruneWorktrees)
        }

        MutationOperation::CreateTag { request } => {
            git_engine::create_tag(path, &request).map(MutationResult::CreateTag)
        }
        MutationOperation::ResetBranch { request } => {
            git_engine::reset_branch(path, &request).map(MutationResult::ResetBranch)
        }
        MutationOperation::RevertCommit { request } => {
            git_engine::revert_commit(path, &request).map(MutationResult::RevertCommit)
        }
        MutationOperation::HistoryEdit { edit } => {
            git_engine::apply_history_edit(path, &edit).map(MutationResult::HistoryEdit)
        }

        MutationOperation::StageFile { path: file } => git_engine::stage_file_with_retry(
            path,
            &file,
            &mut git_engine::SystemIndexLockWait,
            checkpoint,
        )
        .map(MutationResult::StageFile),
        MutationOperation::UnstageFile { path: file } => git_engine::unstage_file_with_retry(
            path,
            &file,
            &mut git_engine::SystemIndexLockWait,
            checkpoint,
        )
        .map(MutationResult::UnstageFile),
        MutationOperation::StageHunk { selection } => {
            git_engine::stage_hunk(path, &selection).map(MutationResult::StageHunk)
        }
        MutationOperation::UnstageHunk { selection } => {
            git_engine::unstage_hunk(path, &selection).map(MutationResult::UnstageHunk)
        }
        MutationOperation::CreateCommit { request } => {
            git_engine::create_commit(path, &request).map(MutationResult::CreateCommit)
        }
        MutationOperation::AmendCommit { request } => {
            git_engine::amend_commit(path, &request).map(MutationResult::AmendCommit)
        }
        MutationOperation::Checkout { request } => {
            git_engine::checkout_branch(path, &request).map(MutationResult::Checkout)
        }
        MutationOperation::CreateBranch { request } => {
            git_engine::create_branch(path, &request).map(MutationResult::CreateBranch)
        }
        MutationOperation::DeleteBranch { request } => {
            git_engine::delete_branch(path, &request, false).map(MutationResult::DeleteBranch)
        }
        MutationOperation::SetBranchUpstream { request } => {
            git_engine::set_branch_upstream(path, &request).map(MutationResult::SetBranchUpstream)
        }
        MutationOperation::RenameBranch { request } => {
            git_engine::rename_branch(path, &request).map(MutationResult::RenameBranch)
        }
        MutationOperation::InitSubmodule { submodule_path } => {
            git_engine::init_submodule(path, &submodule_path).map(MutationResult::InitSubmodule)
        }
        MutationOperation::SyncSubmoduleUrl { submodule_path } => {
            git_engine::sync_submodule_url(path, &submodule_path)
                .map(MutationResult::SyncSubmoduleUrl)
        }
        MutationOperation::UpdateSubmoduleToRecordedCommit { submodule_path } => {
            git_engine::update_submodule_to_recorded_commit(path, &submodule_path)
                .map(MutationResult::UpdateSubmoduleToRecordedCommit)
        }
        MutationOperation::RemoveSubmodule { submodule_path } => {
            git_engine::remove_submodule(path, &submodule_path).map(MutationResult::RemoveSubmodule)
        }
        MutationOperation::AddSubtree { request } => git_engine::add_subtree(
            path,
            &request.prefix,
            &request.remote_url,
            &request.git_ref,
            request.squash,
        )
        .map(MutationResult::AddSubtree),
        MutationOperation::PullSubtree { request } => git_engine::pull_subtree(
            path,
            &request.prefix,
            &request.remote_url,
            &request.git_ref,
            request.squash,
        )
        .map(MutationResult::PullSubtree),
        MutationOperation::SaveStash { request } => {
            git_engine::save_stash(path, &request).map(MutationResult::SaveStash)
        }
        MutationOperation::ApplyStash { request } => {
            git_engine::apply_stash(path, &request).map(MutationResult::ApplyStash)
        }
        MutationOperation::PopStash { request } => {
            git_engine::pop_stash(path, &request).map(MutationResult::PopStash)
        }
        MutationOperation::DropStash { request } => {
            git_engine::drop_stash(path, &request).map(MutationResult::DropStash)
        }
        MutationOperation::MergeLocalPullRequest { request, checks, unresolved_threads } => {
            merge_local_pull_request_mutation(path, request, checks, unresolved_threads)
        }
    }
}

fn merge_local_pull_request_mutation(
    path: &str,
    request: MergeLocalPullRequestRequest,
    checks: LocalCheckVerdict,
    unresolved_threads: u64,
) -> Result<MutationResult, Error> {
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    let strategy = match request.strategy {
        LocalMergeStrategy::Merge => git_engine::LocalMergeStrategy::Merge,
        LocalMergeStrategy::Squash => git_engine::LocalMergeStrategy::Squash,
    };
    let engine_request = git_engine::MergeLocalPullRequestRequest {
        id,
        strategy,
        expected_head_oid: request.expected_head_oid.as_str().to_owned(),
        expected_base_oid: request.expected_base_oid.as_str().to_owned(),
        target_branch: request.target_branch,
        squash_message: request.squash_message,
    };
    let checks = match checks {
        LocalCheckVerdict::Green => git_engine::LocalCheckVerdict::Green,
        LocalCheckVerdict::Red { failed } => git_engine::LocalCheckVerdict::Red { failed },
        LocalCheckVerdict::NotRun => git_engine::LocalCheckVerdict::NotRun,
    };
    let unresolved_threads = usize::try_from(unresolved_threads)
        .map_err(|_| Error::Validation { reason: LOCAL_REVIEW_THREAD_COUNT_OVERFLOW.to_owned() })?;
    let gate = git_engine::LocalMergeGate { checks, unresolved_threads };
    let outcome = git_engine::merge_local_pull_request(path, &engine_request, &gate)?;
    Ok(MutationResult::MergeLocalPullRequest(merge_outcome(outcome)))
}

fn merge_outcome(value: git_engine::MergeLocalPullRequestOutcome) -> MergeLocalPullRequestOutcome {
    match value {
        git_engine::MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch } => {
            MergeLocalPullRequestOutcome::Merged {
                merge_oid: LocalCommitOid::new(merge_oid),
                target_branch,
            }
        }
        git_engine::MergeLocalPullRequestOutcome::Refused(reason) => {
            MergeLocalPullRequestOutcome::Refused { reason: merge_refusal(reason) }
        }
    }
}

fn merge_refusal(value: git_engine::LocalMergeRefusal) -> LocalMergeRefusal {
    match value {
        git_engine::LocalMergeRefusal::ChecksRed { failed } => {
            LocalMergeRefusal::ChecksRed { failed }
        }
        git_engine::LocalMergeRefusal::ChecksNotRun => LocalMergeRefusal::ChecksNotRun,
        git_engine::LocalMergeRefusal::UnresolvedThreads { count } => {
            LocalMergeRefusal::UnresolvedThreads { count: count as u64 }
        }
        git_engine::LocalMergeRefusal::Missing => LocalMergeRefusal::Missing,
        git_engine::LocalMergeRefusal::NotOpen => LocalMergeRefusal::NotOpen,
        git_engine::LocalMergeRefusal::HeadChanged { expected, observed } => {
            LocalMergeRefusal::HeadChanged {
                expected: LocalCommitOid::new(expected),
                observed: LocalCommitOid::new(observed),
            }
        }
        git_engine::LocalMergeRefusal::BaseChanged { expected, observed } => {
            LocalMergeRefusal::BaseChanged {
                expected: LocalCommitOid::new(expected),
                observed: LocalCommitOid::new(observed),
            }
        }
        git_engine::LocalMergeRefusal::TargetMoved { expected, observed } => {
            LocalMergeRefusal::TargetMoved {
                expected: LocalCommitOid::new(expected),
                observed: observed.map(LocalCommitOid::new),
            }
        }
        git_engine::LocalMergeRefusal::Conflicts { paths, truncated } => {
            LocalMergeRefusal::Conflicts { paths, truncated }
        }
        git_engine::LocalMergeRefusal::DirtyTargetWorktree { path } => {
            LocalMergeRefusal::DirtyTargetWorktree { path }
        }
        git_engine::LocalMergeRefusal::Busy => LocalMergeRefusal::Busy,
        git_engine::LocalMergeRefusal::Corrupt { cause } => LocalMergeRefusal::Corrupt { cause },
        git_engine::LocalMergeRefusal::RevisionExhausted => {
            LocalMergeRefusal::Corrupt { cause: LOCAL_PULL_REQUEST_REVISION_EXHAUSTED.to_owned() }
        }
    }
}
