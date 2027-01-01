use crate::support::branch;
use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CoalescedRead, ConflictScope, ConflictSide, ConflictsModel, HistoryReorder, HunkChoice,
    HunkState, OperationAction, OperationContext, OperationKind, OperationOutcome, OperationPlan,
    OperationRefusal, OperationsModel, RebaseDraft, ReorderOutcome, ReorderReason, RepositoryData,
    StepMove, classify_results, ends_conflicts, finish_plan, merge_local_changes,
    mutation_unavailable_reason, recovery_plan, session_abort_plan, submit_plan,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::history_reorder::{
    HistoryReorderPreflight, HistoryReorderRefusal, HistoryReorderRow, HistoryReorderRowRefusal,
};
use shared_types::{
    BranchIntegrationOperation, BranchIntegrationRequest, BranchIntegrationSession,
    CherryPickOutcome, CommitOutcome, ConflictBlob, ConflictEditor, ConflictEditorHunk,
    ConflictHunk, ConflictResolutionChoice, DiscardCaptureOutcome, MergeCleanup, MergeConflict,
    MergeOutcome, MergeRecoveryToken, MergeStatus, RebaseAction, RebaseExecution, RebasePause,
    RebasePlan, RebaseRecovery, RebaseRecoveryEntry, RebaseRecoveryPhase,
    RebaseRecoveryUnavailable, RebaseRecoveryUnavailableReason, RebaseStep,
    RepositoryUnavailableReason, SwitchReturnOutcome, SwitchReturnStatus,
    WorktreeUnavailableReason,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const HEAD_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const FEATURE_OID: &str = "fedcba9876543210fedcba9876543210fedcba98";
const FEATURE_ID: &str = "branch:refs/heads/feature";
const MAIN_ID: &str = "branch:refs/heads/main";
const WORKTREE: &str = "/worktrees/integration";
const EXPECTED_STEPS: usize = 3;
const EXPECTED_FILES: usize = 2;

fn data() -> RepositoryData {
    crate::support::repository_data(vec![
        branch("main", true, HEAD_OID),
        branch("feature", false, FEATURE_OID),
    ])
}

fn context<'a>(
    data: &'a RepositoryData,
    selected_ref: Option<&'a str>,
    selected_commit: Option<&'a str>,
) -> OperationContext<'a> {
    OperationContext { data, selected_ref, selected_commit }
}

fn step(action: RebaseAction, oid: &str) -> RebaseStep {
    RebaseStep {
        action,
        commit_oid: oid.to_owned(),
        message: None,
        author: None,
        timestamp: None,
        offset_minutes: 0,
    }
}

fn plan() -> RebasePlan {
    RebasePlan {
        upstream_oid: HEAD_OID.to_owned(),
        head_oid: FEATURE_OID.to_owned(),
        steps: vec![
            step(RebaseAction::Pick, "aaaaaaaaaaaa"),
            step(RebaseAction::Pick, "bbbbbbbbbbbb"),
            step(RebaseAction::Pick, "cccccccccccc"),
        ],
    }
}

fn blob(text: &str) -> ConflictBlob {
    ConflictBlob { oid: HEAD_OID.to_owned(), mode: 0o100644, content: text.as_bytes().to_vec() }
}

fn conflict(path: &str, ours: Option<ConflictBlob>, theirs: Option<ConflictBlob>) -> MergeConflict {
    MergeConflict {
        side_labels: [None, None],
        workdir_oid: None,
        path: path.to_owned(),
        ancestor: None,
        ours,
        theirs,
        hunks: vec![ConflictHunk {
            ancestor: None,
            ours: Vec::new(),
            theirs: Vec::new(),
            ours_start: 1,
            ours_end: 2,
            theirs_start: 0,
            theirs_end: 1,
            marker_start_line: 0,
            marker_end_line: 0,
            ours_label: String::new(),
            theirs_label: String::new(),
        }],
        editor: None,
        sides_only: None,
    }
}

fn conflict_hunk() -> ConflictHunk {
    ConflictHunk {
        ancestor: Some(b"base\n".to_vec()),
        ours: b"ours\n".to_vec(),
        theirs: b"theirs\n".to_vec(),
        ours_start: 1,
        ours_end: 2,
        theirs_start: 1,
        theirs_end: 2,
        marker_start_line: 0,
        marker_end_line: 0,
        ours_label: String::new(),
        theirs_label: String::new(),
    }
}

fn editable_conflict() -> MergeConflict {
    MergeConflict {
        side_labels: [None, None],
        workdir_oid: None,
        path: "e.rs".to_owned(),
        ancestor: Some(blob("a\nbase\nz\n")),
        ours: Some(blob("a\nours\nz\n")),
        theirs: Some(blob("a\ntheirs\nz\n")),
        hunks: vec![conflict_hunk()],
        editor: Some(ConflictEditor {
            content: b"a\nours\nz\n".to_vec(),
            hunks: vec![ConflictEditorHunk { start_line: 1, end_line: 2 }],
            ours_provenance: Vec::new(),
            theirs_provenance: Vec::new(),
        }),
        sides_only: None,
    }
}

fn merged_content(model: &ConflictsModel) -> Vec<u8> {
    let resolutions = model.resolutions().expect("resolved");
    assert_eq!(resolutions.len(), 1);
    let ConflictResolutionChoice::Merged { content } = &resolutions[0].choice else {
        panic!("merged resolution");
    };
    content.clone()
}

fn conflicts() -> Vec<MergeConflict> {
    vec![
        conflict("a.rs", Some(blob("one\ntwo\nthree")), Some(blob("uno\ntwo\nthree"))),
        conflict("b.bin", Some(ConflictBlob { content: vec![0xff, 0xfe], ..blob("") }), None),
    ]
}

fn request(operation: BranchIntegrationOperation) -> BranchIntegrationRequest {
    BranchIntegrationRequest {
        source_ref: "refs/heads/feature".to_owned(),
        target_ref: "refs/heads/main".to_owned(),
        expected_source_oid: FEATURE_OID.to_owned(),
        expected_target_oid: HEAD_OID.to_owned(),
        operation,
    }
}

fn session(
    operation: BranchIntegrationOperation,
    pause: Option<RebasePause>,
    source_worktree_path: Option<String>,
    unavailable_reason: Option<WorktreeUnavailableReason>,
) -> BranchIntegrationSession {
    BranchIntegrationSession {
        request: request(operation),
        worktree_path: WORKTREE.to_owned(),
        source_worktree_path,
        pause,
        unavailable_reason,
    }
}

fn pause() -> RebasePause {
    RebasePause {
        sequencer_path: "/seq".to_owned(),
        edit_commit_oid: FEATURE_OID.to_owned(),
        next_step_index: 1,
    }
}

fn token() -> MergeRecoveryToken {
    MergeRecoveryToken {
        worktree_path: WORKTREE.to_owned(),
        head_ref: Some("refs/heads/main".to_owned()),
        head_oid: HEAD_OID.to_owned(),
        merge_head_oid: FEATURE_OID.to_owned(),
        orig_head_oid: HEAD_OID.to_owned(),
        merge_head_fingerprint: "fingerprint".to_owned(),
    }
}

