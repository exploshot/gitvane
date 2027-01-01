use crate::jobs::{GitScheduler, MutationInterruption, named_job_for_request};
use crate::local_review_quality::corruption_cause;
use crate::lore_write::{self, LoreMutation};
use crate::repository_scope::{
    RepositoryAdmission, RepositoryScope, admit_and_validate_scheduled_repository,
};
use dependency_insights::config_export::CONFIG_PATHS;
pub use engine_git::WorktreePlacement;
use engine_git::{GitEnvironmentPolicy, StagePathspecOutcome, WorktreePruneResult};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::RebaseStepMessage;
use shared_types::WorkingTreeStatus;
use shared_types::history_purge::{PurgeFinalized, PurgeReport, PurgeRequest};
use shared_types::{
    AmendedAuthor, BranchCreateRequest, BranchDeleteRequest, BranchFastForwardOutcome,
    BranchFastForwardRequest, BranchRemovalOutcome, BranchRemovalRequest, BranchRenameRequest,
    BranchUpstreamRequest, CheckoutOutcome, CheckoutRequest, CherryPickOutcome, CommitOutcome,
    CommitRequest, DiffTarget, HunkSelection, JobId,
};
use shared_types::{BranchIntegrationOutcome, BranchIntegrationRequest};
use shared_types::{
    BundleCreateRequest, BundleFetchRequest, BundleReport, HistoryEdit, RebaseExecution,
    RefDeleteRequest, RefSetRequest, RefWriteOutcome, ResetOutcome, ResetRequest, RevertRequest,
    TagCreateOutcome, TagCreateRequest,
};
use shared_types::{
    ConflictResolution, DependencyBumpPlan, PatchApplyOutcome, PatchApplyRequest, ProjectFileWrite,
    RebasePause, RebasePlan, RebaseRecovery, SuggestionApplyRequest, WorkingFileSave,
    WorkingFileSaveRequest,
};
use shared_types::{DiscardCaptureOutcome, DiscardRestoreOutcome};
use shared_types::{
    LocalCheckVerdict, LocalCommitOid, LocalMergeRefusal, LocalMergeStrategy,
    LocalReviewUnreadableCause, MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest,
};
use shared_types::{
    StashApplyRequest, StashDropRequest, StashEntry, StashListing, StashPopRequest,
    StashSaveRequest,
};
use shared_types::{SwitchWithChangesOutcome, SwitchWithChangesRequest};
use shared_types::{WorktreeLockRequest, WorktreeRemoveWithBranchRequest, WorktreeState};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::oneshot::{self, error::TryRecvError};

const EDIT_ONLY_IN_JUJUTSU: &str = "editing a commit in place needs a Jujutsu repository";
const HEAD_MOVED_SINCE_ASKED: &str =
    "HEAD or the current branch moved since the question; nothing was changed";
const PICK_ALREADY_THERE: &str =
    "this commit adds no change here, being empty or already on the branch: skip it or abort";
const KEPT_BRANCHES_NEED_A_PLAIN_REBASE: &str =
    "only a rebase without a new base can leave other branches in place";
const DELETE_WORKTREE_FILES: &str = "delete_worktree_files";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const MARKERS_NOT_ASKED: &str = "this operation does not ask about conflict markers";
const RESULT_MISMATCH: &str = "repository mutation response does not match its operation";
const PURGE_PROGRESS_OVERFLOW: &str = "history purge progress exceeds supported job counters";
const MERGE_MODES_CONFLICT: &str = "no_ff and ff_only cannot both be set";
const MERGE_AWAITS_RESOLUTION: &str = "merge awaits resolution";
const REVERT_TARGET_UNSUPPORTED: &str = "changes can be reverted only from a commit diff";

