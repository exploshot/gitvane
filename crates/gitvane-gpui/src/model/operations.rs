use std::path::Path;
use std::time::SystemTime;

use git_engine::OpenSequence;
use shared_types::{
    BranchIntegrationBlockReason, BranchIntegrationCandidate, BranchIntegrationDefault,
    BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationPreview,
    BranchIntegrationRequest, BranchIntegrationSession, BranchIntegrationSettings, BranchRef,
    CommitOutcome, IntegrationLeftover, MergeRecoveryToken, MergeStatus, RebaseAction,
    RebaseRecovery, RebaseRecoveryEntry, RebaseRecoveryPhase, RebaseStepMessage,
    SwitchReturnOutcome,
};
use workspace_runtime::mutations::{HeadState, MutationOperation, MutationResult};

use super::conflicts::{ConflictScope, ConflictSide, ConflictsModel, HunkPick};
use super::rebase::{BoundsField, PageMove, RebaseDraft, StepMove};
use super::repository::{OperationKind, RepositoryData};
use super::times::{epoch_seconds, fetch_relative};
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationRefusal {
    NoBranch,
    NoCurrentBranch,
    SameBranch,
    NoCommit,
    NoCandidate,
    NoChoice,
    SessionUnavailable,
    NoMergeSession,
    RecoveryUnavailable,
    Unresolved,
    EditCrossesConflict,
    EmptyRebase,
    EmptyRebaseBounds,
    StaleRebaseBounds,
    FirstStepFolds,
    BlankRewordMessage,
    ActionUnsupported,
    EmptyName,
    RootCommit,
    InvalidMainline,
    InvalidRebaseDate,
    TargetChanged,
}