#[test]
fn merge_refuses_missing_current_and_unknown_selection() {
    let data = data();
    assert_eq!(context(&data, None, None).merge(false).unwrap_err(), OperationRefusal::NoBranch);
    assert_eq!(
        context(&data, Some("branch:ghost"), None).merge(false).unwrap_err(),
        OperationRefusal::NoBranch
    );
    assert_eq!(
        context(&data, Some(MAIN_ID), None).merge(false).unwrap_err(),
        OperationRefusal::SameBranch
    );
    let detached = RepositoryData { branches: vec![branch("feature", false, FEATURE_OID)], ..data };
    assert_eq!(
        context(&detached, Some(FEATURE_ID), None).merge(false).unwrap_err(),
        OperationRefusal::NoCurrentBranch
    );
}

#[test]
fn in_progress_actions_map_to_the_matching_operation() {
    let cases = [
        (OperationKind::Rebase, OperationAction::Continue),
        (OperationKind::Rebase, OperationAction::Skip),
        (OperationKind::Rebase, OperationAction::Abort),
        (OperationKind::CherryPick, OperationAction::Continue),
        (OperationKind::CherryPick, OperationAction::Skip),
        (OperationKind::CherryPick, OperationAction::Abort),
    ];
    let mut matched_count = 0;
    for (kind, action) in cases {
        let plan = finish_plan(kind, action, None).expect("finish plan");
        let matched = matches!(
            (kind, action, &plan.operations[0]),
            (
                OperationKind::Rebase,
                OperationAction::Continue,
                MutationOperation::ContinueNativeRebase { message: None },
            ) | (
                OperationKind::Rebase,
                OperationAction::Skip,
                MutationOperation::SkipNativeRebase {},
            ) | (
                OperationKind::Rebase,
                OperationAction::Abort,
                MutationOperation::AbortNativeRebase {
                    keep_changes: false,
                    confirm_without_backup: false,
                    ..
                },
            ) | (
                OperationKind::CherryPick,
                OperationAction::Continue,
                MutationOperation::ContinueCherryPick {},
            ) | (
                OperationKind::CherryPick,
                OperationAction::Skip,
                MutationOperation::SkipCherryPick {},
            ) | (
                OperationKind::CherryPick,
                OperationAction::Abort,
                MutationOperation::AbortCherryPick {},
            )
        );
        assert!(matched, "{kind:?} {action:?}");
        matched_count += 1;
    }
    let kinds = [OperationKind::Rebase, OperationKind::CherryPick];
    let actions = [OperationAction::Continue, OperationAction::Skip, OperationAction::Abort];
    assert_eq!(matched_count, kinds.len() * actions.len());
}

#[test]
fn merge_finish_needs_a_token_and_refuses_skip() {
    assert_eq!(
        finish_plan(OperationKind::Merge, OperationAction::Continue, None).unwrap_err(),
        OperationRefusal::NoMergeSession
    );
    let plan = finish_plan(OperationKind::Merge, OperationAction::Abort, Some(token()))
        .expect("abort plan");
    assert!(matches!(&plan.operations[0], MutationOperation::AbortMerge { discard: false, .. }));
    assert_eq!(
        finish_plan(OperationKind::Merge, OperationAction::Integrate, Some(token())).unwrap_err(),
        OperationRefusal::ActionUnsupported
    );
}

#[test]
fn conflict_headers_keep_known_revisions_without_markers() {
    let mut conflicts = conflicts();
    assert_eq!(conflicts.len(), EXPECTED_FILES);
    for conflict in &mut conflicts {
        conflict.hunks.clear();
        conflict.side_labels = [Some("feature/topic".to_owned()), Some(FEATURE_OID.to_owned())];
    }
    let model = ConflictsModel::new(ConflictScope::Repository, &conflicts);
    assert_eq!(model.files().len(), conflicts.len());
    assert!(model.files().iter().all(|file| {
        file.title(ConflictSide::Ours) == "feature/topic"
            && file.title(ConflictSide::Theirs) == FEATURE_OID
    }));
    let model = ConflictsModel::new(
        ConflictScope::Session(Box::new(session(
            BranchIntegrationOperation::Rebase,
            Some(pause()),
            None,
            None,
        ))),
        &conflicts,
    );
    assert_eq!(model.files().len(), conflicts.len());
    assert!(model.files().iter().all(|file| {
        file.title(ConflictSide::Ours) == "feature/topic"
            && file.title(ConflictSide::Theirs) == FEATURE_OID
    }));
}

#[test]
fn conflict_side_selection_resolves_each_file() {
    let mut model = ConflictsModel::new(ConflictScope::Repository, &conflicts());
    assert_eq!(model.files().len(), EXPECTED_FILES);
    assert_eq!(model.resolutions().unwrap_err(), OperationRefusal::Unresolved);
    assert!(model.choose(ConflictSide::Ours));
    assert_eq!(model.resolved(), 1);
    assert_eq!(model.resolutions().unwrap_err(), OperationRefusal::Unresolved);
    assert!(model.select(1));
    assert!(model.choose(ConflictSide::Theirs));
    let resolutions = model.resolutions().expect("all resolved");
    assert_eq!(resolutions.len(), EXPECTED_FILES);
    assert_eq!(resolutions[0].path, "a.rs");
    assert!(!model.select(EXPECTED_FILES));
}

#[test]
fn session_conflict_submit_resolves_then_continues_the_matching_flow() {
    let resolve_all = |scope: ConflictScope| {
        let mut model = ConflictsModel::new(scope, &conflicts());
        model.choose(ConflictSide::Theirs);
        model.select(1);
        model.choose(ConflictSide::Theirs);
        submit_plan(&model)
    };
    let merge = session(BranchIntegrationOperation::Merge, None, None, None);
    let plan = resolve_all(ConflictScope::Session(Box::new(merge))).expect("merge session");
    assert_eq!(plan.operations.len(), 2);
    assert!(matches!(
        &plan.operations[0],
        MutationOperation::ResolveBranchIntegrationConflicts { .. }
    ));
    assert!(matches!(
        &plan.operations[1],
        MutationOperation::ContinueBranchIntegrationMerge { .. }
    ));
    let rebase = session(
        BranchIntegrationOperation::Rebase,
        Some(pause()),
        Some("/worktrees/source".to_owned()),
        None,
    );
    let plan = resolve_all(ConflictScope::Session(Box::new(rebase))).expect("rebase session");
    assert!(matches!(
        &plan.operations[1],
        MutationOperation::ContinueBranchIntegrationRebase { .. }
    ));
    let orphaned = session(BranchIntegrationOperation::Rebase, Some(pause()), None, None);
    assert_eq!(
        resolve_all(ConflictScope::Session(Box::new(orphaned))).unwrap_err(),
        OperationRefusal::SessionUnavailable
    );
    let gone = session(
        BranchIntegrationOperation::Merge,
        None,
        None,
        Some(WorktreeUnavailableReason::Missing),
    );
    assert_eq!(
        resolve_all(ConflictScope::Session(Box::new(gone))).unwrap_err(),
        OperationRefusal::SessionUnavailable
    );
}