pub type HeadState = (Option<String>, Option<String>);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "parameters",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MutationOperation {
    PromoteBranch {
        request: shared_types::release_flow::PromoteBranchRequest,
    },
    StoreLfsObject {
        blob_oid: String,
        part: Option<shared_types::LfsPart>,
    },
    FillLfsPointers {},
    Undo {
        request: shared_types::UndoRequest,
    },
    Redo {
        request: shared_types::UndoRequest,
    },
    SaveWorkingFile {
        request: WorkingFileSaveRequest,
    },
    ApplySuggestion {
        request: SuggestionApplyRequest,
    },
    IgnoreFile {
        file: String,
    },
    IgnorePaths {
        paths: Vec<String>,
    },
    WriteProjectConfig {
        files: Vec<ProjectFileWrite>,
    },
    WriteDependencyBump {
        plan: DependencyBumpPlan,
    },
    DiscardHunk {
        selection: HunkSelection,
        #[serde(default)]
        confirm_without_backup: bool,
    },
    RestorePaths {
        paths: Vec<String>,
        #[serde(default)]
        confirm_without_backup: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirmed_unsaved_paths: Vec<String>,
    },
    RestoreDiscard {
        id: String,
    },
    DeleteDiscard {
        id: String,
    },
    ApplyPatch {
        request: PatchApplyRequest,
    },
    RevertFile {
        target: DiffTarget,
        path: String,
        source_path: String,
    },
    RevertHunk {
        target: DiffTarget,
        path: String,
        old_start: u32,
        old_lines: u32,
        new_start: u32,
        new_lines: u32,
    },
    ExecuteRebase {
        plan: RebasePlan,
    },
    RunNativeRebase {
        upstream_oid: String,
        newbase_oid: Option<String>,
        expected_head_oid: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_other_branches: bool,
    },
    ContinueNativeRebase {
        message: Option<RebaseStepMessage>,
    },
    SkipNativeRebase {},
    AbortNativeRebase {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_changes: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_without_backup: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirmed_unsaved_paths: Vec<String>,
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
        #[serde(default)]
        ff_only: bool,
        message: Option<String>,
        #[serde(default)]
        cleanup: bool,
    },
    ContinueMerge {
        expected: shared_types::MergeRecoveryToken,
        #[serde(default)]
        resolution_paths: Vec<String>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        cleanup: bool,
    },
    AbortMerge {
        expected: shared_types::MergeRecoveryToken,
        #[serde(default)]
        discard: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_without_backup: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirmed_unsaved_paths: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_changes: bool,
    },
    IntegrateBranches {
        request: BranchIntegrationRequest,
    },
    ResolveBranchIntegrationConflicts {
        source_worktree_path: Option<String>,
        worktree_path: String,
        request: BranchIntegrationRequest,
        pause: Option<RebasePause>,
        resolutions: Vec<ConflictResolution>,
    },
    ContinueBranchIntegrationMerge {
        worktree_path: String,
        request: BranchIntegrationRequest,
    },
    AbortBranchIntegrationMerge {
        worktree_path: String,
        request: BranchIntegrationRequest,
    },
    ContinueBranchIntegrationRebase {
        source_worktree_path: String,
        request: BranchIntegrationRequest,
        pause: RebasePause,
    },
    AbortBranchIntegrationRebase {
        source_worktree_path: String,
        request: BranchIntegrationRequest,
        pause: RebasePause,
    },
    CleanupBranch {
        candidate: engine_git::MergeCleanupCandidate,
        condition: engine_git::BranchCleanupCondition,
    },
    RemoveBranchAndWorktree {
        base_ref: String,
        request: BranchRemovalRequest,
    },

    AddWorktree {
        name: String,
        worktree_path: String,
        branch_name: String,
        placement: WorktreePlacement,
    },
    AddWorktreeFromStart {
        name: String,
        worktree_path: String,
        branch_name: String,
        start_point: String,
        force_branch: bool,
        placement: WorktreePlacement,
    },
    AddWorktreeAtRevision {
        name: String,
        worktree_path: String,
        start_point: String,
        placement: WorktreePlacement,
    },
    AddDetachedWorktree {
        name: String,
        worktree_path: String,
        commit_oid: String,
        placement: WorktreePlacement,
    },
    RemoveWorktree {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_without_backup: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirmed_unsaved_paths: Vec<String>,
        worktree_path: String,
        #[serde(default)]
        force: u8,
    },
    RemoveWorktreeRegistration {
        worktree_path: String,
    },
    WorktreeLock {
        request: WorktreeLockRequest,
    },
    RemoveWorktreeWithBranch {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_without_backup: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirmed_unsaved_paths: Vec<String>,
        request: WorktreeRemoveWithBranchRequest,
        #[serde(default)]
        force: u8,
    },
    PruneWorktrees {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        abandon_cleanup: Option<std::path::PathBuf>,
    },
    StartBisect {
        request: shared_types::bisect::BisectRequest,
    },
    StepBisect {
        worktree_path: String,
        expected_commit_oid: String,
        verdict: shared_types::bisect::BisectVerdict,
    },
    StopBisect {
        worktree_path: String,
        #[serde(default)]
        force: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm_without_backup: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        confirmed_unsaved_paths: Vec<String>,
    },

    CreateTag {
        request: TagCreateRequest,
    },
    DeleteTag {
        name: String,
    },
    BundleCreate {
        request: BundleCreateRequest,
    },
    BundleFetch {
        request: BundleFetchRequest,
    },
    SetRef {
        request: RefSetRequest,
    },
    DeleteRef {
        request: RefDeleteRequest,
    },
    ResetBranch {
        request: ResetRequest,
    },
    RevertCommit {
        request: RevertRequest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_head: Option<HeadState>,
    },
    RevertCommitRecoverable {
        request: RevertRequest,
    },
    RevertNoCommit {
        request: RevertRequest,
    },
    ContinueRevert {},
    AbortRevert {},
    CherryPickCommits {
        revisions: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_head: Option<HeadState>,
    },
    ContinueCherryPick {},
    AbortCherryPick {},
    SkipCherryPick {},
    ForgetSequence {},
    HistoryEdit {
        edit: HistoryEdit,
    },
    PurgeHistory {
        request: PurgeRequest,
    },
    UndoHistoryPurge {
        purge_id: String,
    },
    FinalizeHistoryPurge {
        purge_id: String,
    },

    StageFile {
        path: String,
    },
    UnstageFile {
        path: String,
    },
    UnstagePaths {
        paths: Vec<String>,
    },
    IntentToAddPaths {
        paths: Vec<String>,
    },
    StagePathspec {
        paths: Vec<String>,
        #[serde(default)]
        force: bool,
    },
    StageHunk {
        selection: HunkSelection,
    },
    UnstageHunk {
        selection: HunkSelection,
    },
    CreateSplitCommits {
        request: shared_types::split_changes::SplitCommitRequest,
    },
    CreateCommit {
        request: CommitRequest,
    },
    AmendCommit {
        request: CommitRequest,
        #[serde(default)]
        author: AmendedAuthor,
    },
    Checkout {
        request: CheckoutRequest,
    },
    CheckoutCommit {
        commit_oid: String,
    },
    EditCommit {
        revision: String,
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
    PreparePullRequestBranch {
        request: shared_types::PullRequestBranchRequest,
    },
    FastForwardBranch {
        request: BranchFastForwardRequest,
    },
    AddRemote {
        name: String,
        url: String,
    },
    RemoveRemote {
        name: String,
    },
    RenameRemote {
        old_name: String,
        new_name: String,
    },
    SetRemoteUrl {
        name: String,
        url: String,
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
    SetSubmoduleUrl {
        submodule_path: String,
        url: String,
        resolved_url: Option<String>,
    },
    RemoveSubmodule {
        submodule_path: String,
    },
    CheckoutSubmoduleCommit {
        submodule_path: String,
        commit_oid: String,
    },

    SaveStash {
        request: StashSaveRequest,
    },
    ClearIndexMarks {
        paths: Vec<String>,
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
    },
    SwitchWithChanges {
        request: SwitchWithChangesRequest,
    },
    MergeWithChanges {
        request: SwitchWithChangesRequest,
        operation: Box<MutationOperation>,
    },
    KeepConflictMarkers {
        #[serde(deserialize_with = "operation_that_asks")]
        operation: Box<MutationOperation>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum MutationResult {
    PromoteBranch(Box<shared_types::release_flow::PromoteBranchOutcome>),
    StoreLfsObject(bool),
    FillLfsPointers(usize),
    Undo(shared_types::UndoOutcome),
    Redo(shared_types::UndoOutcome),
    SaveWorkingFile(WorkingFileSave),
    ApplySuggestion(WorkingFileSave),
    IgnoreFile(()),
    IgnorePaths(()),
    WriteProjectConfig(usize),
    WriteDependencyBump(usize),
    DiscardHunk(DiscardCaptureOutcome),
    RestorePaths(DiscardCaptureOutcome),
    RevertFile(DiscardCaptureOutcome),
    RestoreDiscard(DiscardRestoreOutcome),
    DeleteDiscard(()),
    ApplyPatch(PatchApplyOutcome),
    ExecuteRebase(RebaseExecution),
    RunNativeRebase(RebaseExecution),
    ContinueNativeRebase(CommitOutcome),
    SkipNativeRebase(CommitOutcome),
    AbortNativeRebase(CommitOutcome),
    ContinueRebase(RebaseExecution),
    ResolveConflicts(()),
    AbortRebase(RebaseRecovery),
    StartMerge(shared_types::MergeOutcome),
    ContinueMerge(shared_types::MergeOutcome),
    AbortMerge(shared_types::MergeOutcome),
    IntegrateBranches(BranchIntegrationOutcome),
    ResolveBranchIntegrationConflicts(()),
    ContinueBranchIntegrationMerge(BranchIntegrationOutcome),
    AbortBranchIntegrationMerge(()),
    ContinueBranchIntegrationRebase(BranchIntegrationOutcome),
    AbortBranchIntegrationRebase(()),
    CleanupBranch(shared_types::MergeCleanup),
    RemoveBranchAndWorktree(BranchRemovalOutcome),

    AddWorktree(WorktreeState),
    AddWorktreeFromStart(WorktreeState),
    AddWorktreeAtRevision(WorktreeState),
    AddDetachedWorktree(WorktreeState),
    RemoveWorktree(WorktreeState),
    WorktreeLock(WorktreeState),
    RemoveWorktreeWithBranch(WorktreeState),
    PruneWorktrees(WorktreePruneResult),
    StartBisect(shared_types::bisect::BisectState),
    StepBisect(shared_types::bisect::BisectState),
    StopBisect(Option<String>),

    CreateTag(TagCreateOutcome),
    DeleteTag(String),
    BundleCreate(BundleReport),
    BundleFetch(BundleReport),
    SetRef(RefWriteOutcome),
    DeleteRef(RefWriteOutcome),
    ResetBranch(ResetOutcome),
    RevertCommit(CommitOutcome),
    RevertCommitRecoverable(CommitOutcome),
    RevertNoCommit(CommitOutcome),
    ContinueRevert(CommitOutcome),
    AbortRevert(CommitOutcome),
    CherryPickCommits(CherryPickOutcome),
    ContinueCherryPick(CherryPickOutcome),
    AbortCherryPick(CommitOutcome),
    SkipCherryPick(CherryPickOutcome),
    ForgetSequence(CommitOutcome),
    HistoryEdit(RebaseExecution),
    PurgeHistory(PurgeReport),
    UndoHistoryPurge(PurgeReport),
    FinalizeHistoryPurge(PurgeFinalized),

    StageFile(()),
    UnstageFile(()),
    UnstagePaths(Vec<String>),
    IntentToAddPaths(Vec<String>),
    StagePathspec(StagePathspecOutcome),
    StageHunk(()),
    UnstageHunk(()),
    CreateSplitCommits(shared_types::split_changes::SplitOutcome),
    CreateCommit(CommitOutcome),
    AmendCommit(CommitOutcome),
    Checkout(CheckoutOutcome),
    CheckoutCommit(CheckoutOutcome),
    EditCommit(CheckoutOutcome),
    CreateBranch(()),
    DeleteBranch(()),
    RenameBranch(()),
    SetBranchUpstream(()),
    PreparePullRequestBranch(shared_types::PullRequestBranch),
    FastForwardBranch(BranchFastForwardOutcome),
    AddRemote(engine_git::RemoteMutationOutcome),
    RemoveRemote(engine_git::RemoteMutationOutcome),
    RenameRemote(engine_git::RemoteMutationOutcome),
    SetRemoteUrl(engine_git::RemoteMutationOutcome),

    InitSubmodule(()),
    SyncSubmoduleUrl(()),
    SetSubmoduleUrl(()),
    UpdateSubmoduleToRecordedCommit(()),
    RemoveSubmodule(()),
    CheckoutSubmoduleCommit(()),

    SaveStash(StashEntry),
    ClearIndexMarks(()),
    ApplyStash(StashListing),
    PopStash(StashListing),
    DropStash(StashListing),
    MergeLocalPullRequest(MergeLocalPullRequestOutcome),
    SwitchWithChanges(SwitchWithChangesOutcome),
}

impl shared_types::remote_protocol::RpcOperation for MutationOperation {
    fn method(&self) -> shared_types::remote_protocol::RpcMethod {
        shared_types::remote_protocol::RpcMethod::RepositoryMutation
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MutationLeaseScope {
    Worktree,
    Repository,
}

fn operation_that_asks<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Box<MutationOperation>, D::Error> {
    let operation = Box::<MutationOperation>::deserialize(deserializer)?;
    if operation.asks_about_markers() {
        Ok(operation)
    } else {
        Err(serde::de::Error::custom(MARKERS_NOT_ASKED))
    }
}

impl MutationOperation {
    pub fn asks_about_markers(&self) -> bool {
        matches!(
            self,
            Self::StageFile { .. }
                | Self::StagePathspec { .. }
                | Self::CreateCommit { .. }
                | Self::AmendCommit { .. }
                | Self::CreateSplitCommits { .. }
                | Self::ContinueMerge { .. }
                | Self::ContinueCherryPick {}
                | Self::ContinueRevert {}
                | Self::ContinueNativeRebase { .. }
                | Self::ContinueRebase { .. }
                | Self::ContinueBranchIntegrationMerge { .. }
                | Self::ContinueBranchIntegrationRebase { .. }
        )
    }

    pub fn keeping_markers(self) -> Self {
        if self.asks_about_markers() {
            Self::KeepConflictMarkers { operation: Box::new(self) }
        } else {
            self
        }
    }

    pub fn guarded(&self) -> &Self {
        match self {
            Self::KeepConflictMarkers { operation } => operation,
            operation => operation,
        }
    }

    pub fn keeps_jujutsu_state(&self) -> bool {
        matches!(
            self,
            Self::SaveWorkingFile { .. }
                | Self::IgnoreFile { .. }
                | Self::IgnorePaths { .. }
                | Self::WriteProjectConfig { .. }
                | Self::WriteDependencyBump { .. }
        )
    }

    pub(crate) fn lease_scope(&self) -> MutationLeaseScope {
        match self {
            Self::KeepConflictMarkers { operation } => operation.lease_scope(),
            Self::Undo { .. } | Self::Redo { .. } => MutationLeaseScope::Repository,
            Self::SaveWorkingFile { .. }
            | Self::ApplySuggestion { .. }
            | Self::ApplyPatch { .. }
            | Self::RevertHunk { .. }
            | Self::RevertFile { .. }
            | Self::ResolveConflicts { .. }
            | Self::StageFile { .. }
            | Self::UnstageFile { .. }
            | Self::UnstagePaths { .. }
            | Self::IntentToAddPaths { .. }
            | Self::StagePathspec { .. }
            | Self::StageHunk { .. }
            | Self::UnstageHunk { .. }
            | Self::CreateSplitCommits { .. }
            | Self::CreateCommit { .. }
            | Self::AmendCommit { .. }
            | Self::CheckoutCommit { .. }
            | Self::EditCommit { .. } => MutationLeaseScope::Worktree,
            _ => MutationLeaseScope::Repository,
        }
    }

    pub fn cleanup_branch_name(&self) -> Option<&str> {
        match self {
            Self::CleanupBranch { candidate, .. } => Some(candidate.branch_name.as_str()),
            Self::RemoveBranchAndWorktree { request, .. } => Some(request.branch_name.as_str()),
            _ => None,
        }
    }

    pub fn command_name(&self) -> &'static str {
        match self {
            Self::StoreLfsObject { .. } => "store_lfs_object",
            Self::FillLfsPointers {} => "fill_lfs_pointers",
            Self::Undo { .. } => "undo",
            Self::Redo { .. } => "redo",
            Self::SaveWorkingFile { .. } => "save_working_file",
            Self::ApplySuggestion { .. } => "apply_suggestion",
            Self::IgnoreFile { .. } => "ignore_file",
            Self::IgnorePaths { .. } => "ignore_paths",
            Self::WriteProjectConfig { .. } => "write_project_config",
            Self::WriteDependencyBump { .. } => "write_dependency_bump",
            Self::DiscardHunk { .. } => "discard_hunk",
            Self::RestorePaths { .. } => "restore_paths",
            Self::RestoreDiscard { .. } => "restore_discard",
            Self::DeleteDiscard { .. } => "delete_discard",
            Self::ApplyPatch { .. } => "apply_patch",
            Self::RevertHunk { .. } => "revert_hunk",
            Self::RevertFile { .. } => "revert_file",
            Self::ExecuteRebase { .. } => "execute_rebase_plan",
            Self::RunNativeRebase { .. } => "run_native_rebase",
            Self::ContinueNativeRebase { .. } => "continue_native_rebase",
            Self::SkipNativeRebase { .. } => "skip_native_rebase",
            Self::AbortNativeRebase { .. } => "abort_native_rebase",
            Self::ContinueRebase { .. } => "continue_rebase_plan",
            Self::ResolveConflicts { .. } => "resolve_merge_conflicts",
            Self::AbortRebase { .. } => "abort_rebase",
            Self::StartMerge { .. } => "start_merge",
            Self::ContinueMerge { .. } => "continue_merge",
            Self::AbortMerge { .. } => "abort_merge",
            Self::IntegrateBranches { .. } => "integrate_branches",
            Self::ResolveBranchIntegrationConflicts { .. } => {
                "resolve_branch_integration_conflicts"
            }
            Self::ContinueBranchIntegrationMerge { .. } => "continue_branch_integration_merge",
            Self::AbortBranchIntegrationMerge { .. } => "abort_branch_integration_merge",
            Self::ContinueBranchIntegrationRebase { .. } => "continue_branch_integration_rebase",
            Self::AbortBranchIntegrationRebase { .. } => "abort_branch_integration_rebase",
            Self::CleanupBranch { .. } => "cleanup_branch",
            Self::RemoveBranchAndWorktree { .. } => "remove_branch_and_worktree",
            Self::AddWorktree { .. } => "add_worktree",
            Self::AddWorktreeFromStart { .. } => "add_worktree_from_start",
            Self::AddWorktreeAtRevision { .. } => "add_worktree_at_revision",
            Self::AddDetachedWorktree { .. } => "add_detached_worktree",
            Self::RemoveWorktree { .. } => "remove_worktree",
            Self::RemoveWorktreeRegistration { .. } => "remove_worktree_registration",
            Self::WorktreeLock { .. } => "set_worktree_lock",
            Self::RemoveWorktreeWithBranch { .. } => "remove_worktree_with_branch",
            Self::PruneWorktrees { .. } => "prune_worktrees",
            Self::StartBisect { .. } => "start_bisect",
            Self::StepBisect { .. } => "step_bisect",
            Self::StopBisect { .. } => "stop_bisect",
            Self::CreateTag { .. } => "create_tag",
            Self::DeleteTag { .. } => "delete_tag",
            Self::BundleCreate { .. } => "bundle_create",
            Self::BundleFetch { .. } => "bundle_fetch",
            Self::SetRef { .. } => "set_ref",
            Self::DeleteRef { .. } => "delete_ref",
            Self::ResetBranch { .. } => "reset_branch",
            Self::RevertCommit { .. } => "revert_commit",
            Self::RevertCommitRecoverable { .. } => "revert_commit_recoverable",
            Self::RevertNoCommit { .. } => "revert_no_commit",
            Self::ContinueRevert { .. } => "continue_revert",
            Self::AbortRevert { .. } => "abort_revert",
            Self::CherryPickCommits { .. } => "cherry_pick_commits",
            Self::ContinueCherryPick { .. } => "continue_cherry_pick",
            Self::AbortCherryPick { .. } => "abort_cherry_pick",
            Self::SkipCherryPick { .. } => "skip_cherry_pick",
            Self::ForgetSequence { .. } => "forget_sequence",
            Self::HistoryEdit { .. } => "apply_history_edit",
            Self::PurgeHistory { .. } => "purge_history",
            Self::UndoHistoryPurge { .. } => "undo_history_purge",
            Self::FinalizeHistoryPurge { .. } => "finalize_history_purge",
            Self::StageFile { .. } => "stage_file",
            Self::UnstageFile { .. } => "unstage_file",
            Self::UnstagePaths { .. } => "unstage_paths",
            Self::IntentToAddPaths { .. } => "intent_to_add_paths",
            Self::StagePathspec { .. } => "stage_pathspec",
            Self::StageHunk { .. } => "stage_hunk",
            Self::UnstageHunk { .. } => "unstage_hunk",
            Self::CreateSplitCommits { .. } => "create_split_commits",
            Self::CreateCommit { .. } => "create_commit",
            Self::AmendCommit { .. } => "amend_commit",
            Self::Checkout { .. } => "checkout_branch",
            Self::CheckoutCommit { .. } => "checkout_commit",
            Self::EditCommit { .. } => "edit_commit",
            Self::CreateBranch { .. } => "create_branch",
            Self::DeleteBranch { .. } => "delete_branch",
            Self::RenameBranch { .. } => "rename_branch",
            Self::SetBranchUpstream { .. } => "set_branch_upstream",
            Self::PreparePullRequestBranch { .. } => "prepare_pull_request_branch",
            Self::PromoteBranch { .. } => "promote_branch",
            Self::FastForwardBranch { .. } => "fast_forward_branch",
            Self::AddRemote { .. } => "add_remote",
            Self::RemoveRemote { .. } => "remove_remote",
            Self::RenameRemote { .. } => "rename_remote",
            Self::SetRemoteUrl { .. } => "set_remote_url",
            Self::InitSubmodule { .. } => "init_submodule",
            Self::SyncSubmoduleUrl { .. } => "sync_submodule_url",
            Self::SetSubmoduleUrl { .. } => "set_submodule_url",
            Self::UpdateSubmoduleToRecordedCommit { .. } => "update_submodule_to_recorded_commit",
            Self::RemoveSubmodule { .. } => "remove_submodule",
            Self::CheckoutSubmoduleCommit { .. } => "checkout_submodule_commit",
            Self::SaveStash { .. } => "save_stash",
            Self::ClearIndexMarks { .. } => "clear_index_marks",
            Self::ApplyStash { .. } => "apply_stash",
            Self::PopStash { .. } => "pop_stash",
            Self::DropStash { .. } => "drop_stash",
            Self::MergeLocalPullRequest { .. } => "merge_local_pull_request",
            Self::SwitchWithChanges { .. } => "switch_with_changes",
            Self::MergeWithChanges { .. } => "merge_with_changes",
            Self::KeepConflictMarkers { operation } => operation.command_name(),
        }
    }
}

impl MutationResult {
    pub fn cleanup_recovery(&self) -> &[shared_types::MergeCleanupRecoveryOutcome] {
        match self {
            Self::CleanupBranch(cleanup) => &cleanup.cleanup_recovery,
            Self::RemoveBranchAndWorktree(removal) => &removal.cleanup_recovery,
            Self::RemoveWorktree(state) | Self::RemoveWorktreeWithBranch(state) => {
                &state.cleanup_recovery
            }
            Self::PruneWorktrees(pruned) => &pruned.cleanup_recovery,
            _ => &[],
        }
    }
    pub(crate) fn cleanup_recovery_mut(
        &mut self,
    ) -> Option<&mut Vec<shared_types::MergeCleanupRecoveryOutcome>> {
        match self {
            Self::CleanupBranch(cleanup) => Some(&mut cleanup.cleanup_recovery),
            Self::RemoveBranchAndWorktree(removal) => Some(&mut removal.cleanup_recovery),
            Self::RemoveWorktree(state) | Self::RemoveWorktreeWithBranch(state) => {
                Some(&mut state.cleanup_recovery)
            }
            Self::PruneWorktrees(pruned) => Some(&mut pruned.cleanup_recovery),
            _ => None,
        }
    }
    crate::result_accessors::result_accessors!(RESULT_MISMATCH;
        into_store_lfs_object => StoreLfsObject: bool,
        into_fill_lfs_pointers => FillLfsPointers: usize,
        into_save_working_file => SaveWorkingFile: WorkingFileSave,
        into_apply_suggestion => ApplySuggestion: WorkingFileSave,
        into_ignore_file => IgnoreFile: (),
        into_ignore_paths => IgnorePaths: (),
        into_write_project_config => WriteProjectConfig: usize,
        into_write_dependency_bump => WriteDependencyBump: usize,
        into_discard_hunk => DiscardHunk: DiscardCaptureOutcome,
        into_restore_paths => RestorePaths: DiscardCaptureOutcome,
        into_undo => Undo: shared_types::UndoOutcome,
        into_redo => Redo: shared_types::UndoOutcome,
        into_restore_discard => RestoreDiscard: DiscardRestoreOutcome,
        into_delete_discard => DeleteDiscard: (),
        into_apply_patch => ApplyPatch: PatchApplyOutcome,
        into_execute_rebase_plan => ExecuteRebase: RebaseExecution,
        into_run_native_rebase => RunNativeRebase: RebaseExecution,
        into_continue_native_rebase => ContinueNativeRebase: CommitOutcome,
        into_skip_native_rebase => SkipNativeRebase: CommitOutcome,
        into_abort_native_rebase => AbortNativeRebase: CommitOutcome,
        into_continue_rebase_plan => ContinueRebase: RebaseExecution,
        into_resolve_merge_conflicts => ResolveConflicts: (),
        into_remove_branch_and_worktree => RemoveBranchAndWorktree: BranchRemovalOutcome,
        into_abort_rebase => AbortRebase: RebaseRecovery,
        into_integrate_branches => IntegrateBranches: BranchIntegrationOutcome,
        into_resolve_branch_integration_conflicts => ResolveBranchIntegrationConflicts: (),
        into_continue_branch_integration_merge => ContinueBranchIntegrationMerge: BranchIntegrationOutcome,
        into_abort_branch_integration_merge => AbortBranchIntegrationMerge: (),
        into_continue_branch_integration_rebase => ContinueBranchIntegrationRebase: BranchIntegrationOutcome,
        into_abort_branch_integration_rebase => AbortBranchIntegrationRebase: (),
        into_add_worktree => AddWorktree: WorktreeState,
        into_add_detached_worktree => AddDetachedWorktree: WorktreeState,
        into_remove_worktree => RemoveWorktree: WorktreeState,
        into_set_worktree_lock => WorktreeLock: WorktreeState,
        into_remove_worktree_with_branch => RemoveWorktreeWithBranch: WorktreeState,
        into_prune_worktrees => PruneWorktrees: WorktreePruneResult,
        into_start_bisect => StartBisect: shared_types::bisect::BisectState,
        into_step_bisect => StepBisect: shared_types::bisect::BisectState,
        into_stop_bisect => StopBisect: Option<String>,
        into_create_tag => CreateTag: TagCreateOutcome,
        into_delete_tag => DeleteTag: String,
        into_bundle_create => BundleCreate: BundleReport,
        into_bundle_fetch => BundleFetch: BundleReport,
        into_set_ref => SetRef: RefWriteOutcome,
        into_delete_ref => DeleteRef: RefWriteOutcome,
        into_reset_branch => ResetBranch: ResetOutcome,
        into_revert_commit => RevertCommit: CommitOutcome,
        into_revert_commit_recoverable => RevertCommitRecoverable: CommitOutcome,
        into_revert_no_commit => RevertNoCommit: CommitOutcome,
        into_continue_revert => ContinueRevert: CommitOutcome,
        into_abort_revert => AbortRevert: CommitOutcome,
        into_cherry_pick_commits => CherryPickCommits: CherryPickOutcome,
        into_continue_cherry_pick => ContinueCherryPick: CherryPickOutcome,
        into_abort_cherry_pick => AbortCherryPick: CommitOutcome,
        into_skip_cherry_pick => SkipCherryPick: CherryPickOutcome,
        into_forget_sequence => ForgetSequence: CommitOutcome,
        into_apply_history_edit => HistoryEdit: RebaseExecution,
        into_purge_history => PurgeHistory: PurgeReport,
        into_undo_history_purge => UndoHistoryPurge: PurgeReport,
        into_finalize_history_purge => FinalizeHistoryPurge: PurgeFinalized,
        into_merge_local_pull_request => MergeLocalPullRequest: MergeLocalPullRequestOutcome,
        into_stage_file => StageFile: (),
        into_unstage_file => UnstageFile: (),
        into_unstage_paths => UnstagePaths: Vec<String>,
        into_intent_to_add_paths => IntentToAddPaths: Vec<String>,
        into_stage_pathspec => StagePathspec: StagePathspecOutcome,
        into_stage_hunk => StageHunk: (),
        into_unstage_hunk => UnstageHunk: (),
        into_create_split_commits => CreateSplitCommits: shared_types::split_changes::SplitOutcome,
        into_create_commit => CreateCommit: CommitOutcome,
        into_amend_commit => AmendCommit: CommitOutcome,
        into_checkout_branch => Checkout: CheckoutOutcome,
        into_checkout_commit => CheckoutCommit: CheckoutOutcome,
        into_edit_commit => EditCommit: CheckoutOutcome,
        into_create_branch => CreateBranch: (),
        into_delete_branch => DeleteBranch: (),
        into_set_branch_upstream => SetBranchUpstream: (),
        into_prepare_pull_request_branch => PreparePullRequestBranch: shared_types::PullRequestBranch,
        into_promote_branch => PromoteBranch: Box<shared_types::release_flow::PromoteBranchOutcome>,
        into_fast_forward_branch => FastForwardBranch: BranchFastForwardOutcome,
        into_rename_branch => RenameBranch: (),
        into_add_remote => AddRemote: engine_git::RemoteMutationOutcome,
        into_remove_remote => RemoveRemote: engine_git::RemoteMutationOutcome,
        into_rename_remote => RenameRemote: engine_git::RemoteMutationOutcome,
        into_set_remote_url => SetRemoteUrl: engine_git::RemoteMutationOutcome,
        into_init_submodule => InitSubmodule: (),
        into_sync_submodule_url => SyncSubmoduleUrl: (),
        into_set_submodule_url => SetSubmoduleUrl: (),
        into_update_submodule_to_recorded_commit => UpdateSubmoduleToRecordedCommit: (),
        into_remove_submodule => RemoveSubmodule: (),
        into_checkout_submodule_commit => CheckoutSubmoduleCommit: (),
        into_save_stash => SaveStash: StashEntry,
        into_clear_index_marks => ClearIndexMarks: (),
        into_apply_stash => ApplyStash: StashListing,
        into_pop_stash => PopStash: StashListing,
        into_drop_stash => DropStash: StashListing,
        into_switch_with_changes => SwitchWithChanges: SwitchWithChangesOutcome,
    );

    pub fn matches(&self, operation: &MutationOperation) -> bool {
        let operation = operation.guarded();
        if let MutationOperation::MergeWithChanges { operation, .. } = operation {
            return matches!(operation.as_ref(), MutationOperation::StartMerge { .. })
                && self.matches(operation);
        }
        matches!(
            (self, operation),
            (Self::StoreLfsObject(_), MutationOperation::StoreLfsObject { .. })
                | (Self::FillLfsPointers(_), MutationOperation::FillLfsPointers {})
                | (Self::SaveWorkingFile(_), MutationOperation::SaveWorkingFile { .. })
                | (Self::ApplySuggestion(_), MutationOperation::ApplySuggestion { .. })
                | (Self::IgnoreFile(_), MutationOperation::IgnoreFile { .. })
                | (Self::IgnorePaths(_), MutationOperation::IgnorePaths { .. })
                | (Self::WriteProjectConfig(_), MutationOperation::WriteProjectConfig { .. })
                | (Self::WriteDependencyBump(_), MutationOperation::WriteDependencyBump { .. })
                | (Self::DiscardHunk(_), MutationOperation::DiscardHunk { .. })
                | (Self::RestorePaths(_), MutationOperation::RestorePaths { .. })
                | (Self::Undo(_), MutationOperation::Undo { .. })
                | (Self::Redo(_), MutationOperation::Redo { .. })
                | (Self::RestoreDiscard(_), MutationOperation::RestoreDiscard { .. })
                | (Self::DeleteDiscard(_), MutationOperation::DeleteDiscard { .. })
                | (
                    Self::ApplyPatch(_),
                    MutationOperation::ApplyPatch { .. } | MutationOperation::RevertHunk { .. },
                )
                | (Self::RevertFile(_), MutationOperation::RevertFile { .. })
                | (Self::ExecuteRebase(_), MutationOperation::ExecuteRebase { .. })
                | (Self::RunNativeRebase(_), MutationOperation::RunNativeRebase { .. })
                | (Self::ContinueNativeRebase(_), MutationOperation::ContinueNativeRebase { .. })
                | (Self::SkipNativeRebase(_), MutationOperation::SkipNativeRebase { .. })
                | (Self::AbortNativeRebase(_), MutationOperation::AbortNativeRebase { .. })
                | (Self::ContinueRebase(_), MutationOperation::ContinueRebase { .. })
                | (Self::ResolveConflicts(_), MutationOperation::ResolveConflicts { .. })
                | (Self::AbortRebase(_), MutationOperation::AbortRebase { .. })
                | (Self::StartMerge(_), MutationOperation::StartMerge { .. })
                | (Self::ContinueMerge(_), MutationOperation::ContinueMerge { .. })
                | (Self::AbortMerge(_), MutationOperation::AbortMerge { .. })
                | (Self::IntegrateBranches(_), MutationOperation::IntegrateBranches { .. })
                | (
                    Self::ResolveBranchIntegrationConflicts(_),
                    MutationOperation::ResolveBranchIntegrationConflicts { .. }
                )
                | (
                    Self::ContinueBranchIntegrationMerge(_),
                    MutationOperation::ContinueBranchIntegrationMerge { .. }
                )
                | (
                    Self::AbortBranchIntegrationMerge(_),
                    MutationOperation::AbortBranchIntegrationMerge { .. }
                )
                | (
                    Self::ContinueBranchIntegrationRebase(_),
                    MutationOperation::ContinueBranchIntegrationRebase { .. }
                )
                | (
                    Self::AbortBranchIntegrationRebase(_),
                    MutationOperation::AbortBranchIntegrationRebase { .. }
                )
                | (Self::CleanupBranch(_), MutationOperation::CleanupBranch { .. })
                | (
                    Self::RemoveBranchAndWorktree(_),
                    MutationOperation::RemoveBranchAndWorktree { .. }
                )
                | (Self::AddWorktree(_), MutationOperation::AddWorktree { .. })
                | (Self::AddWorktreeFromStart(_), MutationOperation::AddWorktreeFromStart { .. })
                | (Self::AddWorktreeAtRevision(_), MutationOperation::AddWorktreeAtRevision { .. })
                | (Self::AddDetachedWorktree(_), MutationOperation::AddDetachedWorktree { .. })
                | (Self::RemoveWorktree(_), MutationOperation::RemoveWorktree { .. })
                | (Self::RemoveWorktree(_), MutationOperation::RemoveWorktreeRegistration { .. })
                | (Self::WorktreeLock(_), MutationOperation::WorktreeLock { .. })
                | (
                    Self::RemoveWorktreeWithBranch(_),
                    MutationOperation::RemoveWorktreeWithBranch { .. }
                )
                | (Self::PruneWorktrees(_), MutationOperation::PruneWorktrees { .. })
                | (Self::StartBisect(_), MutationOperation::StartBisect { .. })
                | (Self::StepBisect(_), MutationOperation::StepBisect { .. })
                | (Self::StopBisect(_), MutationOperation::StopBisect { .. })
                | (Self::CreateTag(_), MutationOperation::CreateTag { .. })
                | (Self::DeleteTag(_), MutationOperation::DeleteTag { .. })
                | (Self::BundleCreate(_), MutationOperation::BundleCreate { .. })
                | (Self::BundleFetch(_), MutationOperation::BundleFetch { .. })
                | (Self::SetRef(_), MutationOperation::SetRef { .. })
                | (Self::DeleteRef(_), MutationOperation::DeleteRef { .. })
                | (Self::ResetBranch(_), MutationOperation::ResetBranch { .. })
                | (Self::RevertCommit(_), MutationOperation::RevertCommit { .. })
                | (
                    Self::RevertCommitRecoverable(_),
                    MutationOperation::RevertCommitRecoverable { .. }
                )
                | (Self::RevertNoCommit(_), MutationOperation::RevertNoCommit { .. })
                | (Self::ContinueRevert(_), MutationOperation::ContinueRevert { .. })
                | (Self::AbortRevert(_), MutationOperation::AbortRevert { .. })
                | (Self::CherryPickCommits(_), MutationOperation::CherryPickCommits { .. })
                | (Self::ContinueCherryPick(_), MutationOperation::ContinueCherryPick { .. })
                | (Self::AbortCherryPick(_), MutationOperation::AbortCherryPick { .. })
                | (Self::SkipCherryPick(_), MutationOperation::SkipCherryPick { .. })
                | (Self::ForgetSequence(_), MutationOperation::ForgetSequence { .. })
                | (Self::HistoryEdit(_), MutationOperation::HistoryEdit { .. })
                | (Self::PurgeHistory(_), MutationOperation::PurgeHistory { .. })
                | (Self::UndoHistoryPurge(_), MutationOperation::UndoHistoryPurge { .. })
                | (Self::FinalizeHistoryPurge(_), MutationOperation::FinalizeHistoryPurge { .. })
                | (Self::StageFile(_), MutationOperation::StageFile { .. })
                | (Self::UnstageFile(_), MutationOperation::UnstageFile { .. })
                | (Self::UnstagePaths(_), MutationOperation::UnstagePaths { .. })
                | (Self::IntentToAddPaths(_), MutationOperation::IntentToAddPaths { .. })
                | (Self::StagePathspec(_), MutationOperation::StagePathspec { .. })
                | (Self::StageHunk(_), MutationOperation::StageHunk { .. })
                | (Self::UnstageHunk(_), MutationOperation::UnstageHunk { .. })
                | (Self::CreateSplitCommits(_), MutationOperation::CreateSplitCommits { .. })
                | (Self::CreateCommit(_), MutationOperation::CreateCommit { .. })
                | (Self::AmendCommit(_), MutationOperation::AmendCommit { .. })
                | (Self::Checkout(_), MutationOperation::Checkout { .. })
                | (Self::CheckoutCommit(_), MutationOperation::CheckoutCommit { .. })
                | (Self::EditCommit(_), MutationOperation::EditCommit { .. })
                | (Self::CreateBranch(_), MutationOperation::CreateBranch { .. })
                | (Self::DeleteBranch(_), MutationOperation::DeleteBranch { .. })
                | (Self::RenameBranch(_), MutationOperation::RenameBranch { .. })
                | (Self::SetBranchUpstream(_), MutationOperation::SetBranchUpstream { .. })
                | (
                    Self::PreparePullRequestBranch(_),
                    MutationOperation::PreparePullRequestBranch { .. }
                )
                | (Self::PromoteBranch(_), MutationOperation::PromoteBranch { .. })
                | (Self::FastForwardBranch(_), MutationOperation::FastForwardBranch { .. })
                | (Self::AddRemote(_), MutationOperation::AddRemote { .. })
                | (Self::RemoveRemote(_), MutationOperation::RemoveRemote { .. })
                | (Self::RenameRemote(_), MutationOperation::RenameRemote { .. })
                | (Self::SetRemoteUrl(_), MutationOperation::SetRemoteUrl { .. })
                | (Self::InitSubmodule(_), MutationOperation::InitSubmodule { .. })
                | (Self::SyncSubmoduleUrl(_), MutationOperation::SyncSubmoduleUrl { .. })
                | (Self::SetSubmoduleUrl(_), MutationOperation::SetSubmoduleUrl { .. })
                | (
                    Self::UpdateSubmoduleToRecordedCommit(_),
                    MutationOperation::UpdateSubmoduleToRecordedCommit { .. },
                )
                | (Self::RemoveSubmodule(_), MutationOperation::RemoveSubmodule { .. })
                | (
                    Self::CheckoutSubmoduleCommit(_),
                    MutationOperation::CheckoutSubmoduleCommit { .. },
                )
                | (Self::SaveStash(_), MutationOperation::SaveStash { .. })
                | (Self::ClearIndexMarks(_), MutationOperation::ClearIndexMarks { .. })
                | (Self::ApplyStash(_), MutationOperation::ApplyStash { .. })
                | (Self::PopStash(_), MutationOperation::PopStash { .. })
                | (Self::DropStash(_), MutationOperation::DropStash { .. })
                | (Self::MergeLocalPullRequest(_), MutationOperation::MergeLocalPullRequest { .. },)
                | (Self::SwitchWithChanges(_), MutationOperation::SwitchWithChanges { .. })
        )
    }
}

pub type MutationPublicationCheckpoint<'a> = dyn Fn() -> Result<(), Error> + 'a;
pub type MutationPublicationOperation<'operation> = dyn for<'checkpoint> FnMut(
        &'checkpoint MutationPublicationCheckpoint<'checkpoint>,
    ) -> Result<(), Error>
    + 'operation;

pub trait HeldPublication: Send {
    fn checkpoint(&self) -> Result<(), Error>;
    fn release(self: Box<Self>) -> Result<(), Error>;
}

pub trait MutationGuard: Send {
    fn checkpoint(&self) -> Result<(), Error>;
    fn release(self: Box<Self>) -> Result<(), Error>;
    fn enter_publication(self: Box<Self>) -> Result<Box<dyn HeldPublication>, Error>;
    fn execute_with_publication(
        self: Box<Self>,
        operation: &mut MutationPublicationOperation<'_>,
    ) -> Result<(), Error>;
}
pub trait MutationAdmission: Send + Sync {
    fn try_acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error>;

    fn try_acquire_shared(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error>;

    fn acquire(&self, admission: Arc<RepositoryAdmission>)
    -> Result<Box<dyn MutationGuard>, Error>;

    fn acquire_for_transport(
        &self,
        admission: Arc<RepositoryAdmission>,
        _operation: &crate::transport::TransportOperation,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.acquire(admission)
    }

    fn acquire_for_operation(
        &self,
        admission: Arc<RepositoryAdmission>,
        _operation: &MutationOperation,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.acquire(admission)
    }
}

pub fn guarded_mutation_path(
    path: &Path,
    guard: Box<dyn MutationGuard>,
) -> Result<(&str, Box<dyn MutationGuard>), Error> {
    match path.to_str() {
        Some(path) => Ok((path, guard)),
        None => {
            let primary = Error::Validation { reason: PATH_NOT_UTF8.to_string() };
            Err(crate::lease_gate::settlement(primary, guard.release()))
        }
    }
}

pub struct GuardedMutationSettings {
    pub environment: GitEnvironmentPolicy,
    pub data_dir: PathBuf,
}

pub async fn execute_guarded_mutation(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: MutationOperation,
    job: Option<JobId>,
    gate: Arc<dyn MutationAdmission>,
    settings: GuardedMutationSettings,
) -> Result<MutationResult, Error> {
    let GuardedMutationSettings { environment, data_dir } = settings;
    if let Some(lore) = scope.lore_repository(&path)? {
        let mutation = LoreMutation { operation, job, data_dir, stop: None };
        return lore_write::mutate(scheduler, lore, mutation, || Ok(())).await;
    }
    let admission =
        admit_and_validate_scheduled_repository(Arc::clone(&scope), scheduler, &path).await?;
    execute_admitted_guarded_mutation(
        scope,
        scheduler,
        admission,
        gate,
        AdmittedMutationRequest { operation, job, environment, submodule_source: None, data_dir },
        || Ok(()),
    )
    .await
}

pub struct AdmittedMutationRequest {
    pub operation: MutationOperation,
    pub job: Option<JobId>,
    pub environment: GitEnvironmentPolicy,
    pub submodule_source: Option<String>,
    pub data_dir: PathBuf,
}

pub async fn execute_admitted_guarded_mutation<F>(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    admission: Arc<RepositoryAdmission>,
    gate: Arc<dyn MutationAdmission>,
    request: AdmittedMutationRequest,
    external_checkpoint: F,
) -> Result<MutationResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
{
    execute_checked_guarded_mutation(
        scope,
        scheduler,
        admission,
        gate,
        request,
        MutationChecks {
            external_checkpoint,
            process_limit: None,
            stop: None,
            before_effect: || Ok(()),
        },
    )
    .await
}

pub struct MutationChecks<F, B> {
    pub external_checkpoint: F,
    pub process_limit: Option<std::time::Duration>,
    pub stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub before_effect: B,
}

pub async fn execute_checked_guarded_mutation<F, B>(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    admission: Arc<RepositoryAdmission>,
    gate: Arc<dyn MutationAdmission>,
    request: AdmittedMutationRequest,
    checks: MutationChecks<F, B>,
) -> Result<MutationResult, Error>
where
    F: Fn() -> Result<(), Error> + Send + Sync + 'static,
    B: FnOnce() -> Result<(), Error> + Send + 'static,
{
    let AdmittedMutationRequest { operation, job, environment, submodule_source, data_dir } =
        request;
    let MutationChecks { external_checkpoint, process_limit, stop, before_effect } = checks;
    let job = Some(match job {
        Some(job) => job,
        None => crate::jobs::mutation_submission_job(named_job_for_request(
            operation.command_name(),
            admission.common(),
            &operation,
        )?)?,
    });
    let common = admission.common().to_path_buf();
    let interruption = if matches!(
        &operation,
        MutationOperation::PurgeHistory { .. } | MutationOperation::FinalizeHistoryPurge { .. }
    ) {
        MutationInterruption::ResumableAtSafePoint
    } else {
        MutationInterruption::Unsupported
    };
    let (deletion_sender, mut deletion) = oneshot::channel();
    let outcome = scheduler
        .run_mutation(interruption, Some(common), job, move |context| {
            let external_checkpoint: engine_git::Cancellation = Rc::new(external_checkpoint);
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            external_checkpoint()?;
            let guard = gate.acquire_for_operation(Arc::clone(&admission), &operation)?;
            let (path, guard) = guarded_mutation_path(admission.canonical(), guard)?;
            let removed = match crate::lease_gate::removed_worktrees(&admission, &operation) {
                Ok(removed) => removed,
                Err(primary) => {
                    return Err(crate::lease_gate::settlement(primary, guard.release()));
                }
            };
            let mut result = None;
            let mut staged = None;
            let mut before_effect = Some(before_effect);
            let executed = guard.execute_with_publication(&mut |publication| {
                let checkpoint = || {
                    scope.validate_repository_admission(&admission)?;
                    context.checkpoint()?;
                    external_checkpoint()?;
                    publication()
                };
                let progress = |completed: usize, total: usize| {
                    context.checkpoint_mutation_safe_point()?;
                    let completed = u32::try_from(completed).map_err(|_| Error::Validation {
                        reason: PURGE_PROGRESS_OVERFLOW.to_owned(),
                    })?;
                    let total = u32::try_from(total).map_err(|_| Error::Validation {
                        reason: PURGE_PROGRESS_OVERFLOW.to_owned(),
                    })?;
                    context.report(completed, Some(total))?;
                    checkpoint()
                };
                let begin_publication = || {
                    checkpoint()?;
                    context.begin_mutation_publication()
                };
                if let Some(check) = before_effect.take() {
                    admission.with_binding(check)?;
                }
                let explain = |error| {
                    engine_git::explain_missing_content(path, &format!("{operation:?}"), error)
                };
                let dispatch = || {
                    let run = || {
                        dispatch_mutation(
                            path,
                            operation.clone(),
                            MutationSettings {
                                environment,
                                submodule_source: submodule_source.as_deref(),
                                data_dir: &data_dir,
                            },
                            &checkpoint,
                            &progress,
                            &begin_publication,
                            &mut staged,
                        )
                    };
                    let cancellation = Rc::clone(&external_checkpoint);
                    engine_git::with_cancellation(cancellation, || {
                        engine_git::with_process_stop(stop.clone(), || {
                            engine_git::with_process_limit(process_limit, run)
                        })
                    })
                    .map_err(explain)
                };
                result = Some(admission.with_binding(|| {
                    let written =
                        crate::jujutsu::write(&admission, &operation, environment, &checkpoint)?;
                    if let Some(written) = written {
                        return Ok((written, None));
                    }
                    let scope = crate::undo::undo_scope(path, &operation);
                    crate::undo::journalled_mutation(path, scope, environment, dispatch)
                })?);
                Ok(())
            });
            if let Some(staged) = staged
                && deletion_sender
                    .send(tokio::task::spawn_blocking(move || {
                        staged.delete().inspect_err(|error| {
                            tracing::warn!(%error, "worktree files were not deleted");
                        })
                    }))
                    .is_err()
            {
                tracing::info!("worktree files are deleted after the caller left");
            }
            executed?;
            let (mut result, missing) = result.ok_or_else(|| Error::Validation {
                reason: "mutation publication returned no result".to_owned(),
            })?;
            crate::lease_gate::discard_removed_worktrees(&scope, &admission, removed, &mut result)?;
            if let Some(missing) = missing {
                crate::undo::report_missing_step(path, &mut result, missing)?;
            }
            Ok(result)
        })
        .await;
    let deleted = match deletion.try_recv() {
        Ok(deletion) => crate::blocking::joined(DELETE_WORKTREE_FILES, deletion).await,
        Err(TryRecvError::Empty | TryRecvError::Closed) => Ok(()),
    };
    engine_git::settle_staged_worktree_removal(outcome, deleted)
}

struct MutationSettings<'a> {
    environment: GitEnvironmentPolicy,
    submodule_source: Option<&'a str>,
    data_dir: &'a Path,
}

fn require_head(path: &str, expected: Option<HeadState>) -> Result<(), Error> {
    match expected {
        Some(expected) if engine_git::resolve_head_state(path)? != expected => {
            Err(Error::Validation { reason: HEAD_MOVED_SINCE_ASKED.to_owned() })
        }
        _ => Ok(()),
    }
}

fn explain_empty_pick(
    path: &str,
    outcome: Result<CherryPickOutcome, Error>,
) -> Result<CherryPickOutcome, Error> {
    match outcome {
        Err(Error::Git { .. }) if stopped_empty(path)? => {
            Err(Error::Validation { reason: PICK_ALREADY_THERE.to_owned() })
        }
        outcome => outcome,
    }
}

fn stopped_empty(path: &str) -> Result<bool, Error> {
    let progress = engine_git::in_progress_operations(path)?;
    if !progress.cherry_picking || progress.open_sequence.is_some() {
        return Ok(false);
    }
    let status = engine_git::get_repository_status(path)?;
    Ok(status.entries.iter().all(|entry| {
        !entry.is_conflicted()
            && matches!(
                entry.index_status,
                WorkingTreeStatus::Unmodified
                    | WorkingTreeStatus::Untracked
                    | WorkingTreeStatus::Ignored
            )
    }))
}

fn refuse_conflict_markers(path: &str, operation: &MutationOperation) -> Result<(), Error> {
    match operation {
        MutationOperation::CreateSplitCommits { request } => {
            engine_git::refuse_split_markers(path, &request.plan)
        }
        MutationOperation::StageFile { path: file } => {
            engine_git::refuse_marked_conflicts(path, std::slice::from_ref(file), true)
        }
        MutationOperation::StagePathspec { paths, .. } => {
            engine_git::refuse_marked_conflicts(path, paths, false)
        }
        MutationOperation::CreateCommit { .. } | MutationOperation::AmendCommit { .. } => {
            engine_git::refuse_staged_markers(path, false)
        }
        MutationOperation::ContinueMerge { .. }
        | MutationOperation::ContinueCherryPick {}
        | MutationOperation::ContinueRevert {}
        | MutationOperation::ContinueNativeRebase { .. } => {
            engine_git::refuse_staged_markers(path, true)
        }
        MutationOperation::ContinueRebase { pause } => {
            engine_git::refuse_staged_markers(&pause.sequencer_path, true)
        }
        MutationOperation::ContinueBranchIntegrationRebase {
            source_worktree_path, pause, ..
        } => engine_git::refuse_sequencer_markers(source_worktree_path, &pause.sequencer_path),
        MutationOperation::ContinueBranchIntegrationMerge { worktree_path, .. } => {
            engine_git::refuse_staged_markers(worktree_path, true)
        }
        _ => Ok(()),
    }
}

fn dispatch_mutation(
    path: &str,
    operation: MutationOperation,
    settings: MutationSettings<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(usize, usize) -> Result<(), Error>,
    begin_publication: &dyn Fn() -> Result<(), Error>,
    staged: &mut Option<engine_git::StagedWorktreeRemoval>,
) -> Result<MutationResult, Error> {
    let MutationSettings { environment, submodule_source, data_dir } = settings;
    checkpoint()?;
    let operation = match operation {
        MutationOperation::KeepConflictMarkers { operation } => *operation,
        operation => {
            refuse_conflict_markers(path, &operation)?;
            operation
        }
    };
    match operation {
        MutationOperation::KeepConflictMarkers { .. } => {
            Err(Error::Validation { reason: RESULT_MISMATCH.to_owned() })
        }
        MutationOperation::Undo { request } => {
            engine_git::apply_undo(path, &request, environment).map(MutationResult::Undo)
        }
        MutationOperation::Redo { request } => {
            engine_git::apply_redo(path, &request, environment).map(MutationResult::Redo)
        }
        MutationOperation::StoreLfsObject { blob_oid, part: Some(part) } => {
            crate::lfs_files::receive_part(path, environment, &blob_oid, part)
                .map(MutationResult::StoreLfsObject)
        }
        MutationOperation::StoreLfsObject { blob_oid, part: None } => {
            engine_git::abandon_lfs_upload(path, &blob_oid)?;
            Ok(MutationResult::StoreLfsObject(false))
        }
        MutationOperation::FillLfsPointers {} => {
            engine_git::fill_lfs_pointers(path, environment, None, None)
                .map(MutationResult::FillLfsPointers)
        }
        MutationOperation::SaveWorkingFile { request } => {
            engine_git::save_working_file(path, &request).map(MutationResult::SaveWorkingFile)
        }
        MutationOperation::ApplySuggestion { request } => {
            engine_git::apply_suggestion(path, &request).map(MutationResult::ApplySuggestion)
        }
        MutationOperation::IgnoreFile { file } => {
            engine_git::ignore_file(path, &file).map(MutationResult::IgnoreFile)
        }
        MutationOperation::IgnorePaths { paths } => {
            engine_git::ignore_paths(path, &paths).map(MutationResult::IgnorePaths)
        }
        MutationOperation::WriteProjectConfig { files } => {
            engine_git::write_project_files(path, &files, &CONFIG_PATHS)
                .map(MutationResult::WriteProjectConfig)
        }
        MutationOperation::WriteDependencyBump { plan } => {
            crate::dependency_reads::apply_bump(path, &plan)
                .map(MutationResult::WriteDependencyBump)
        }
        MutationOperation::RestorePaths {
            paths,
            confirm_without_backup,
            confirmed_unsaved_paths,
        } => engine_git::restore_paths(
            path,
            &paths,
            confirm_without_backup,
            &confirmed_unsaved_paths,
        )
        .map(MutationResult::RestorePaths),
        MutationOperation::RestoreDiscard { id } => {
            engine_git::restore_discard(path, &id).map(MutationResult::RestoreDiscard)
        }
        MutationOperation::DeleteDiscard { id } => {
            engine_git::delete_discard(path, &id, environment).map(MutationResult::DeleteDiscard)
        }
        MutationOperation::DiscardHunk { selection, confirm_without_backup } => {
            engine_git::discard_hunk(path, &selection, confirm_without_backup)
                .map(MutationResult::DiscardHunk)
        }
        MutationOperation::ApplyPatch { request } => {
            engine_git::apply_patch(path, request).map(MutationResult::ApplyPatch)
        }
        MutationOperation::RevertFile { target, path: file, source_path } => {
            let (old, new) = revert_range(&target)?;
            engine_git::revert_file(path, old, new, &file, &source_path)
                .map(MutationResult::RevertFile)
        }
        MutationOperation::RevertHunk {
            target,
            path: file,
            old_start,
            old_lines,
            new_start,
            new_lines,
        } => {
            let (old, new) = revert_range(&target)?;
            let range = engine_git::HunkRange { old_start, old_lines, new_start, new_lines };
            engine_git::revert_hunk(path, old, new, &file, range).map(MutationResult::ApplyPatch)
        }
        MutationOperation::ExecuteRebase { plan } => engine_git::execute_rebase_plan(
            path,
            plan,
            environment,
            crate::repository_settings::policy_at(data_dir, path)?,
        )
        .map(MutationResult::ExecuteRebase),
        MutationOperation::RunNativeRebase {
            upstream_oid,
            newbase_oid,
            expected_head_oid,
            keep_other_branches,
        } => {
            let result = match newbase_oid {
                Some(_) if keep_other_branches => {
                    Err(Error::Validation { reason: KEPT_BRANCHES_NEED_A_PLAIN_REBASE.to_owned() })
                }
                Some(newbase_oid) => engine_git::run_native_rebase_onto(
                    path,
                    &upstream_oid,
                    &newbase_oid,
                    &expected_head_oid,
                    environment,
                    crate::repository_settings::policy_at(data_dir, path)?,
                ),
                None if keep_other_branches => engine_git::run_native_rebase_alone(
                    path,
                    &upstream_oid,
                    &expected_head_oid,
                    environment,
                    crate::repository_settings::policy_at(data_dir, path)?,
                ),
                None => engine_git::run_native_rebase(
                    path,
                    &upstream_oid,
                    &expected_head_oid,
                    environment,
                    crate::repository_settings::policy_at(data_dir, path)?,
                ),
            };
            result.map(MutationResult::RunNativeRebase)
        }
        MutationOperation::ContinueNativeRebase { message } => {
            engine_git::continue_native_rebase_with_message(
                path,
                environment,
                crate::repository_settings::policy_at(data_dir, path)?,
                message.as_ref(),
            )
            .map(MutationResult::ContinueNativeRebase)
        }
        MutationOperation::SkipNativeRebase {} => engine_git::skip_native_rebase(
            path,
            environment,
            crate::repository_settings::policy_at(data_dir, path)?,
        )
        .map(MutationResult::SkipNativeRebase),
        MutationOperation::AbortNativeRebase {
            keep_changes,
            confirm_without_backup,
            confirmed_unsaved_paths,
        } => {
            let choice = engine_git::AbortChoice {
                keep_changes,
                confirm_without_backup,
                confirmed_unsaved_paths,
            };
            engine_git::abort_native_rebase_keeping(path, environment, &choice)
                .map(MutationResult::AbortNativeRebase)
        }
        MutationOperation::ContinueRebase { pause } => engine_git::continue_rebase_plan(
            path,
            pause,
            environment,
            crate::repository_settings::policy_at(data_dir, path)?,
        )
        .map(MutationResult::ContinueRebase),
        MutationOperation::ResolveConflicts { resolutions } => {
            engine_git::resolve_merge_conflicts(path, &resolutions)
                .map(MutationResult::ResolveConflicts)
        }
        MutationOperation::RemoveBranchAndWorktree { base_ref, request } => {
            engine_git::stage_branch_and_worktree_removal(
                path,
                &base_ref,
                &request,
                environment,
                staged,
            )
            .map(MutationResult::RemoveBranchAndWorktree)
        }
        MutationOperation::AbortRebase { pause } => {
            engine_git::abort_rebase(path, pause).map(MutationResult::AbortRebase)
        }
        MutationOperation::StartMerge { revision, no_ff, ff_only, message, cleanup } => {
            if no_ff && ff_only {
                return Err(Error::Validation { reason: MERGE_MODES_CONFLICT.to_owned() });
            }
            let candidate = if cleanup {
                Some(engine_git::validate_merge_cleanup_branch(path, &revision)?)
            } else {
                None
            };
            let merge_revision = match &candidate {
                Some(candidate) => format!("refs/heads/{}", candidate.branch_name),
                None => revision,
            };
            let policy = crate::repository_settings::policy_at(data_dir, path)?;
            let mut outcome = if ff_only {
                engine_git::start_fast_forward_merge(
                    path,
                    &merge_revision,
                    message.as_deref(),
                    environment,
                    policy,
                )?
            } else {
                engine_git::start_merge(
                    path,
                    &merge_revision,
                    no_ff,
                    message.as_deref(),
                    environment,
                    policy,
                )?
            };
            if let Some(candidate) = candidate {
                if matches!(
                    outcome.status,
                    shared_types::MergeStatus::Merged | shared_types::MergeStatus::UpToDate
                ) {
                    outcome.cleanup = engine_git::stage_branch_cleanup(
                        path,
                        &candidate,
                        &engine_git::BranchCleanupCondition::Head,
                        environment,
                        staged,
                    )?;
                } else if matches!(
                    outcome.status,
                    shared_types::MergeStatus::Conflicted | shared_types::MergeStatus::Paused
                ) {
                    engine_git::record_merge_cleanup(path, &candidate)?;
                    outcome.cleanup.skipped_reason = Some(MERGE_AWAITS_RESOLUTION.to_owned());
                }
            }
            Ok(MutationResult::StartMerge(outcome))
        }
        MutationOperation::ContinueMerge { expected, resolution_paths, message, cleanup } => {
            let candidate = match engine_git::read_merge_cleanup_record(path)? {
                Some(candidate) => Some(candidate),
                None if cleanup => Some(engine_git::merge_cleanup_candidate(path)?),
                None => None,
            };
            let mut outcome = engine_git::resume_merge(
                path,
                &expected,
                &resolution_paths,
                message.as_deref(),
                environment,
                crate::repository_settings::policy_at(data_dir, path)?,
            )?;
            if let Some(candidate) = candidate {
                if matches!(outcome.status, shared_types::MergeStatus::Merged) {
                    outcome.cleanup = engine_git::stage_branch_cleanup(
                        path,
                        &candidate,
                        &engine_git::BranchCleanupCondition::Head,
                        environment,
                        staged,
                    )?;
                } else {
                    engine_git::record_merge_cleanup(path, &candidate)?;
                    outcome.cleanup.skipped_reason = Some(MERGE_AWAITS_RESOLUTION.to_owned());
                }
            }
            if matches!(outcome.status, shared_types::MergeStatus::Merged) {
                engine_git::clear_merge_cleanup_record(path)?;
            }
            Ok(MutationResult::ContinueMerge(outcome))
        }
        MutationOperation::AbortMerge {
            expected,
            discard,
            confirm_without_backup,
            confirmed_unsaved_paths,
            keep_changes,
        } => {
            let outcome = if discard {
                engine_git::discard_merge_recovery(
                    path,
                    &expected,
                    environment,
                    confirm_without_backup,
                    &confirmed_unsaved_paths,
                )?
            } else {
                let choice = engine_git::AbortChoice {
                    keep_changes,
                    confirm_without_backup,
                    confirmed_unsaved_paths,
                };
                engine_git::abort_merge_recovery(path, &expected, environment, &choice)?
            };
            engine_git::clear_merge_cleanup_record(path)?;
            Ok(MutationResult::AbortMerge(outcome))
        }
        MutationOperation::IntegrateBranches { request } => engine_git::integrate_branches(
            path,
            &request,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            crate::repository_settings::policy_at(data_dir, path)?,
        )
        .map(MutationResult::IntegrateBranches),
        MutationOperation::ResolveBranchIntegrationConflicts {
            source_worktree_path,
            worktree_path,
            request,
            pause,
            resolutions,
        } => engine_git::resolve_branch_integration_conflicts(
            path,
            source_worktree_path.as_deref(),
            &worktree_path,
            &request,
            pause.as_ref(),
            &resolutions,
        )
        .map(MutationResult::ResolveBranchIntegrationConflicts),
        MutationOperation::ContinueBranchIntegrationMerge { worktree_path, request } => {
            engine_git::continue_branch_integration_merge(
                path,
                &worktree_path,
                &request,
                crate::repository_settings::policy_at(data_dir, path)?,
            )
            .map(MutationResult::ContinueBranchIntegrationMerge)
        }
        MutationOperation::AbortBranchIntegrationMerge { worktree_path, request } => {
            engine_git::abort_branch_integration_merge(path, &worktree_path, &request)
                .map(MutationResult::AbortBranchIntegrationMerge)
        }
        MutationOperation::ContinueBranchIntegrationRebase {
            source_worktree_path,
            request,
            pause,
        } => engine_git::continue_branch_integration_rebase(
            path,
            &source_worktree_path,
            &request,
            pause,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            crate::repository_settings::policy_at(data_dir, path)?,
        )
        .map(MutationResult::ContinueBranchIntegrationRebase),
        MutationOperation::AbortBranchIntegrationRebase {
            source_worktree_path,
            request,
            pause,
        } => engine_git::abort_branch_integration_rebase(
            path,
            &source_worktree_path,
            &request,
            pause,
            environment,
        )
        .map(MutationResult::AbortBranchIntegrationRebase),
        MutationOperation::CleanupBranch { candidate, condition } => {
            engine_git::stage_branch_cleanup(path, &candidate, &condition, environment, staged)
                .map(MutationResult::CleanupBranch)
        }

        MutationOperation::AddWorktree { name, worktree_path, branch_name, placement } => {
            engine_git::add_worktree_with_placement(
                path,
                &name,
                &worktree_path,
                &branch_name,
                placement,
                environment,
            )
            .map(MutationResult::AddWorktree)
        }
        MutationOperation::AddWorktreeFromStart {
            name,
            worktree_path,
            branch_name,
            start_point,
            force_branch,
            placement,
        } => engine_git::add_worktree_from_start_with_placement(
            path,
            &name,
            &worktree_path,
            &branch_name,
            engine_git::BranchStart { start_point: &start_point, force: force_branch },
            placement,
            environment,
        )
        .map(MutationResult::AddWorktreeFromStart),
        MutationOperation::AddWorktreeAtRevision {
            name,
            worktree_path,
            start_point,
            placement,
        } => engine_git::add_worktree_at_revision_with_placement(
            path,
            &name,
            &worktree_path,
            &start_point,
            placement,
            environment,
        )
        .map(MutationResult::AddWorktreeAtRevision),
        MutationOperation::AddDetachedWorktree { name, worktree_path, commit_oid, placement } => {
            engine_git::add_detached_worktree(
                path,
                &name,
                &worktree_path,
                &commit_oid,
                placement,
                environment,
            )
            .map(MutationResult::AddDetachedWorktree)
        }
        MutationOperation::RemoveWorktree {
            worktree_path,
            force,
            confirm_without_backup,
            confirmed_unsaved_paths,
        } => engine_git::stage_worktree_removal(
            path,
            &worktree_path,
            force,
            confirm_without_backup.then_some(confirmed_unsaved_paths.as_slice()),
            staged,
        )
        .map(MutationResult::RemoveWorktree),
        MutationOperation::RemoveWorktreeRegistration { worktree_path } => {
            engine_git::remove_worktree_registration(path, &worktree_path)
                .map(MutationResult::RemoveWorktree)
        }
        MutationOperation::WorktreeLock { request } => {
            engine_git::set_worktree_lock(path, &request).map(MutationResult::WorktreeLock)
        }
        MutationOperation::RemoveWorktreeWithBranch {
            request,
            force,
            confirm_without_backup,
            confirmed_unsaved_paths,
        } => engine_git::stage_worktree_removal_with_branch(
            path,
            &request,
            force,
            environment,
            confirm_without_backup.then_some(confirmed_unsaved_paths.as_slice()),
            staged,
        )
        .map(MutationResult::RemoveWorktreeWithBranch),
        MutationOperation::PruneWorktrees { abandon_cleanup } => {
            let abandoned = abandon_cleanup
                .map(|pointer| engine_git::abandon_merge_cleanup(path, &pointer))
                .transpose()?;
            match (engine_git::prune_worktrees(path), abandoned) {
                (Ok(mut pruned), abandoned) => {
                    if let Some(abandoned) = abandoned {
                        pruned.cleanup_recovery.insert(0, abandoned);
                    }
                    Ok(MutationResult::PruneWorktrees(pruned))
                }
                (Err(source), Some(abandoned)) => Err(Error::WorktreePruneAfterAbandon {
                    path: abandoned.path,
                    detail: abandoned.detail,
                    source: Box::new(source),
                }),
                (Err(error), None) => Err(error),
            }
        }
        MutationOperation::StartBisect { request } => {
            engine_git::start_bisect(path, &request, environment).map(MutationResult::StartBisect)
        }
        MutationOperation::StepBisect { worktree_path, expected_commit_oid, verdict } => {
            engine_git::step_bisect(
                path,
                &worktree_path,
                &expected_commit_oid,
                verdict,
                environment,
            )
            .map(MutationResult::StepBisect)
        }
        MutationOperation::StopBisect {
            worktree_path,
            force,
            confirm_without_backup,
            confirmed_unsaved_paths,
        } => {
            let confirmation = (confirm_without_backup || !confirmed_unsaved_paths.is_empty())
                .then_some(confirmed_unsaved_paths.as_slice());
            engine_git::stop_bisect(
                path,
                &worktree_path,
                engine_git::BisectStopOptions {
                    force,
                    confirm_without_backup,
                    confirmed_unsaved_paths: confirmation,
                },
                staged,
                environment,
            )
            .map(MutationResult::StopBisect)
        }

        MutationOperation::CreateTag { request } => {
            engine_git::create_tag(path, &request, environment).map(MutationResult::CreateTag)
        }
        MutationOperation::DeleteTag { name } => {
            engine_git::delete_tag(path, &name, environment).map(MutationResult::DeleteTag)
        }
        MutationOperation::BundleCreate { request } => {
            engine_git::bundle_create(path, &request, environment).map(MutationResult::BundleCreate)
        }
        MutationOperation::BundleFetch { request } => {
            engine_git::bundle_fetch(path, &request, environment).map(MutationResult::BundleFetch)
        }
        MutationOperation::SetRef { request } => {
            engine_git::set_ref(path, &request, environment).map(MutationResult::SetRef)
        }
        MutationOperation::DeleteRef { request } => {
            engine_git::delete_ref(path, &request, environment).map(MutationResult::DeleteRef)
        }
        MutationOperation::ResetBranch { request } => {
            engine_git::reset_branch(path, &request, environment).map(MutationResult::ResetBranch)
        }
        MutationOperation::RevertCommit { request, expected_head } => {
            require_head(path, expected_head)?;
            engine_git::revert_commit_aborting_conflicts(path, &request, environment)
                .map(MutationResult::RevertCommit)
        }
        MutationOperation::RevertCommitRecoverable { request } => {
            engine_git::revert_commit(path, &request, environment)
                .map(MutationResult::RevertCommitRecoverable)
        }
        MutationOperation::RevertNoCommit { request } => {
            engine_git::revert_no_commit(path, &request, environment)
                .map(MutationResult::RevertNoCommit)
        }
        MutationOperation::ContinueRevert {} => {
            engine_git::continue_revert(path, environment).map(MutationResult::ContinueRevert)
        }
        MutationOperation::AbortRevert {} => {
            engine_git::abort_revert(path, environment).map(MutationResult::AbortRevert)
        }
        MutationOperation::CherryPickCommits { revisions, expected_head } => {
            require_head(path, expected_head)?;
            explain_empty_pick(path, engine_git::cherry_pick_commits(path, &revisions, environment))
                .map(MutationResult::CherryPickCommits)
        }
        MutationOperation::ContinueCherryPick {} => {
            explain_empty_pick(path, engine_git::continue_cherry_pick(path, environment))
                .map(MutationResult::ContinueCherryPick)
        }
        MutationOperation::AbortCherryPick {} => {
            engine_git::abort_cherry_pick(path, environment).map(MutationResult::AbortCherryPick)
        }
        MutationOperation::SkipCherryPick {} => {
            explain_empty_pick(path, engine_git::skip_cherry_pick(path, environment))
                .map(MutationResult::SkipCherryPick)
        }
        MutationOperation::ForgetSequence {} => {
            engine_git::forget_sequence(path, environment).map(MutationResult::ForgetSequence)
        }
        MutationOperation::HistoryEdit { edit } => engine_git::apply_history_edit(
            path,
            &edit,
            environment,
            crate::repository_settings::policy_at(data_dir, path)?,
        )
        .map(MutationResult::HistoryEdit),
        MutationOperation::PurgeHistory { request } => {
            engine_git::history_purge::purge_history_with_publication(
                Path::new(path),
                &request,
                environment,
                progress,
                begin_publication,
            )
            .map(MutationResult::PurgeHistory)
        }
        MutationOperation::UndoHistoryPurge { purge_id } => {
            engine_git::history_purge::undo_history_purge(Path::new(path), &purge_id, environment)
                .map(MutationResult::UndoHistoryPurge)
        }
        MutationOperation::FinalizeHistoryPurge { purge_id } => {
            engine_git::history_purge::finalize_history_purge_with_publication(
                Path::new(path),
                &purge_id,
                environment,
                progress,
                begin_publication,
            )
            .map(MutationResult::FinalizeHistoryPurge)
        }

        MutationOperation::StageFile { path: file } => engine_git::stage_file_with_retry(
            path,
            &file,
            &mut engine_git::SystemIndexLockWait,
            checkpoint,
        )
        .map(MutationResult::StageFile),
        MutationOperation::UnstageFile { path: file } => engine_git::unstage_file_with_retry(
            path,
            &file,
            &mut engine_git::SystemIndexLockWait,
            checkpoint,
        )
        .map(MutationResult::UnstageFile),
        MutationOperation::UnstagePaths { paths } => engine_git::unstage_paths_with_retry(
            path,
            &paths,
            &mut engine_git::SystemIndexLockWait,
            checkpoint,
        )
        .map(MutationResult::UnstagePaths),
        MutationOperation::IntentToAddPaths { paths } => {
            engine_git::intent_to_add_paths_with_retry(
                path,
                &paths,
                &mut engine_git::SystemIndexLockWait,
                checkpoint,
            )
            .map(MutationResult::IntentToAddPaths)
        }
        MutationOperation::StagePathspec { paths: pathspecs, force } => {
            engine_git::stage_pathspec_with_retry(
                path,
                &pathspecs,
                force,
                &mut engine_git::SystemIndexLockWait,
                checkpoint,
            )
            .map(MutationResult::StagePathspec)
        }
        MutationOperation::StageHunk { selection } => {
            engine_git::stage_hunk(path, &selection).map(MutationResult::StageHunk)
        }
        MutationOperation::UnstageHunk { selection } => {
            engine_git::unstage_hunk(path, &selection).map(MutationResult::UnstageHunk)
        }
        MutationOperation::CreateSplitCommits { request } => {
            engine_git::create_split_commits(path, &request, environment, checkpoint)
                .map(MutationResult::CreateSplitCommits)
        }
        MutationOperation::CreateCommit { request } => {
            engine_git::create_commit(path, &request, environment).map(MutationResult::CreateCommit)
        }
        MutationOperation::AmendCommit { request, author } => {
            engine_git::amend_commit_as(path, &request, author, environment)
                .map(MutationResult::AmendCommit)
        }
        MutationOperation::Checkout { request } => {
            engine_git::checkout_branch(path, &request, environment).map(MutationResult::Checkout)
        }
        MutationOperation::CheckoutCommit { commit_oid } => {
            engine_git::checkout_commit(path, &commit_oid, environment)
                .map(MutationResult::CheckoutCommit)
        }
        MutationOperation::EditCommit { .. } => {
            Err(Error::Validation { reason: EDIT_ONLY_IN_JUJUTSU.to_owned() })
        }
        MutationOperation::CreateBranch { request } => {
            engine_git::create_branch(path, &request, environment).map(MutationResult::CreateBranch)
        }
        MutationOperation::DeleteBranch { request } => {
            engine_git::delete_branch(path, &request, environment).map(MutationResult::DeleteBranch)
        }
        MutationOperation::SetBranchUpstream { request } => {
            engine_git::set_branch_upstream(path, &request).map(MutationResult::SetBranchUpstream)
        }
        MutationOperation::PreparePullRequestBranch { request } => {
            engine_git::prepare_pull_request_branch(path, &request)
                .map(MutationResult::PreparePullRequestBranch)
        }
        MutationOperation::PromoteBranch { request } => {
            engine_git::promote_branch(path, &request, environment)
                .map(|outcome| MutationResult::PromoteBranch(Box::new(outcome)))
        }
        MutationOperation::FastForwardBranch { request } => {
            engine_git::fast_forward_branch(path, &request).map(MutationResult::FastForwardBranch)
        }
        MutationOperation::RenameBranch { request } => {
            engine_git::rename_branch(path, &request).map(MutationResult::RenameBranch)
        }
        MutationOperation::AddRemote { name, url } => {
            engine_git::add_remote(path, &name, &url).map(MutationResult::AddRemote)
        }
        MutationOperation::RemoveRemote { name } => {
            engine_git::remove_remote(path, &name, environment).map(MutationResult::RemoveRemote)
        }
        MutationOperation::RenameRemote { old_name, new_name } => {
            engine_git::rename_remote(path, &old_name, &new_name, environment)
                .map(MutationResult::RenameRemote)
        }
        MutationOperation::SetRemoteUrl { name, url } => {
            engine_git::set_remote_url(path, &name, &url).map(MutationResult::SetRemoteUrl)
        }
        MutationOperation::InitSubmodule { submodule_path } => {
            crate::subproject_path::validate_subproject_path(
                Path::new(path),
                Path::new(&submodule_path),
            )?;
            engine_git::init_submodule(path, &submodule_path).map(MutationResult::InitSubmodule)
        }
        MutationOperation::SyncSubmoduleUrl { submodule_path } => {
            crate::subproject_path::validate_subproject_path(
                Path::new(path),
                Path::new(&submodule_path),
            )?;
            engine_git::sync_submodule_url(path, &submodule_path)
                .map(MutationResult::SyncSubmoduleUrl)
        }
        MutationOperation::SetSubmoduleUrl { submodule_path, url, resolved_url } => {
            crate::subproject_path::validate_subproject_path(
                Path::new(path),
                Path::new(&submodule_path),
            )?;
            engine_git::set_submodule_url(path, &submodule_path, &url, resolved_url.as_deref())
                .map(MutationResult::SetSubmoduleUrl)
        }
        MutationOperation::UpdateSubmoduleToRecordedCommit { submodule_path } => {
            crate::subproject_path::validate_subproject_path(
                Path::new(path),
                Path::new(&submodule_path),
            )?;
            engine_git::update_submodule_to_recorded_commit(
                path,
                &submodule_path,
                submodule_source,
                checkpoint,
            )
            .map(MutationResult::UpdateSubmoduleToRecordedCommit)
        }
        MutationOperation::RemoveSubmodule { submodule_path } => {
            crate::subproject_path::validate_subproject_path(
                Path::new(path),
                Path::new(&submodule_path),
            )?;
            engine_git::remove_submodule(path, &submodule_path).map(MutationResult::RemoveSubmodule)
        }
        MutationOperation::CheckoutSubmoduleCommit { submodule_path, commit_oid } => {
            crate::subproject_path::validate_subproject_path(
                Path::new(path),
                Path::new(&submodule_path),
            )?;
            engine_git::checkout_submodule_commit(path, &submodule_path, &commit_oid)
                .map(MutationResult::CheckoutSubmoduleCommit)
        }
        MutationOperation::SaveStash { request } => {
            engine_git::save_stash(path, &request).map(MutationResult::SaveStash)
        }
        MutationOperation::ClearIndexMarks { paths } => {
            engine_git::clear_index_marks(path, &paths).map(MutationResult::ClearIndexMarks)
        }
        MutationOperation::ApplyStash { request } => {
            engine_git::apply_stash(path, &request).map(MutationResult::ApplyStash)
        }
        MutationOperation::PopStash { request } => {
            engine_git::pop_stash(path, &request, environment).map(MutationResult::PopStash)
        }
        MutationOperation::DropStash { request } => {
            engine_git::drop_stash(path, &request, environment).map(MutationResult::DropStash)
        }
        MutationOperation::MergeLocalPullRequest { .. } => {
            Err(Error::Multiplan { reason: shared_errors::MultiplanRejection::ApprovalRequired })
        }
        MutationOperation::MergeWithChanges { request, operation } => {
            let MutationOperation::StartMerge { revision, no_ff, .. } = operation.as_ref() else {
                return Err(Error::Validation { reason: RESULT_MISMATCH.to_owned() });
            };
            if engine_git::resolve_revision(path, revision)? != request.target {
                return Err(Error::Validation { reason: RESULT_MISMATCH.to_owned() });
            }
            engine_git::with_integration_changes(
                path,
                &request,
                engine_git::IntegrationChangesMode::Merge { no_ff: *no_ff },
                environment,
                || {
                    dispatch_mutation(
                        path,
                        *operation,
                        MutationSettings { environment, submodule_source, data_dir },
                        checkpoint,
                        progress,
                        begin_publication,
                        staged,
                    )
                },
                |result| matches!(result, MutationResult::StartMerge(outcome) if matches!(outcome.status, shared_types::MergeStatus::Merged | shared_types::MergeStatus::UpToDate)),
            ).map(|(mut result, local_changes)| {
                if let MutationResult::StartMerge(outcome) = &mut result
                    && local_changes.is_some()
                {
                    outcome.local_changes = local_changes;
                }
                result
            })
        }
        MutationOperation::SwitchWithChanges { request } => {
            engine_git::switch_with_changes(path, &request, environment)
                .map(MutationResult::SwitchWithChanges)
        }
    }
}

pub struct LocalMergePolicy {
    pub environment: GitEnvironmentPolicy,
    pub structural: engine_git::StructuralPolicy,
}

pub fn merge_local_pull_request_mutation_on_target_with_checkpoint(
    path: &str,
    request: MergeLocalPullRequestRequest,
    expected_target_oid: Option<&str>,
    checks: LocalCheckVerdict,
    policy: LocalMergePolicy,
    unresolved_threads_at_ref_update: impl FnOnce() -> Result<usize, Error>,
) -> Result<MergeLocalPullRequestOutcome, Error> {
    let LocalMergePolicy { environment, structural } = policy;
    let id = engine_git::LocalPullRequestId::parse(request.id.as_str())?;
    let strategy = match request.strategy {
        LocalMergeStrategy::Merge => engine_git::LocalMergeStrategy::Merge,
        LocalMergeStrategy::Squash => engine_git::LocalMergeStrategy::Squash,
    };
    let engine_request = engine_git::MergeLocalPullRequestRequest {
        id,
        strategy,
        expected_head_oid: request.expected_head_oid.as_str().to_owned(),
        expected_base_oid: request.expected_base_oid.as_str().to_owned(),
        target_branch: request.target_branch,
        squash_message: request.squash_message,
    };
    let checks = match checks {
        LocalCheckVerdict::Green => engine_git::LocalCheckVerdict::Green,
        LocalCheckVerdict::Red { failed } => engine_git::LocalCheckVerdict::Red { failed },
        LocalCheckVerdict::NotRun => engine_git::LocalCheckVerdict::NotRun,
    };
    let gate = engine_git::LocalMergeGate { checks };
    let scope = crate::undo::local_merge_scope(&engine_request.target_branch);
    let merge = || match expected_target_oid {
        Some(oid) => engine_git::merge_local_pull_request_on_target_with_rendezvous(
            path,
            &engine_request,
            oid,
            &gate,
            environment,
            unresolved_threads_at_ref_update,
            structural,
        ),
        None => engine_git::merge_local_pull_request_with_rendezvous(
            path,
            &engine_request,
            &gate,
            environment,
            unresolved_threads_at_ref_update,
            structural,
        ),
    };
    crate::undo::journalled(path, Some(scope), environment, merge).map(merge_outcome)
}

fn revert_range(target: &DiffTarget) -> Result<(Option<&str>, &str), Error> {
    match target {
        DiffTarget::TreeToTree { old_sha, new_sha } => Ok((Some(old_sha), new_sha)),
        DiffTarget::EmptyTreeToTree { new_sha } => Ok((None, new_sha)),
        _ => Err(Error::Validation { reason: REVERT_TARGET_UNSUPPORTED.to_owned() }),
    }
}

fn merge_outcome(value: engine_git::MergeLocalPullRequestOutcome) -> MergeLocalPullRequestOutcome {
    match value {
        engine_git::MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch } => {
            MergeLocalPullRequestOutcome::Merged {
                merge_oid: LocalCommitOid::new(merge_oid),
                target_branch,
            }
        }
        engine_git::MergeLocalPullRequestOutcome::Refused(reason) => {
            MergeLocalPullRequestOutcome::Refused { reason: merge_refusal(reason) }
        }
    }
}

fn merge_refusal(value: engine_git::LocalMergeRefusal) -> LocalMergeRefusal {
    match value {
        engine_git::LocalMergeRefusal::ChecksRed { failed } => {
            LocalMergeRefusal::ChecksRed { failed }
        }
        engine_git::LocalMergeRefusal::ChecksNotRun => LocalMergeRefusal::ChecksNotRun,
        engine_git::LocalMergeRefusal::UnresolvedThreads { count } => {
            LocalMergeRefusal::UnresolvedThreads { count: count as u64 }
        }
        engine_git::LocalMergeRefusal::Missing => LocalMergeRefusal::Missing,
        engine_git::LocalMergeRefusal::NotOpen => LocalMergeRefusal::NotOpen,
        engine_git::LocalMergeRefusal::HeadChanged { expected, observed } => {
            LocalMergeRefusal::HeadChanged {
                expected: LocalCommitOid::new(expected),
                observed: LocalCommitOid::new(observed),
            }
        }
        engine_git::LocalMergeRefusal::BaseChanged { expected, observed } => {
            LocalMergeRefusal::BaseChanged {
                expected: LocalCommitOid::new(expected),
                observed: LocalCommitOid::new(observed),
            }
        }
        engine_git::LocalMergeRefusal::TargetMoved { expected, observed } => {
            LocalMergeRefusal::TargetMoved {
                expected: LocalCommitOid::new(expected),
                observed: observed.map(LocalCommitOid::new),
            }
        }
        engine_git::LocalMergeRefusal::Conflicts { paths, truncated } => {
            LocalMergeRefusal::Conflicts { paths, truncated }
        }
        engine_git::LocalMergeRefusal::Busy => LocalMergeRefusal::Busy,
        engine_git::LocalMergeRefusal::Corrupt { cause } => {
            LocalMergeRefusal::Corrupt { cause: corruption_cause(cause) }
        }
        engine_git::LocalMergeRefusal::ChangedDuringMerge => LocalMergeRefusal::ChangedDuringMerge,
        engine_git::LocalMergeRefusal::RevisionExhausted => {
            LocalMergeRefusal::Corrupt { cause: LocalReviewUnreadableCause::Revision }
        }
    }
}