impl OperationRefusal {
    pub fn line(&self) -> ::texts::Text {
        match self {
            Self::NoBranch => copy::REFUSAL_NO_BRANCH,
            Self::NoCurrentBranch => copy::REFUSAL_NO_CURRENT_BRANCH,
            Self::SameBranch => copy::REFUSAL_SAME_BRANCH,
            Self::NoCommit => copy::REFUSAL_NO_COMMIT,
            Self::NoCandidate => copy::REFUSAL_NO_CANDIDATE,
            Self::NoChoice => copy::REFUSAL_NO_CHOICE,
            Self::SessionUnavailable => copy::REFUSAL_SESSION_UNAVAILABLE,
            Self::NoMergeSession => copy::REFUSAL_NO_MERGE_SESSION,
            Self::RecoveryUnavailable => copy::REFUSAL_RECOVERY_UNAVAILABLE,
            Self::Unresolved => copy::REFUSAL_UNRESOLVED,
            Self::EditCrossesConflict => copy::REFUSAL_EDIT_CROSSES_CONFLICT,
            Self::EmptyRebase => copy::REFUSAL_EMPTY_REBASE,
            Self::EmptyRebaseBounds => copy::REFUSAL_EMPTY_BOUNDS,
            Self::StaleRebaseBounds => copy::REFUSAL_STALE_BOUNDS,
            Self::FirstStepFolds => copy::REFUSAL_FIRST_STEP_FOLDS,
            Self::BlankRewordMessage => copy::REFUSAL_BLANK_REWORD_MESSAGE,
            Self::ActionUnsupported => copy::REFUSAL_ACTION_UNSUPPORTED,
            Self::EmptyName => copy::REFUSAL_EMPTY_NAME,
            Self::RootCommit => copy::REFUSAL_ROOT_REVERT,
            Self::InvalidMainline => copy::REFUSAL_INVALID_MAINLINE,
            Self::InvalidRebaseDate => copy::REFUSAL_INVALID_REBASE_DATE,
            Self::TargetChanged => copy::REFUSAL_TARGET_CHANGED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseTyped {
    Bounds(BoundsField, String),
    Step(usize, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationAction {
    Integrate,
    Merge,
    MergeFastForwardOnly,
    CherryPick,
    Rebase,
    Continue,
    Skip,
    Forget,
    Abort,
    ConfirmAbort,
    CancelAbort,
    Conflicts,
    ChooseIntegration(BranchIntegrationOperation),
    ConfirmIntegration,
    CloseIntegration,
    Resume(usize),
    RecoverContinue(usize),
    RecoverAbort(usize),
    SessionAbort(usize),
    ConfirmSessionAbort,
    CancelSessionAbort,
    Undo,
    Redo,
    ConfirmUndo,
    CancelUndo,
    SelectConflict(usize),
    ChooseSide(ConflictSide),
    ChooseHunk(usize, HunkPick),
    ToggleHunkLine(usize, ConflictSide, usize),
    SelectHunk(usize),
    NextOpenConflict,
    UndoConflict,
    RedoConflict,
    ToggleAncestor,
    PreviousHunk,
    NextHunk,
    SubmitConflicts,
    CloseConflicts,
    ConfirmCloseConflicts,
    CancelCloseConflicts,
    ToggleStepMenu(usize),
    SetStepAction(usize, RebaseAction),
    SelectStep(usize),
    DropStep(usize, usize),
    MoveStep(usize, StepMove),
    ExecuteRebase,
    CancelRebase,
    PageSteps(PageMove),
    BuildRebase,
    KeepDraft,
    ReplaceDraft,
    ConfirmRecoverAbort,
    CancelRecoverAbort,
    CloseRecovery(usize),
    MoreCommits,
}

#[derive(Debug, Clone)]
pub struct OperationPlan {
    pub operations: Vec<MutationOperation>,
    pub job: &'static str,
    pub failure: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct OperationContext<'a> {
    pub data: &'a RepositoryData,
    pub selected_ref: Option<&'a str>,
    pub selected_commit: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrationRefs<'a> {
    pub source: &'a str,
    pub target: &'a str,
}

pub fn cherry_pick_plan(revisions: Vec<String>, expected_head: Option<HeadState>) -> OperationPlan {
    OperationPlan {
        operations: vec![MutationOperation::CherryPickCommits { revisions, expected_head }],
        job: copy::JOB_CHERRY_PICKING.as_str(),
        failure: copy::CHERRY_PICK_FAILED.as_str(),
    }
}

impl<'a> OperationContext<'a> {
    pub fn integration_refs(&self) -> Result<IntegrationRefs<'a>, OperationRefusal> {
        let (source, target) = self.source_and_target()?;
        Ok(IntegrationRefs { source: &source.full_name, target: &target.full_name })
    }

    fn source_and_target(&self) -> Result<(&'a BranchRef, &'a BranchRef), OperationRefusal> {
        let source = self
            .selected_ref
            .and_then(|id| self.data.local_branch(id))
            .ok_or(OperationRefusal::NoBranch)?;
        let target = self.data.head_branch().ok_or(OperationRefusal::NoCurrentBranch)?;
        if source.full_name == target.full_name {
            return Err(OperationRefusal::SameBranch);
        }
        Ok((source, target))
    }

    pub fn merge(&self, ff_only: bool) -> Result<OperationPlan, OperationRefusal> {
        let (source, _) = self.source_and_target()?;
        Ok(OperationPlan {
            operations: vec![MutationOperation::StartMerge {
                revision: source.name.clone(),
                no_ff: false,
                ff_only,
                message: None,
                cleanup: false,
            }],
            job: copy::JOB_MERGING.as_str(),
            failure: copy::MERGE_FAILED.as_str(),
        })
    }

    pub fn cherry_pick(&self) -> Result<OperationPlan, OperationRefusal> {
        let commit = self.selected_commit.ok_or(OperationRefusal::NoCommit)?;
        Ok(cherry_pick_plan(vec![commit.to_owned()], None))
    }

    pub fn rebase_bounds(&self) -> Result<(String, String), OperationRefusal> {
        let upstream = self.selected_commit.ok_or(OperationRefusal::NoCommit)?;
        let head = self.data.head_branch().ok_or(OperationRefusal::NoCurrentBranch)?;
        Ok((upstream.to_owned(), head.target_sha.clone()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrationOption {
    pub operation: BranchIntegrationOperation,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct IntegrationDialog {
    preview: BranchIntegrationPreview,
    chosen: Option<BranchIntegrationOperation>,
    moved: Vec<String>,
    loading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedCommitsPage {
    pub source_oid: String,
    pub target_oid: String,
    pub offset: u32,
}

pub const INTEGRATION_COMMIT_PAGE_SIZE: u32 = 256;

pub fn block_line(reason: &BranchIntegrationBlockReason) -> String {
    match reason {
        BranchIntegrationBlockReason::InvalidPair => copy::BLOCK_INVALID_PAIR.to_owned(),
        BranchIntegrationBlockReason::Empty => copy::BLOCK_EMPTY.to_owned(),
        BranchIntegrationBlockReason::CheckedOutElsewhere { path, .. } => {
            copy::checked_out_at(path)
        }
        BranchIntegrationBlockReason::DirtyTarget { paths, omitted } => {
            copy::dirty_paths(copy::BLOCK_DIRTY_TARGET.as_str(), paths, *omitted)
        }
        BranchIntegrationBlockReason::DirtySource { paths, omitted } => {
            copy::dirty_paths(copy::BLOCK_DIRTY_SOURCE.as_str(), paths, *omitted)
        }
        BranchIntegrationBlockReason::MergeCommitReplay => copy::BLOCK_MERGE_COMMIT.to_owned(),
        BranchIntegrationBlockReason::RebaseCommitLimit => copy::BLOCK_REBASE_LIMIT.to_owned(),
    }
}

pub fn integration_commits_line(candidate: &BranchIntegrationCandidate) -> String {
    copy::integration_commits(candidate.source_commit_count, candidate.target_commit_count)
}

pub fn integration_label(operation: BranchIntegrationOperation) -> ::texts::Text {
    match operation {
        BranchIntegrationOperation::FastForward => copy::INTEGRATION_FAST_FORWARD,
        BranchIntegrationOperation::Merge => copy::INTEGRATION_MERGE,
        BranchIntegrationOperation::Rebase => copy::INTEGRATION_REBASE,
    }
}

pub fn integration_slug(operation: BranchIntegrationOperation) -> &'static str {
    match operation {
        BranchIntegrationOperation::FastForward => "fast-forward",
        BranchIntegrationOperation::Merge => "merge",
        BranchIntegrationOperation::Rebase => "rebase",
    }
}

impl IntegrationDialog {
    pub fn new(preview: BranchIntegrationPreview) -> Result<Self, OperationRefusal> {
        if preview.candidates.is_empty() {
            return Err(OperationRefusal::NoCandidate);
        }
        let moved = preview.candidates[0].moved_commit_ids.clone();
        Ok(Self { preview, chosen: None, moved, loading: false })
    }

    pub fn rewrite_warning(&self) -> Option<String> {
        let warning = self.candidate()?.remote_rewrite.as_ref()?;
        let now = epoch_seconds(SystemTime::now());
        let fetch_note = fetch_relative(warning.last_fetched_unix, now);
        let text = warning.warning_text(fetch_note.as_deref());
        (!text.is_empty()).then_some(text)
    }

    pub fn moved_commits(&self) -> &[String] {
        &self.moved
    }

    pub fn remaining_commits(&self) -> u32 {
        match self.candidate() {
            Some(candidate) => {
                candidate.source_commit_count.saturating_sub(self.moved.len() as u32)
            }
            None => 0,
        }
    }

    pub fn begin_page_load(&mut self) -> Option<MovedCommitsPage> {
        if self.loading || self.remaining_commits() == 0 {
            return None;
        }
        let page = MovedCommitsPage {
            source_oid: self.preview.source_oid.clone(),
            target_oid: self.candidate()?.target_oid.clone(),
            offset: self.moved.len() as u32,
        };
        self.loading = true;
        Some(page)
    }

    pub fn finish_page_load(&mut self, page: &MovedCommitsPage, commits: Option<Vec<String>>) {
        let current = self.candidate().is_some_and(|candidate| {
            self.preview.source_oid == page.source_oid
                && candidate.target_oid == page.target_oid
                && self.moved.len() as u32 == page.offset
        });
        if !current {
            return;
        }
        self.loading = false;
        if let Some(commits) = commits {
            self.moved.extend(commits);
        }
    }

    pub fn candidate(&self) -> Option<&BranchIntegrationCandidate> {
        self.preview.candidates.first()
    }

    pub fn chosen(&self) -> Option<BranchIntegrationOperation> {
        self.chosen
    }

    pub fn source_ref(&self) -> &str {
        &self.preview.source_ref
    }

    pub fn disabled_reason(&self, operation: BranchIntegrationOperation) -> Option<String> {
        let candidate = self.candidate()?;
        if let Some(reason) = &candidate.blocked_reason {
            return Some(block_line(reason));
        }
        match operation {
            BranchIntegrationOperation::FastForward if !candidate.fast_forward => {
                Some(copy::INTEGRATION_NOT_FAST_FORWARD.to_owned())
            }
            BranchIntegrationOperation::Rebase => candidate.rebase_reason.as_ref().map(block_line),
            _ => None,
        }
    }

    pub fn options(&self) -> Vec<IntegrationOption> {
        [
            BranchIntegrationOperation::FastForward,
            BranchIntegrationOperation::Merge,
            BranchIntegrationOperation::Rebase,
        ]
        .into_iter()
        .map(|operation| IntegrationOption {
            operation,
            enabled: self.disabled_reason(operation).is_none(),
        })
        .collect()
    }

    pub fn default_choice(
        &self,
        settings: &BranchIntegrationSettings,
    ) -> Option<BranchIntegrationOperation> {
        if settings.show_choice_menu {
            return None;
        }
        let candidate = self.candidate()?;
        let operation = match settings.default_operation {
            BranchIntegrationDefault::Merge => BranchIntegrationOperation::Merge,
            BranchIntegrationDefault::Rebase => BranchIntegrationOperation::Rebase,
            BranchIntegrationDefault::FastForwardOrMerge if candidate.fast_forward => {
                BranchIntegrationOperation::FastForward
            }
            BranchIntegrationDefault::FastForwardOrMerge => BranchIntegrationOperation::Merge,
        };
        self.disabled_reason(operation).is_none().then_some(operation)
    }

    pub fn choose(&mut self, operation: BranchIntegrationOperation) -> bool {
        let enabled = self.disabled_reason(operation).is_none();
        if enabled {
            self.chosen = Some(operation);
        }
        enabled
    }

    pub fn confirm(&self) -> Result<BranchIntegrationRequest, OperationRefusal> {
        let operation = self.chosen.ok_or(OperationRefusal::NoChoice)?;
        let candidate = self.candidate().ok_or(OperationRefusal::NoCandidate)?;
        Ok(BranchIntegrationRequest {
            source_ref: self.preview.source_ref.clone(),
            target_ref: candidate.target_ref.clone(),
            expected_source_oid: self.preview.source_oid.clone(),
            expected_target_oid: candidate.target_oid.clone(),
            operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub index: usize,
    pub label: String,
    pub resumable: bool,
}

pub fn session_rows(sessions: &[BranchIntegrationSession]) -> Vec<SessionRow> {
    sessions
        .iter()
        .enumerate()
        .map(|(index, session)| SessionRow {
            index,
            label: copy::session_label(
                &session.request.source_ref,
                &session.request.target_ref,
                integration_label(session.request.operation).as_str(),
            ),
            resumable: session.unavailable_reason.is_none(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryRow {
    pub index: usize,
    pub label: String,
    pub details: Vec<String>,
    pub can_continue: bool,
    pub can_abort: bool,
    pub aborted: bool,
}

fn phase_label(phase: RebaseRecoveryPhase) -> ::texts::Text {
    match phase {
        RebaseRecoveryPhase::Replay => copy::RECOVERY_PHASE_REPLAY,
        RebaseRecoveryPhase::Applying => copy::RECOVERY_PHASE_APPLYING,
        RebaseRecoveryPhase::Committing => copy::RECOVERY_PHASE_COMMITTING,
        RebaseRecoveryPhase::Conflict => copy::RECOVERY_PHASE_CONFLICT,
        RebaseRecoveryPhase::Edit => copy::RECOVERY_PHASE_EDIT,
        RebaseRecoveryPhase::Publishing => copy::RECOVERY_PHASE_PUBLISHING,
        RebaseRecoveryPhase::Aborted => copy::RECOVERY_PHASE_ABORTED,
    }
}

fn sequencer_details(recovery: &RebaseRecovery) -> Vec<String> {
    let execution = &recovery.execution;
    let mut details = vec![
        phase_label(recovery.phase).to_owned(),
        copy::recovery_sequencer_head(&execution.sequencer_head_oid),
        copy::recovery_applied(execution.applied_step_count),
    ];
    if let Some(pause) = &execution.pause {
        details.push(copy::recovery_sequencer_path(&pause.sequencer_path));
        details.push(copy::recovery_stopped(&pause.edit_commit_oid));
        details.push(copy::recovery_next(pause.next_step_index));
    }
    details
}

pub fn recovery_rows(entries: &[RebaseRecoveryEntry]) -> Vec<RecoveryRow> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            RebaseRecoveryEntry::Available(recovery) => RecoveryRow {
                index,
                label: recovery.detail.clone(),
                details: sequencer_details(recovery),
                can_continue: recovery.can_continue,
                can_abort: recovery.can_abort,
                aborted: recovery.phase == RebaseRecoveryPhase::Aborted,
            },
            RebaseRecoveryEntry::Unavailable(unavailable) => RecoveryRow {
                index,
                label: unavailable.detail.clone(),
                details: vec![copy::recovery_sequencer_path(&unavailable.sequencer_path)],
                can_continue: false,
                can_abort: false,
                aborted: false,
            },
        })
        .collect()
}

pub fn recovery_plan(
    entries: &[RebaseRecoveryEntry],
    index: usize,
    action: OperationAction,
) -> Result<OperationPlan, OperationRefusal> {
    let Some(RebaseRecoveryEntry::Available(recovery)) = entries.get(index) else {
        return Err(OperationRefusal::RecoveryUnavailable);
    };
    let pause = recovery.execution.pause.clone().ok_or(OperationRefusal::RecoveryUnavailable)?;
    let (operation, job, failure) = match action {
        OperationAction::Continue if recovery.can_continue => (
            MutationOperation::ContinueRebase { pause },
            copy::JOB_CONTINUING,
            copy::CONTINUE_FAILED,
        ),
        OperationAction::Abort if recovery.can_abort => {
            (MutationOperation::AbortRebase { pause }, copy::JOB_ABORTING, copy::ABORT_FAILED)
        }
        _ => return Err(OperationRefusal::ActionUnsupported),
    };
    Ok(OperationPlan { operations: vec![operation], job: job.as_str(), failure: failure.as_str() })
}

pub fn session_abort_plan(
    sessions: &[BranchIntegrationSession],
    index: usize,
) -> Result<OperationPlan, OperationRefusal> {
    let session = sessions
        .get(index)
        .filter(|session| session.unavailable_reason.is_none())
        .ok_or(OperationRefusal::SessionUnavailable)?;
    let request = session.request.clone();
    let operation = match (session.pause.clone(), session.source_worktree_path.clone()) {
        (Some(pause), Some(source_worktree_path)) => {
            MutationOperation::AbortBranchIntegrationRebase { source_worktree_path, request, pause }
        }
        (None, None) => MutationOperation::AbortBranchIntegrationMerge {
            worktree_path: session.worktree_path.clone(),
            request,
        },
        _ => return Err(OperationRefusal::SessionUnavailable),
    };
    Ok(OperationPlan {
        operations: vec![operation],
        job: copy::JOB_ABORTING.as_str(),
        failure: copy::ABORT_FAILED.as_str(),
    })
}

impl OperationPlan {
    pub fn with_merge_message(mut self, written: Option<String>) -> Self {
        for operation in &mut self.operations {
            if let MutationOperation::ContinueMerge { message, .. } = operation {
                message.clone_from(&written);
            }
        }
        self
    }

    pub fn with_step_message(mut self, written: Option<RebaseStepMessage>) -> Self {
        for operation in &mut self.operations {
            if let MutationOperation::ContinueNativeRebase { message } = operation {
                message.clone_from(&written);
            }
        }
        self
    }
}

pub fn integration_leftover(result: &MutationResult) -> Option<&IntegrationLeftover> {
    match result {
        MutationResult::ContinueBranchIntegrationMerge(outcome)
        | MutationResult::ContinueBranchIntegrationRebase(outcome) => outcome.leftover(),
        _ => None,
    }
}

pub fn merge_local_changes(result: &MutationResult) -> Option<&SwitchReturnOutcome> {
    match result {
        MutationResult::StartMerge(merge)
        | MutationResult::ContinueMerge(merge)
        | MutationResult::AbortMerge(merge) => merge.local_changes.as_ref(),
        _ => None,
    }
}

pub fn finish_plan(
    kind: OperationKind,
    action: OperationAction,
    token: Option<MergeRecoveryToken>,
) -> Result<OperationPlan, OperationRefusal> {
    let (operation, job, failure) = match (kind, action) {
        (OperationKind::Merge, OperationAction::Continue) => (
            MutationOperation::ContinueMerge {
                expected: token.ok_or(OperationRefusal::NoMergeSession)?,
                resolution_paths: Vec::new(),
                message: None,
                cleanup: false,
            },
            copy::JOB_CONTINUING,
            copy::CONTINUE_FAILED,
        ),
        (OperationKind::Merge, OperationAction::Abort) => (
            MutationOperation::AbortMerge {
                expected: token.ok_or(OperationRefusal::NoMergeSession)?,
                discard: false,
                confirm_without_backup: false,
                confirmed_unsaved_paths: Vec::new(),
                keep_changes: false,
            },
            copy::JOB_ABORTING,
            copy::ABORT_FAILED,
        ),
        (OperationKind::Rebase, OperationAction::Continue) => (
            MutationOperation::ContinueNativeRebase { message: None },
            copy::JOB_CONTINUING,
            copy::CONTINUE_FAILED,
        ),
        (OperationKind::Rebase, OperationAction::Skip) => {
            (MutationOperation::SkipNativeRebase {}, copy::JOB_SKIPPING, copy::SKIP_FAILED)
        }
        (OperationKind::Rebase, OperationAction::Abort) => (
            MutationOperation::AbortNativeRebase {
                keep_changes: false,
                confirm_without_backup: false,
                confirmed_unsaved_paths: Vec::new(),
            },
            copy::JOB_ABORTING,
            copy::ABORT_FAILED,
        ),
        (OperationKind::CherryPick, OperationAction::Continue) => {
            (MutationOperation::ContinueCherryPick {}, copy::JOB_CONTINUING, copy::CONTINUE_FAILED)
        }
        (OperationKind::CherryPick, OperationAction::Skip) => {
            (MutationOperation::SkipCherryPick {}, copy::JOB_SKIPPING, copy::SKIP_FAILED)
        }
        (OperationKind::CherryPick, OperationAction::Abort) => {
            (MutationOperation::AbortCherryPick {}, copy::JOB_ABORTING, copy::ABORT_FAILED)
        }
        (OperationKind::Revert, OperationAction::Continue) => {
            (MutationOperation::ContinueRevert {}, copy::JOB_CONTINUING, copy::CONTINUE_FAILED)
        }
        (OperationKind::CherryPick | OperationKind::Revert, OperationAction::Forget) => {
            (MutationOperation::ForgetSequence {}, copy::JOB_FORGETTING, copy::FORGET_FAILED)
        }
        (OperationKind::Revert, OperationAction::Abort) => {
            (MutationOperation::AbortRevert {}, copy::JOB_ABORTING, copy::ABORT_FAILED)
        }
        _ => return Err(OperationRefusal::ActionUnsupported),
    };
    Ok(OperationPlan { operations: vec![operation], job: job.as_str(), failure: failure.as_str() })
}

pub fn submit_plan(conflicts: &ConflictsModel) -> Result<OperationPlan, OperationRefusal> {
    let operations = match conflicts.scope() {
        ConflictScope::Repository | ConflictScope::Stash(_) | ConflictScope::Worktree(_) => {
            vec![MutationOperation::ResolveConflicts { resolutions: conflicts.resolutions()? }]
        }
        ConflictScope::Session(session) => {
            if session.unavailable_reason.is_some() {
                return Err(OperationRefusal::SessionUnavailable);
            }
            let resume = match (&session.pause, &session.source_worktree_path) {
                (Some(pause), Some(source)) => MutationOperation::ContinueBranchIntegrationRebase {
                    source_worktree_path: source.clone(),
                    request: session.request.clone(),
                    pause: pause.clone(),
                },
                (Some(_), None) => return Err(OperationRefusal::SessionUnavailable),
                (None, _) => MutationOperation::ContinueBranchIntegrationMerge {
                    worktree_path: session.worktree_path.clone(),
                    request: session.request.clone(),
                },
            };
            // a refused signature leaves only Continue to do.
            if session.pause.is_some() && conflicts.files().is_empty() {
                vec![resume]
            } else {
                let resolve = MutationOperation::ResolveBranchIntegrationConflicts {
                    source_worktree_path: session.source_worktree_path.clone(),
                    worktree_path: session.worktree_path.clone(),
                    request: session.request.clone(),
                    pause: session.pause.clone(),
                    resolutions: conflicts.resolutions()?,
                };
                vec![resolve, resume]
            }
        }
    };
    Ok(OperationPlan {
        operations,
        job: copy::JOB_RESOLVING_CONFLICTS.as_str(),
        failure: copy::CONFLICTS_RESOLVE_FAILED.as_str(),
    })
}

pub fn session_from_outcome(
    outcome: &BranchIntegrationOutcome,
    request: &BranchIntegrationRequest,
) -> Option<BranchIntegrationSession> {
    match outcome {
        BranchIntegrationOutcome::Conflicted {
            worktree_path, source_worktree_path, pause, ..
        } => Some(BranchIntegrationSession {
            request: request.clone(),
            worktree_path: worktree_path.clone(),
            source_worktree_path: source_worktree_path.clone(),
            pause: pause.clone(),
            unavailable_reason: None,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationOutcome {
    Completed,
    Conflicted(Option<Box<BranchIntegrationSession>>),
    Paused,
    HeadKept(String),
}

fn result_outcome(
    result: &MutationResult,
    request: Option<&BranchIntegrationRequest>,
) -> OperationOutcome {
    match result {
        MutationResult::StartMerge(merge)
        | MutationResult::ContinueMerge(merge)
        | MutationResult::AbortMerge(merge) => match merge.status {
            MergeStatus::Conflicted => OperationOutcome::Conflicted(None),
            MergeStatus::Paused => OperationOutcome::Paused,
            _ => OperationOutcome::Completed,
        },
        MutationResult::CherryPickCommits(outcome)
        | MutationResult::ContinueCherryPick(outcome)
        | MutationResult::SkipCherryPick(outcome) => match outcome.conflict {
            Some(_) => OperationOutcome::Conflicted(None),
            None => OperationOutcome::Completed,
        },
        MutationResult::AbortCherryPick(CommitOutcome { stderr: Some(detail), .. })
        | MutationResult::AbortRevert(CommitOutcome { stderr: Some(detail), .. }) => {
            OperationOutcome::HeadKept(detail.clone())
        }
        MutationResult::IntegrateBranches(outcome)
        | MutationResult::ContinueBranchIntegrationMerge(outcome)
        | MutationResult::ContinueBranchIntegrationRebase(outcome) => match outcome {
            BranchIntegrationOutcome::Conflicted { .. } => OperationOutcome::Conflicted(
                request.and_then(|request| session_from_outcome(outcome, request)).map(Box::new),
            ),
            _ => OperationOutcome::Completed,
        },
        MutationResult::ExecuteRebase(execution)
        | MutationResult::RunNativeRebase(execution)
        | MutationResult::ContinueRebase(execution)
        | MutationResult::HistoryEdit(execution) => match execution.pause {
            Some(_) => OperationOutcome::Paused,
            None => OperationOutcome::Completed,
        },
        _ => OperationOutcome::Completed,
    }
}

pub fn ends_conflicts(
    operation: &MutationOperation,
    repository: &Path,
    target: &Path,
    scope: &ConflictScope,
) -> bool {
    let operation = operation.guarded();
    match (operation, scope) {
        (
            MutationOperation::ResolveBranchIntegrationConflicts { worktree_path, request, .. }
            | MutationOperation::ContinueBranchIntegrationMerge { worktree_path, request }
            | MutationOperation::AbortBranchIntegrationMerge { worktree_path, request },
            ConflictScope::Session(session),
        ) => return *worktree_path == session.worktree_path && *request == session.request,
        (
            MutationOperation::ContinueBranchIntegrationRebase {
                source_worktree_path,
                pause,
                request,
            }
            | MutationOperation::AbortBranchIntegrationRebase {
                source_worktree_path,
                pause,
                request,
            },
            ConflictScope::Session(session),
        ) => {
            return session.pause.as_ref() == Some(pause)
                && session.source_worktree_path.as_ref() == Some(source_worktree_path)
                && *request == session.request;
        }
        (
            MutationOperation::ContinueRebase { pause } | MutationOperation::AbortRebase { pause },
            ConflictScope::Session(session),
        ) => {
            return session.pause.as_ref() == Some(pause)
                && session.source_worktree_path.as_deref().map(Path::new) == Some(target);
        }
        (_, ConflictScope::Session(_)) => return false,
        (_, ConflictScope::Repository | ConflictScope::Stash(_)) if target != repository => {
            return false;
        }
        (_, ConflictScope::Worktree(path)) if target != path => return false,
        _ => {}
    }
    matches!(
        operation,
        MutationOperation::ResolveConflicts { .. }
            | MutationOperation::ContinueNativeRebase { .. }
            | MutationOperation::SkipNativeRebase { .. }
            | MutationOperation::AbortNativeRebase { .. }
            | MutationOperation::ContinueRebase { .. }
            | MutationOperation::AbortRebase { .. }
            | MutationOperation::ContinueMerge { .. }
            | MutationOperation::AbortMerge { .. }
            | MutationOperation::ContinueRevert { .. }
            | MutationOperation::AbortRevert { .. }
            | MutationOperation::ContinueCherryPick { .. }
            | MutationOperation::SkipCherryPick { .. }
            | MutationOperation::AbortCherryPick { .. }
    )
}

pub fn classify_results(
    results: &[MutationResult],
    request: Option<&BranchIntegrationRequest>,
) -> OperationOutcome {
    let outcomes: Vec<OperationOutcome> =
        results.iter().map(|result| result_outcome(result, request)).collect();
    if let Some(conflicted) =
        outcomes.iter().find(|outcome| matches!(outcome, OperationOutcome::Conflicted(_)))
    {
        return conflicted.clone();
    }
    if let Some(kept) =
        outcomes.iter().find(|outcome| matches!(outcome, OperationOutcome::HeadKept(_)))
    {
        return kept.clone();
    }
    if outcomes.contains(&OperationOutcome::Paused) {
        return OperationOutcome::Paused;
    }
    OperationOutcome::Completed
}

#[derive(Debug, Default)]
pub struct OperationsModel {
    pub dialog: Option<IntegrationDialog>,
    pub sessions: Vec<BranchIntegrationSession>,
    pub recoveries: Vec<RebaseRecoveryEntry>,
    pub conflicts: Option<ConflictsModel>,
    pub conflicts_leave_confirm: bool,
    pub rebase: Option<RebaseDraft>,
    pub replacement: Option<RebaseDraft>,
    pub abort_confirmation: Option<usize>,
    pub session_abort: Option<usize>,
    pub confirming_abort: bool,
    pub build_epoch: u32,
    conflicts_epoch: u64,
    lost_choices: Vec<String>,
    pub job: Option<(u64, OperationKind, Option<OpenSequence>, bool)>,
}

impl OperationsModel {
    pub fn panel_open(&self) -> bool {
        self.dialog.is_some() || self.conflicts.is_some() || self.rebase.is_some()
    }

    pub fn close_all(&mut self) {
        self.close_conflicts();
        self.close_others();
    }

    pub fn close_all_keeping_choices(&mut self) {
        if self.conflicts.as_ref().is_none_or(|shown| !shown.has_choices()) {
            self.close_conflicts();
        }
        self.close_others();
    }

    fn close_others(&mut self) {
        self.dialog = None;
        self.conflicts_leave_confirm = false;
        self.abort_confirmation = None;
        self.session_abort = None;
        self.confirming_abort = false;
        self.discard_rebase();
    }

    pub fn close_conflicts(&mut self) {
        self.conflicts_epoch = self.conflicts_epoch.wrapping_add(1);
        self.conflicts = None;
    }

    pub fn begin_conflicts_load(&mut self) -> u64 {
        self.conflicts_epoch = self.conflicts_epoch.wrapping_add(1);
        self.conflicts_epoch
    }

    pub fn finish_conflicts_load(
        &mut self,
        epoch: u64,
        scope: ConflictScope,
        conflicts: &[shared_types::MergeConflict],
    ) -> bool {
        if self.conflicts_epoch != epoch {
            return false;
        }
        if conflicts.is_empty() && matches!(scope, ConflictScope::Stash(_)) {
            if self.conflicts.as_ref().is_some_and(|shown| *shown.scope() == scope) {
                self.close_conflicts();
            }
            return false;
        }
        let mut loaded = ConflictsModel::new(scope, conflicts);
        if let Some(previous) = &self.conflicts
            && previous.scope() == loaded.scope()
        {
            self.lost_choices = loaded.carry_choices(previous);
        }
        self.conflicts = Some(loaded);
        self.conflicts_leave_confirm = false;
        self.dialog = None;
        true
    }

    pub fn take_lost_choices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lost_choices)
    }

    pub fn close_finished(&mut self, ends_conflicts: bool) {
        if ends_conflicts {
            self.close_all();
        } else {
            self.close_others();
        }
    }

    pub fn discard_rebase(&mut self) {
        self.rebase = None;
        self.replacement = None;
        self.build_epoch = self.build_epoch.wrapping_add(1);
    }
}