#[test]
fn a_solved_session_rebase_submits_only_the_continue() {
    let solved = session(
        BranchIntegrationOperation::Rebase,
        Some(pause()),
        Some("/worktrees/source".to_owned()),
        None,
    );
    let model = ConflictsModel::new(ConflictScope::Session(Box::new(solved)), &[]);

    let plan = submit_plan(&model).expect("continue alone");

    assert!(model.can_submit());
    assert!(matches!(
        plan.operations.as_slice(),
        [MutationOperation::ContinueBranchIntegrationRebase { .. }]
    ));
}

#[test]
fn a_recovered_session_aborts_its_own_kind_of_integration() {
    let sessions = [
        session(
            BranchIntegrationOperation::Rebase,
            Some(pause()),
            Some("/worktrees/source".to_owned()),
            None,
        ),
        session(BranchIntegrationOperation::Merge, None, None, None),
        session(
            BranchIntegrationOperation::Merge,
            None,
            None,
            Some(WorktreeUnavailableReason::Missing),
        ),
    ];
    let abort = |index| session_abort_plan(&sessions, index).map(|plan| plan.operations);

    assert!(matches!(
        abort(0).expect("rebase").as_slice(),
        [MutationOperation::AbortBranchIntegrationRebase { .. }]
    ));
    assert!(matches!(
        abort(1).expect("merge").as_slice(),
        [MutationOperation::AbortBranchIntegrationMerge { .. }]
    ));
    assert_eq!(abort(2).unwrap_err(), OperationRefusal::SessionUnavailable);
}

#[test]
fn rebase_draft_cycles_actions_and_reorders_steps() {
    let mut draft = RebaseDraft::new(plan()).expect("draft");
    let rows = draft.rows();
    assert_eq!(rows.len(), EXPECTED_STEPS);
    assert!(!rows[0].can_up && rows[0].can_down);
    assert!(rows[2].can_up && !rows[2].can_down);
    assert_eq!(rows[0].short, "aaaaaaa");
    assert!(draft.set_action(1, RebaseAction::Reword));
    assert_eq!(draft.rows()[1].label, copy::REBASE_REWORD.as_str());
    assert!(draft.set_action(1, RebaseAction::Edit));
    assert_eq!(draft.rows()[1].label, copy::REBASE_EDIT.as_str());
    assert!(draft.set_action(1, RebaseAction::Squash));
    assert!(draft.rows()[1].folds);
    assert!(draft.set_action(1, RebaseAction::Drop));
    assert!(draft.rows()[1].dropped);
    assert!(draft.set_action(1, RebaseAction::Pick));
    assert_eq!(draft.rows()[1].label, copy::REBASE_PICK.as_str());
    assert!(!draft.set_action(EXPECTED_STEPS, RebaseAction::Pick));
    assert!(draft.move_step(0, StepMove::Down));
    assert_eq!(draft.rows()[0].short, "bbbbbbb");
    assert!(!draft.move_step(0, StepMove::Up));
    assert!(!draft.move_step(EXPECTED_STEPS - 1, StepMove::Down));
}

#[test]
fn rebase_draft_builds_the_execute_operation_and_refuses_folding_first() {
    let mut draft = RebaseDraft::new(plan()).expect("draft");
    let built = draft.execute().expect("execute plan");
    assert!(matches!(
        &built.operations[0],
        MutationOperation::ExecuteRebase { plan } if plan.steps.len() == EXPECTED_STEPS
    ));
    draft.set_action(0, RebaseAction::Squash);
    assert_eq!(draft.execute().unwrap_err(), OperationRefusal::FirstStepFolds);
    let empty = RebasePlan { steps: Vec::new(), ..plan() };
    assert_eq!(RebaseDraft::new(empty).unwrap_err(), OperationRefusal::EmptyRebase);
}

#[test]
fn reword_without_a_message_is_refused() {
    let mut draft = RebaseDraft::new(plan()).expect("draft");
    assert!(draft.set_action(2, RebaseAction::Reword));
    assert!(draft.begin_edit(2));
    assert_eq!(draft.rows()[2].message.as_deref(), Some(""));
    assert_eq!(draft.execute().unwrap_err(), OperationRefusal::BlankRewordMessage);
    assert!(draft.set_editing_text("  \n".to_owned()));
    assert_eq!(draft.execute().unwrap_err(), OperationRefusal::BlankRewordMessage);
    assert!(draft.set_editing_text("subject".to_owned()));
    assert!(draft.execute().is_ok());
    assert!(!OperationRefusal::BlankRewordMessage.line().is_empty());
}

#[test]
fn vanished_or_denied_repositories_still_mark_mutations_unavailable() {
    let missing = Error::RepositoryNotFound { path: "/gone".into() };
    assert_eq!(mutation_unavailable_reason(&missing), Some(RepositoryUnavailableReason::Missing));
    let denied = Error::PreviewSourceUnavailable {
        reason: PreviewSourceUnavailableReason::PermissionDenied,
        path: "/locked".into(),
    };
    assert_eq!(
        mutation_unavailable_reason(&denied),
        Some(RepositoryUnavailableReason::PermissionDenied)
    );
}

fn merge_result(status: MergeStatus) -> MutationResult {
    MutationResult::StartMerge(MergeOutcome {
        local_changes: None,
        status,
        head_oid: HEAD_OID.to_owned(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

#[test]
fn every_way_to_end_a_merge_tells_about_the_saved_changes() {
    let mut told = 0;
    for wrap in
        [MutationResult::StartMerge, MutationResult::ContinueMerge, MutationResult::AbortMerge]
    {
        let MutationResult::StartMerge(mut merge) = merge_result(MergeStatus::Merged) else {
            panic!("merge_result must be a merge");
        };
        assert!(merge_local_changes(&wrap(merge.clone())).is_none());
        merge.local_changes = Some(SwitchReturnOutcome {
            stash_oid: FEATURE_OID.to_owned(),
            status: SwitchReturnStatus::Kept,
            detail: None,
        });
        let result = wrap(merge);
        let line = copy::local_changes_detail(merge_local_changes(&result).unwrap());
        assert!(line.contains(&FEATURE_OID[..7]), "{line}");
        told += 1;
    }
    assert_eq!(told, 3);
    assert!(merge_local_changes(&rebase_result(false)).is_none());
}

fn rebase_result(paused: bool) -> MutationResult {
    MutationResult::ExecuteRebase(RebaseExecution {
        sequencer_head_oid: HEAD_OID.to_owned(),
        applied_step_count: 1,
        conflicted_commit_count: 0,
        pause: paused.then(pause),
    })
}

#[test]
fn a_conflict_anywhere_in_the_plan_outranks_a_pause_and_success() {
    let commit = pick_result(None);
    let results = [commit, rebase_result(true), merge_result(MergeStatus::Conflicted)];
    assert_eq!(classify_results(&results, None), OperationOutcome::Conflicted(None));
    assert_eq!(classify_results(&results[..2], None), OperationOutcome::Paused);
    assert_eq!(classify_results(&results[..1], None), OperationOutcome::Completed);
    assert_eq!(classify_results(&[], None), OperationOutcome::Completed);
}

#[test]
fn hunk_choice_composes_the_merged_result_and_resolves_the_file() {
    let mut model = ConflictsModel::new(ConflictScope::Repository, &[editable_conflict()]);
    let editor = model.files()[0].editor.as_ref().expect("editor");
    assert_eq!(editor.hunks(), 1);
    assert_eq!(editor.hunk_state(0), Some(HunkState::Unresolved));
    assert_eq!(model.resolved(), 0);
    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    let editor = model.files()[0].editor.as_ref().expect("editor");
    assert_eq!(editor.text(), "a\ntheirs\nz\n");
    assert_eq!(editor.hunk_state(0), Some(HunkState::Theirs));
    assert_eq!(model.resolved(), 1);
    assert_eq!(merged_content(&model), b"a\ntheirs\nz\n");
    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Ours)));
    assert_eq!(merged_content(&model), b"a\nours\nz\n");
    assert!(!model.choose_hunk(1, HunkChoice::Side(ConflictSide::Ours)));
}

#[test]
fn edited_result_resolves_as_merged_and_whole_file_choice_discards_it() {
    let mut model = ConflictsModel::new(ConflictScope::Repository, &[editable_conflict()]);
    assert!(model.edit_result("a\nmanual\nz\n".to_owned()));
    let editor = model.files()[0].editor.as_ref().expect("editor");
    assert_eq!(editor.hunk_state(0), Some(HunkState::Edited));
    assert_eq!(merged_content(&model), b"a\nmanual\nz\n");
    assert!(model.choose(ConflictSide::Theirs));
    let resolutions = model.resolutions().expect("resolved");
    assert!(matches!(resolutions[0].choice, ConflictResolutionChoice::Theirs));
    let editor = model.files()[0].editor.as_ref().expect("editor");
    assert_eq!(editor.text(), "a\ntheirs\nz\n");
}

#[test]
fn overlapping_or_unsorted_editor_hunks_refuse_the_result_editor() {
    let cases: [[(usize, usize); 2]; 3] = [[(1, 2), (1, 2)], [(0, 2), (1, 3)], [(2, 3), (0, 1)]];
    for ranges in cases {
        let mut conflict = editable_conflict();
        conflict.hunks = vec![conflict_hunk(), conflict_hunk()];
        conflict.editor = Some(ConflictEditor {
            content: b"a\nours\nz\n".to_vec(),
            hunks: ranges
                .into_iter()
                .map(|(start_line, end_line)| ConflictEditorHunk { start_line, end_line })
                .collect(),
            ours_provenance: Vec::new(),
            theirs_provenance: Vec::new(),
        });
        let model = ConflictsModel::new(ConflictScope::Repository, &[conflict]);
        assert!(model.files()[0].editor.is_none());
    }
}

fn recovery(can_continue: bool, can_abort: bool) -> RebaseRecoveryEntry {
    RebaseRecoveryEntry::Available(RebaseRecovery {
        plan: plan(),
        execution: RebaseExecution {
            sequencer_head_oid: HEAD_OID.to_owned(),
            applied_step_count: 1,
            conflicted_commit_count: 0,
            pause: Some(pause()),
        },
        phase: RebaseRecoveryPhase::Edit,
        can_continue,
        can_abort,
        detail: "paused at an edit".to_owned(),
    })
}

fn unavailable_recovery() -> RebaseRecoveryEntry {
    RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
        registration_path: WORKTREE.to_owned(),
        sequencer_path: "/seq".to_owned(),
        reason: RebaseRecoveryUnavailableReason::SequencerDamaged,
        detail: "sequencer damaged".to_owned(),
    })
}

#[test]
fn paused_rebase_recovery_refuses_unavailable_and_disallowed_actions() {
    let entries = vec![recovery(false, true), unavailable_recovery()];
    assert_eq!(
        recovery_plan(&entries, 0, OperationAction::Continue).unwrap_err(),
        OperationRefusal::ActionUnsupported
    );
    assert_eq!(
        recovery_plan(&entries, 1, OperationAction::Abort).unwrap_err(),
        OperationRefusal::RecoveryUnavailable
    );
    assert_eq!(
        recovery_plan(&entries, 2, OperationAction::Abort).unwrap_err(),
        OperationRefusal::RecoveryUnavailable
    );
    assert!(recovery_plan(&entries, 0, OperationAction::Abort).is_ok());
}

fn pick_result(conflict: Option<&str>) -> MutationResult {
    MutationResult::CherryPickCommits(CherryPickOutcome {
        commit: CommitOutcome { commit_oid: HEAD_OID.to_owned(), stdout: None, stderr: None },
        conflict: conflict.map(str::to_owned),
    })
}

const PUBLISHED_ROW: &str = "aaaaaaaaaaaa";
const MOVABLE_FIRST: &str = "bbbbbbbbbbbb";
const MOVABLE_LAST: &str = "cccccccccccc";

fn reorderable() -> HistoryReorderPreflight {
    let row = |oid: &str, refusal| HistoryReorderRow { commit_oid: oid.to_owned(), refusal };
    HistoryReorderPreflight::Reorderable {
        plan: plan(),
        rows: vec![
            row(PUBLISHED_ROW, Some(HistoryReorderRowRefusal::Published)),
            row(MOVABLE_FIRST, None),
            row(MOVABLE_LAST, None),
        ],
    }
}

fn executed_order(plan: OperationPlan) -> Vec<String> {
    let [MutationOperation::ExecuteRebase { plan }] = plan.operations.as_slice() else {
        panic!("expected a single rebase execution");
    };
    plan.steps.iter().map(|step| step.commit_oid.clone()).collect()
}

#[test]
fn a_reorderable_history_moves_the_dragged_commit_into_the_target_slot() {
    let mut reorder = HistoryReorder::default();
    reorder.apply(reorderable());
    let gate = reorder.gate(None);
    let draggable = [PUBLISHED_ROW, MOVABLE_FIRST, MOVABLE_LAST]
        .into_iter()
        .filter(|sha| gate.refusal(sha).is_none())
        .count();
    assert_eq!(draggable, 2);
    assert_eq!(gate.refusal(PUBLISHED_ROW), Some(ReorderReason::Published));
    assert_eq!(gate.refusal("dddddddddddd"), Some(ReorderReason::Boundary));
    let moved = gate.drop_plan(MOVABLE_FIRST, MOVABLE_LAST).expect("plan").expect("executable");
    assert_eq!(executed_order(moved), [PUBLISHED_ROW, MOVABLE_LAST, MOVABLE_FIRST]);
    assert!(gate.drop_plan(MOVABLE_FIRST, MOVABLE_FIRST).is_none());
    assert!(gate.drop_plan(PUBLISHED_ROW, MOVABLE_LAST).is_none());
    assert!(gate.drop_plan(MOVABLE_FIRST, PUBLISHED_ROW).is_none());
}

#[test]
fn a_refused_or_blocked_history_never_yields_a_drop_plan() {
    let mut reorder = HistoryReorder::default();
    assert_eq!(reorder.gate(None).refusal(MOVABLE_FIRST), Some(ReorderReason::Checking));
    reorder
        .apply(HistoryReorderPreflight::Refused { reason: HistoryReorderRefusal::BehindUpstream });
    assert_eq!(reorder.gate(None).refusal(MOVABLE_FIRST), Some(ReorderReason::BehindUpstream));
    assert!(reorder.gate(None).drop_plan(MOVABLE_FIRST, MOVABLE_LAST).is_none());
    reorder.apply(reorderable());
    let blocked = reorder.gate(Some(ReorderReason::Draft));
    assert_eq!(blocked.refusal(MOVABLE_FIRST), Some(ReorderReason::Draft));
    assert!(blocked.drop_plan(MOVABLE_FIRST, MOVABLE_LAST).is_none());
    assert!(!ReorderReason::Draft.line().is_empty());
}

#[test]
fn a_history_change_between_drag_start_and_drop_is_refused() {
    let mut reorder = HistoryReorder::default();
    reorder.apply(reorderable());
    let started = reorder.fingerprint();
    assert!(started.is_some());
    let mut moved_head = plan();
    moved_head.head_oid = HEAD_OID.to_owned();
    let row = |oid: &str| HistoryReorderRow { commit_oid: oid.to_owned(), refusal: None };
    let changed = HistoryReorderPreflight::Reorderable {
        plan: moved_head,
        rows: vec![row(PUBLISHED_ROW), row(MOVABLE_FIRST), row(MOVABLE_LAST)],
    };
    let outcome = reorder.settle(started.clone(), changed, None, MOVABLE_FIRST, MOVABLE_LAST);
    assert!(matches!(outcome, ReorderOutcome::Refused(ReorderReason::Changed)));
    assert_ne!(reorder.fingerprint(), started);
    reorder.apply(reorderable());
    let fresh_start = reorder.fingerprint();
    let accepted = reorder.settle(fresh_start, reorderable(), None, MOVABLE_FIRST, MOVABLE_LAST);
    assert!(matches!(accepted, ReorderOutcome::Plan(Ok(_))));
}

#[test]
fn a_paused_rebase_finishing_keeps_integration_picks_through_reread() {
    let integration = session(BranchIntegrationOperation::Merge, None, None, None);
    let scope = ConflictScope::Session(Box::new(integration));
    let files = vec![editable_conflict()];
    let mut operations = OperationsModel::default();
    let initial = operations.begin_conflicts_load();
    assert!(operations.finish_conflicts_load(initial, scope.clone(), &files));
    assert!(
        operations
            .conflicts
            .as_mut()
            .unwrap()
            .choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs))
    );
    let picked = merged_content(operations.conflicts.as_ref().unwrap());
    operations.recoveries = vec![recovery(true, true)];
    let plan = recovery_plan(&operations.recoveries, 0, OperationAction::Continue)
        .expect("continue paused rebase");
    assert_eq!(plan.operations.len(), 1);
    assert!(matches!(plan.operations[0], MutationOperation::ContinueRebase { .. }));
    let result = MutationResult::ContinueRebase(RebaseExecution {
        sequencer_head_oid: FEATURE_OID.to_owned(),
        applied_step_count: EXPECTED_STEPS as u32,
        conflicted_commit_count: 0,
        pause: None,
    });
    assert_eq!(classify_results(&[result], None), OperationOutcome::Completed);
    let repository = Path::new("/repository");
    let ends = plan
        .operations
        .iter()
        .any(|operation| ends_conflicts(operation, repository, repository, &scope));
    operations.close_finished(ends);
    assert_eq!(
        merged_content(operations.conflicts.as_ref().expect("integration still open")),
        picked
    );
    let reread = operations.begin_conflicts_load();
    assert!(operations.finish_conflicts_load(reread, scope, &files));
    let kept = operations.conflicts.as_ref().unwrap();
    assert!(kept.has_choices());
    assert_eq!(
        kept.selected().unwrap().editor.as_ref().unwrap().hunk_state(0),
        Some(HunkState::Theirs)
    );
    assert_eq!(merged_content(kept), picked);
}

#[test]
fn a_late_conflict_reread_cannot_reopen_a_closed_panel() {
    let mut operations = OperationsModel::default();
    let files = [editable_conflict()];
    let initial = operations.begin_conflicts_load();
    assert!(operations.finish_conflicts_load(initial, ConflictScope::Repository, &files));
    let reread = operations.begin_conflicts_load();
    operations.close_finished(true);
    assert!(!operations.finish_conflicts_load(reread, ConflictScope::Repository, &files));
    assert!(operations.conflicts.is_none());
    assert!(!operations.panel_open());
}

#[test]
fn a_late_conflict_reread_cannot_replace_a_newly_opened_panel() {
    let mut operations = OperationsModel::default();
    let files = [editable_conflict()];
    let initial = operations.begin_conflicts_load();
    assert!(operations.finish_conflicts_load(initial, ConflictScope::Repository, &files));
    let reread = operations.begin_conflicts_load();
    operations.close_conflicts();
    for scope in [ConflictScope::Worktree(WORKTREE.into()), ConflictScope::Repository] {
        let opening = operations.begin_conflicts_load();
        assert!(!operations.finish_conflicts_load(reread, ConflictScope::Repository, &files));
        assert!(operations.finish_conflicts_load(opening, scope.clone(), &files));
        assert!(operations.conflicts.as_mut().unwrap().choose_hunk(0, HunkChoice::Neither));
        assert!(!operations.finish_conflicts_load(reread, ConflictScope::Repository, &files));
        let shown = operations.conflicts.as_ref().unwrap();
        assert_eq!(shown.scope(), &scope);
        assert_eq!(
            shown.selected().unwrap().editor.as_ref().unwrap().hunk_state(0),
            Some(HunkState::Neither)
        );
        operations.close_conflicts();
    }
}

#[test]
fn only_finishing_the_shown_conflict_target_closes_it() {
    let repository = Path::new("/repository");
    let worktree = Path::new(WORKTREE);
    let integration = session(BranchIntegrationOperation::Merge, None, None, None);
    let scope = ConflictScope::Session(Box::new(integration.clone()));
    let finish = MutationOperation::ContinueBranchIntegrationMerge {
        worktree_path: integration.worktree_path.clone(),
        request: integration.request.clone(),
    };
    assert!(ends_conflicts(&finish, repository, repository, &scope));
    let mut other_path = integration.clone();
    other_path.worktree_path = "/another-worktree".to_owned();
    assert!(!ends_conflicts(
        &finish,
        repository,
        repository,
        &ConflictScope::Session(Box::new(other_path))
    ));
    let mut other_request = integration;
    other_request.request.source_ref = "refs/heads/another".to_owned();
    assert!(!ends_conflicts(
        &finish,
        repository,
        repository,
        &ConflictScope::Session(Box::new(other_request))
    ));
    let expected =
        MergeRecoveryToken { worktree_path: repository.to_string_lossy().into_owned(), ..token() };
    let merge = MutationOperation::AbortMerge {
        expected,
        discard: false,
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        keep_changes: false,
    };
    assert!(!ends_conflicts(&merge, repository, repository, &scope));
    assert!(ends_conflicts(&merge, repository, repository, &ConflictScope::Repository));
    assert!(!ends_conflicts(&merge, repository, worktree, &ConflictScope::Repository));
    let native = MutationOperation::ContinueNativeRebase { message: None };
    let scope = ConflictScope::Worktree(worktree.to_owned());
    assert!(!ends_conflicts(&native, repository, repository, &scope));
    assert!(ends_conflicts(&native, repository, worktree, &scope));
    let integration = session(
        BranchIntegrationOperation::Rebase,
        Some(pause()),
        Some(repository.to_string_lossy().into_owned()),
        None,
    );
    let finish = MutationOperation::ContinueBranchIntegrationRebase {
        source_worktree_path: integration.source_worktree_path.clone().unwrap(),
        request: integration.request.clone(),
        pause: pause(),
    };
    assert!(ends_conflicts(
        &finish,
        repository,
        repository,
        &ConflictScope::Session(Box::new(integration.clone()))
    ));
    let recovery = MutationOperation::AbortRebase { pause: pause() };
    let shown = ConflictScope::Session(Box::new(integration.clone()));
    assert!(ends_conflicts(&recovery, repository, repository, &shown));
    assert!(!ends_conflicts(&recovery, repository, worktree, &shown));
    let mut other_pause = integration;
    other_pause.pause.as_mut().unwrap().sequencer_path = "/another-sequencer".to_owned();
    assert!(!ends_conflicts(
        &finish,
        repository,
        repository,
        &ConflictScope::Session(Box::new(other_pause))
    ));
    let mut operations = OperationsModel::default();
    let opening = operations.begin_conflicts_load();
    assert!(operations.finish_conflicts_load(opening, scope.clone(), &[editable_conflict()]));
    operations.close_finished(ends_conflicts(&native, repository, worktree, &scope));
    assert!(operations.conflicts.is_none());
}

#[test]
fn opening_another_surface_closes_a_conflict_panel_without_choices() {
    let mut operations = OperationsModel::default();
    let opening = operations.begin_conflicts_load();
    assert!(operations.finish_conflicts_load(
        opening,
        ConflictScope::Repository,
        &[editable_conflict()]
    ));
    operations.close_all_keeping_choices();
    assert!(operations.conflicts.is_none());
    let running = operations.begin_conflicts_load();
    operations.close_all_keeping_choices();
    assert!(!operations.finish_conflicts_load(
        running,
        ConflictScope::Repository,
        &[editable_conflict()]
    ));
}

fn undo_fixture() -> (tempfile::TempDir, tokio::runtime::Runtime, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("directory");
    let repository = crate::repository_mount::init_repository(root.path());
    crate::git_fixture::git(&repository, &["config", "user.name", "Ada"]);
    crate::git_fixture::git(&repository, &["config", "user.email", "ada@example.com"]);
    crate::repository_mount::commit_files(
        &repository,
        &[("tracked.txt".into(), "one\n".into())],
        "base",
    );
    (root, tokio::runtime::Runtime::new().expect("runtime"), repository)
}

fn record_undo_git(repository: &Path, kind: shared_types::UndoKind, args: &[&str]) {
    let path = repository.to_str().expect("path");
    let environment = engine_git::GitEnvironmentPolicy::ScrubInherited;
    let scope = engine_git::UndoScope {
        kind,
        label: "test step".into(),
        head: true,
        branches: Vec::new(),
        tags: Vec::new(),
        stash: false,
        continuation: false,
    };
    let pending =
        engine_git::begin_undo(path, scope, environment).expect("begin").expect("pending");
    crate::git_fixture::git(repository, args);
    engine_git::finish_undo(path, pending, environment).expect("finish");
}

fn undo_jobs_idle(
    window: &mut gpui::VisualTestContext,
    dashboard: &gpui::Entity<gitvane_gpui::views::DashboardView>,
) {
    let jobs = dashboard.read_with(&*window, |view, _| view.jobs().clone());
    crate::repository_mount::wait_until(window, "undo data never settled", |window| {
        jobs.read_with(&*window, |jobs, _| jobs.active_count() == 0)
    });
}

#[test]
fn app_commit_undo_stages_content_and_message_redo_restores_commit() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};
    use gitvane_gpui::element_ids::*;
    let (root, tokio, repository) = undo_fixture();
    let base = git(&repository, &["rev-parse", "HEAD"]);
    std::fs::write(repository.join("tracked.txt"), "two\n").expect("file");
    git(&repository, &["add", "tracked.txt"]);
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window, messages) =
        repository_mount::mount_with_messages(&mut cx, &tokio, root.path());
    undo_jobs_idle(window, &dashboard);
    click(window, COMPOSER_SUMMARY_ID.into());
    window.simulate_input("second");
    support::redraw(window);
    click(window, COMPOSER_COMMIT_ID.into());
    repository_mount::wait_until(window, "app did not commit", |_| {
        git(&repository, &["rev-parse", "HEAD"]) != base
    });
    undo_jobs_idle(window, &dashboard);
    let committed = git(&repository, &["rev-parse", "HEAD"]);
    repository_mount::wait_until(window, "undo did not move HEAD", |window| {
        let undone = git(&repository, &["rev-parse", "HEAD"]) == base;
        if !undone {
            click(window, REPOSITORY_UNDO_ID.into());
        }
        undone
    });
    undo_jobs_idle(window, &dashboard);
    assert_eq!(git(&repository, &["diff", "--cached", "--name-only"]), "tracked.txt");
    assert_eq!(std::fs::read_to_string(repository.join("tracked.txt")).expect("file"), "two\n");
    assert!(git(&repository, &["diff", "--name-only"]).is_empty());
    assert!(support::bounds(window, GIT_UNDO_MODAL_SELECTOR.into()).is_none());
    let id = messages.read_with(&*window, |messages, _| {
        messages
            .entries()
            .iter()
            .find(|message| {
                message
                    .action
                    .as_ref()
                    .is_some_and(|action| action.label() == copy::COMMON_REDO.as_str())
            })
            .expect("Redo offered in the message")
            .id
    });
    click(window, toast_action_selector(id));
    repository_mount::wait_until(window, "message Redo did not restore commit", |_| {
        git(&repository, &["rev-parse", "HEAD"]) == committed
    });
    assert!(git(&repository, &["diff", "--cached", "--name-only"]).is_empty());
}

#[test]
fn app_checkout_undo_modal_cancel_keeps_files_and_confirm_restores_them() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};
    use gitvane_gpui::element_ids::*;
    let (root, tokio, repository) = undo_fixture();
    let base = git(&repository, &["rev-parse", "HEAD"]);
    git(&repository, &["checkout", "-b", "topic"]);
    repository_mount::commit_files(
        &repository,
        &[("tracked.txt".into(), "topic\n".into())],
        "topic",
    );
    let topic = git(&repository, &["rev-parse", "HEAD"]);
    record_undo_git(&repository, shared_types::UndoKind::Checkout, &["checkout", "main"]);
    let mut cx = gpui::TestAppContext::single();
    let (_, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    undo_jobs_idle(window, &dashboard);
    click(window, REPOSITORY_UNDO_ID.into());
    support::redraw(window);
    let bounds = support::bounds(window, GIT_UNDO_MODAL_SELECTOR.into()).expect("fixed modal");
    click(window, GIT_UNDO_CANCEL_ID.into());
    support::redraw(window);
    assert_eq!(git(&repository, &["rev-parse", "HEAD"]), base);
    assert_eq!(std::fs::read_to_string(repository.join("tracked.txt")).expect("file"), "one\n");
    click(window, REPOSITORY_UNDO_ID.into());
    support::redraw(window);
    assert_eq!(
        support::bounds(window, GIT_UNDO_MODAL_SELECTOR.into()).expect("modal again"),
        bounds
    );
    click(window, GIT_UNDO_CONFIRM_ID.into());
    repository_mount::wait_until(window, "checkout undo did not finish", |_| {
        git(&repository, &["rev-parse", "HEAD"]) == topic
    });
    assert_eq!(git(&repository, &["branch", "--show-current"]), "topic");
    assert_eq!(std::fs::read_to_string(repository.join("tracked.txt")).expect("file"), "topic\n");
}

#[test]
fn undo_toolbar_bounds_stay_fixed_while_loading_disabled_and_enabled() {
    use crate::{repository_mount, support};
    use gitvane_gpui::element_ids::{REPOSITORY_REDO_ID, REPOSITORY_UNDO_ID};
    use gitvane_gpui::model::UndoModel;
    use gpui::prelude::*;
    use gpui::{Context, Render, Window};
    struct Toolbar(UndoModel);
    impl Render for Toolbar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let handler: gitvane_gpui::atoms::ActionHandler<OperationAction> =
                std::rc::Rc::new(|_, _| {});
            gitvane_gpui::organisms::undo_controls(&self.0, None, &handler)
        }
    }
    let (_root, _tokio, repository) = undo_fixture();
    let mut cx = gpui::TestAppContext::single();
    cx.update(gpui_component::init);
    let (view, window) = cx.add_window_view(|_, _| Toolbar(UndoModel::default()));
    support::redraw(window);
    let bounds = |window: &mut gpui::VisualTestContext| {
        [REPOSITORY_UNDO_ID, REPOSITORY_REDO_ID]
            .map(|id| support::bounds(window, id.into()).expect("always drawn"))
    };
    let loading = bounds(window);
    assert_eq!(
        view.read_with(&*window, |view, _| view.0.tooltip(false)),
        copy::UNDO_LOADING.as_str()
    );
    let empty =
        engine_git::list_undo_steps(repository.to_str().expect("path")).expect("empty listing");
    assert!(empty.entries.is_empty());
    view.update(window, |view, cx| {
        view.0.listing = Some(Ok(empty));
        assert!(view.0.step(false).is_err());
        assert_eq!(
            view.0.tooltip(false),
            copy::undo_rejection(&shared_errors::UndoRejection::NothingToUndo)
        );
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(bounds(window), loading);
    repository_mount::commit_files(
        &repository,
        &[("tracked.txt".into(), "two\n".into())],
        "second",
    );
    record_undo_git(&repository, shared_types::UndoKind::ResetSoft, &["reset", "--soft", "HEAD^"]);
    let listing = engine_git::list_undo_steps(repository.to_str().expect("path")).expect("listing");
    assert_eq!(listing.entries.len(), 1);
    view.update(window, |view, cx| {
        view.0.listing = Some(Ok(listing));
        assert!(view.0.step(false).is_ok());
        let step = view.0.step(false).expect("undo step");
        let effect = step.ref_effect.as_ref().expect("effect");
        let before = effect.before.as_ref().expect("before");
        let after = effect.after.as_ref().expect("after");
        assert_eq!(
            view.0.tooltip(false),
            format!(
                "Undo: Soft reset “test step”: {} goes back from {after} to {before}",
                effect.name
            )
        );
        let original = step.clone();
        let mut step = original.clone();
        step.label = "test\nstep".into();
        step.ref_effect = Some(shared_types::UndoRefEffect {
            name: "feature/\u{202e}x".into(),
            before: Some("ae8ef5a".into()),
            after: Some("8e42d65".into()),
            additional_refs: 2,
        });
        assert_eq!(
            copy::undo_step(&step, false),
            "Undo: Soft reset “test\\nstep”: feature/\\u{202e}x goes back from 8e42d65 to ae8ef5a and 2 more"
        );
        step.status = shared_types::UndoStepStatus::Undone;
        view.0.listing = Some(Ok(shared_types::UndoStepsListing {
            entries: vec![step.clone()],
            ..Default::default()
        }));
        assert_eq!(
            view.0.tooltip(true),
            "Redo: Soft reset “test\\nstep”: feature/\\u{202e}x goes from ae8ef5a to 8e42d65 and 2 more. The next commit or branch step ends Redo."
        );
        step.kind = shared_types::UndoKind::DeleteBranch;
        step.label.clear();
        let effect = step.ref_effect.as_mut().expect("effect");
        effect.name = "feature/x".into();
        effect.after = None;
        effect.additional_refs = 0;
        assert_eq!(copy::undo_step(&step, false), "Undo: Delete branch: brings back feature/x at ae8ef5a");
        assert_eq!(copy::undo_step(&step, true), "Redo: Delete branch: removes feature/x");
        step.kind = shared_types::UndoKind::CreateBranch;
        let effect = step.ref_effect.as_mut().expect("effect");
        std::mem::swap(&mut effect.before, &mut effect.after);
        assert_eq!(copy::undo_step(&step, false), "Undo: Create branch: removes feature/x");
        assert_eq!(copy::undo_step(&step, true), "Redo: Create branch: creates feature/x at ae8ef5a");
        step.ref_effect = None;
        assert_eq!(copy::undo_step(&step, false), "Undo: Create branch");
        view.0.listing = Some(Ok(shared_types::UndoStepsListing {
            entries: vec![original],
            ..Default::default()
        }));
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(bounds(window), loading);
}

#[test]
fn git_undo_redo_keys_work_outside_inputs_and_leave_inputs_and_modals_alone() {
    use crate::{click_support::click, git_fixture::git, repository_mount, support};
    use gitvane_gpui::{
        element_ids::*,
        shortcuts::{CODE_EDITOR_CONTEXT, Chord, MODAL_CONTEXT, Platform, TEXT_FIELD_CONTEXT},
    };
    let (root, tokio, repository) = undo_fixture();
    repository_mount::commit_files(
        &repository,
        &[("tracked.txt".into(), "two\n".into())],
        "second",
    );
    let second = git(&repository, &["rev-parse", "HEAD"]);
    record_undo_git(&repository, shared_types::UndoKind::ResetSoft, &["reset", "--soft", "HEAD^"]);
    let before = git(&repository, &["rev-parse", "HEAD"]);
    let mut cx = gpui::TestAppContext::single();
    support::install_shortcuts(&mut cx);
    let (shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    undo_jobs_idle(window, &dashboard);
    let fields = [(SIDEBAR_FILTER_ID, "Input"), (COMPOSER_SUMMARY_ID, TEXT_FIELD_CONTEXT)];
    for (chord, current, expected, fields) in [
        ("Mod+KeyZ", &before, &second, &fields[..]),
        ("Mod+Shift+KeyZ", &second, &before, &fields[..1]),
    ] {
        let key = Chord::parse(chord).expect("chord").keystroke(Platform::current());
        let steps = engine_git::list_undo_steps(repository.to_str().expect("path"))
            .expect("steps before key");
        assert_eq!(steps.entries.len(), 1);
        for (field, context) in fields {
            click(window, (*field).into());
            support::redraw(window);
            assert!(window.update(|window, _| {
                window.context_stack().iter().any(|entry| entry.contains(context))
            }));
            window.simulate_keystrokes(&key);
            undo_jobs_idle(window, &dashboard);
            assert_eq!(git(&repository, &["rev-parse", "HEAD"]), *current);
            assert_eq!(
                engine_git::list_undo_steps(repository.to_str().expect("path")).expect("steps"),
                steps
            );
        }
        click(window, commit_row_selector(current));
        repository_mount::wait_until(window, "source edit action missing", |window| {
            [DIFF_EDIT_ID, DIFF_MORE_ID]
                .iter()
                .any(|id| support::bounds(window, (*id).into()).is_some())
        });
        support::redraw(window);
        if support::bounds(window, DIFF_MORE_ID.into()).is_some() {
            click(window, DIFF_MORE_ID.into());
            support::redraw(window);
        }
        click(window, DIFF_EDIT_ID.into());
        repository_mount::wait_until(window, "source editor never focused", |window| {
            window.update(|window, _| {
                window.context_stack().iter().any(|entry| entry.contains(CODE_EDITOR_CONTEXT))
            })
        });
        window.simulate_keystrokes(&key);
        undo_jobs_idle(window, &dashboard);
        assert_eq!(git(&repository, &["rev-parse", "HEAD"]), *current);
        assert_eq!(
            engine_git::list_undo_steps(repository.to_str().expect("path")).expect("steps"),
            steps
        );
        click(window, SOURCE_CANCEL_ID.into());
        let repository_view = shell
            .read_with(&*window, |shell, _| shell.repository_view().cloned())
            .expect("repository view");
        repository_view.update(window, |view, cx| {
            view.open_surface(gitvane_gpui::model::RepositorySurface::Discards, cx)
        });
        support::redraw(window);
        assert!(window.update(|window, _| {
            let contexts = window.context_stack();
            contexts.iter().any(|entry| entry.contains(MODAL_CONTEXT))
                && !contexts.iter().any(|entry| {
                    entry.contains(TEXT_FIELD_CONTEXT)
                        || entry.contains(CODE_EDITOR_CONTEXT)
                        || entry.contains("Input")
                })
        }));
        window.simulate_keystrokes(&key);
        window.update(|window, cx| {
            let action: Box<dyn gpui::Action> = if chord == "Mod+KeyZ" {
                Box::new(gitvane_gpui::shortcuts::UndoRepository)
            } else {
                Box::new(gitvane_gpui::shortcuts::RedoRepository)
            };
            window.dispatch_action(action, cx);
        });
        undo_jobs_idle(window, &dashboard);
        assert_eq!(git(&repository, &["rev-parse", "HEAD"]), *current);
        assert_eq!(
            engine_git::list_undo_steps(repository.to_str().expect("path")).expect("steps"),
            steps
        );
        click(window, DISCARDS_CLOSE_ID.into());
        support::redraw(window);
        click(window, commit_row_selector(current));
        support::redraw(window);
        window.simulate_keystrokes(&key);
        repository_mount::wait_until(window, "Git shortcut did not run outside inputs", |_| {
            git(&repository, &["rev-parse", "HEAD"]) == *expected
        });
        undo_jobs_idle(window, &dashboard);
    }
}

#[test]
fn keeping_markers_does_not_resolve_an_integration_a_second_time() {
    let request = request(BranchIntegrationOperation::Merge);
    let operations = [
        MutationOperation::ResolveBranchIntegrationConflicts {
            source_worktree_path: None,
            worktree_path: "/integration".to_owned(),
            request: request.clone(),
            pause: None,
            resolutions: Vec::new(),
        },
        MutationOperation::ContinueBranchIntegrationMerge {
            worktree_path: "/integration".to_owned(),
            request,
        },
    ];
    let error = Error::ConflictMarkers {
        files: vec![shared_errors::MarkedFile { path: "a.txt".to_owned(), lines: vec![1] }],
    };

    let prompt = gitvane_gpui::model::save_required_plan(
        &error,
        copy::JOB_SAVING_STASH,
        copy::STASH_SAVE_FAILED,
        &operations,
        "/repository".into(),
    )
    .expect("markers must be asked about");

    let gitvane_gpui::model::DiscardRetry::Plan(plan) = prompt.retry else {
        panic!("a plan must be retried");
    };
    assert!(
        matches!(plan.operations.as_slice(), [MutationOperation::KeepConflictMarkers { .. }]),
        "{:?}",
        plan.operations
    );
}

#[test]
fn a_stash_stopped_by_a_marked_file_offers_to_clear_the_mark_and_repeat() {
    let operations = [MutationOperation::SaveStash {
        request: shared_types::StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
            paths: Vec::new(),
        },
    }];
    let refusal = |mark| Error::StashMutationRefused {
        operation: "save_stash",
        reason: shared_errors::StashMutationRefusal::MarkedFilesChanged {
            mark,
            paths: vec!["a.txt".to_owned()],
        },
    };
    let asked = |mark| {
        gitvane_gpui::model::save_required_plan(
            &refusal(mark),
            copy::JOB_SAVING_STASH,
            copy::STASH_SAVE_FAILED,
            &operations,
            "/repository".into(),
        )
    };

    let prompt = asked(shared_errors::IndexMark::AssumeUnchanged).expect("an offer");

    let gitvane_gpui::model::DiscardRetry::Plan(plan) = prompt.retry else {
        panic!("a plan must be retried");
    };
    assert!(
        matches!(
            plan.operations.as_slice(),
            [
                MutationOperation::ClearIndexMarks { paths },
                MutationOperation::SaveStash { .. },
            ] if paths == &["a.txt".to_owned()]
        ),
        "{:?}",
        plan.operations
    );
    assert!(asked(shared_errors::IndexMark::SparseCheckout).is_none());
}

#[test]
fn a_commit_draft_never_reaches_a_rebase_continue() {
    let plan = gitvane_gpui::model::finish_plan(
        gitvane_gpui::model::OperationKind::Rebase,
        gitvane_gpui::model::OperationAction::Continue,
        None,
    )
    .expect("a rebase continues");

    let plan = plan.with_merge_message(Some("draft".to_owned())).with_step_message(None);

    assert!(
        matches!(
            plan.operations.as_slice(),
            [MutationOperation::ContinueNativeRebase { message: None }]
        ),
        "{:?}",
        plan.operations
    );
}

#[test]
fn a_burst_of_requests_reads_once_and_a_later_change_reads_again() {
    let mut read = CoalescedRead::default();
    let reads = (0..3).filter(|_| read.request()).count();
    assert_eq!(reads, 1);
    read.start();
    assert!(!read.finish());
    assert!(read.request());
    read.start();
    assert!(!read.request());
    assert!(read.finish());
}
