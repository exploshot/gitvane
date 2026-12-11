use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{DISCARD_CONFIRMATION, UNDO_CONFIRMATION};
use gitvane_gpui::model::{
    CommandKind, CommandsModel, ConflictScope, ConflictSide, ConflictsModel, HistoryPurgeModel,
    HistoryReorder, HunkState, IntegrationDialog, Listing, ManagementModel, ManagementTab,
    OperationAction, OperationContext, OperationKind, OperationOutcome, OperationPlan,
    OperationRefusal, OperationsModel, PaneText, RebaseDraft, ReorderOutcome, ReorderReason,
    RepositoryData, RepositorySurfaces, StepMove, classify_results, finish_plan, integration_slug,
    mutation_unavailable_reason, recovery_plan, recovery_rows, reorder_block, session_from_outcome,
    session_rows, submit_plan, unavailable_reason, undo_offer,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::history_reorder::{
    HistoryReorderPreflight, HistoryReorderRefusal, HistoryReorderRow, HistoryReorderRowRefusal,
};
use shared_types::{
    BranchIntegrationBlockReason, BranchIntegrationCandidate, BranchIntegrationOperation,
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    BranchIntegrationSession, BranchRef, CherryPickOutcome, CommitOutcome, ConflictBlob,
    ConflictEditor, ConflictEditorHunk, ConflictHunk, ConflictResolutionChoice, MergeCleanup,
    MergeConflict, MergeOutcome, MergeRecoveryToken, MergeStatus, RebaseAction, RebaseExecution,
    RebasePause, RebasePlan, RebaseRecovery, RebaseRecoveryEntry, RebaseRecoveryPhase,
    RebaseRecoveryUnavailable, RebaseRecoveryUnavailableReason, RebaseStep, RefKind,
    RepositoryCommandOptions, RepositoryUnavailableReason, SubmoduleListing, SubtreeListing,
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

fn branch(name: &str, is_head: bool, oid: &str) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: oid.to_owned(),
        is_head,
        upstream: None,
        ahead: 0,
        behind: 0,
    }
}

fn data() -> RepositoryData {
    RepositoryData {
        branches: vec![branch("main", true, HEAD_OID), branch("feature", false, FEATURE_OID)],
        tags: Listing::Listed(Vec::new()),
        remotes: Vec::new(),
        stashes: Vec::new(),
        worktrees: Listing::Listed(Vec::new()),
        submodules: Listing::Listed(SubmoduleListing {
            entries: Vec::new(),
            truncation: None,
            issues: Vec::new(),
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: Vec::new(),
            complete: true,
            malformed_count: 0,
        }),
        uncounted: Default::default(),
        merging: false,
        rebasing: false,
        cherry_picking: false,
        reverting: false,
    }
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

fn candidate(
    fast_forward: bool,
    blocked: Option<BranchIntegrationBlockReason>,
    rebase_reason: Option<BranchIntegrationBlockReason>,
) -> BranchIntegrationCandidate {
    BranchIntegrationCandidate {
        target_ref: "refs/heads/main".to_owned(),
        target_oid: HEAD_OID.to_owned(),
        fast_forward,
        blocked_reason: blocked,
        rebase_reason,
        source_commit_count: 2,
        target_commit_count: 1,
        moved_commit_ids: Vec::new(),
    }
}

fn preview(candidates: Vec<BranchIntegrationCandidate>) -> BranchIntegrationPreview {
    BranchIntegrationPreview {
        source_ref: "refs/heads/feature".to_owned(),
        source_oid: FEATURE_OID.to_owned(),
        candidates,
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
fn merge_dispatch_targets_the_selected_branch_name() {
    let data = data();
    let plan = context(&data, Some(FEATURE_ID), None).merge(false).expect("merge plan");
    assert_eq!(plan.operations.len(), 1);
    assert!(matches!(
        &plan.operations[0],
        MutationOperation::StartMerge { revision, no_ff: false, .. } if revision == "feature"
    ));
    assert_eq!(plan.job, copy::JOB_MERGING);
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
fn cherry_pick_dispatch_uses_the_selected_commit() {
    let data = data();
    let plan = context(&data, None, Some(FEATURE_OID)).cherry_pick().expect("cherry-pick plan");
    assert!(matches!(
        &plan.operations[0],
        MutationOperation::CherryPickCommits { revisions } if revisions == &[FEATURE_OID.to_owned()]
    ));
    assert_eq!(context(&data, None, None).cherry_pick().unwrap_err(), OperationRefusal::NoCommit);
}

#[test]
fn rebase_bounds_use_the_selected_commit_and_head() {
    let data = data();
    let (upstream, head) =
        context(&data, None, Some(FEATURE_OID)).rebase_bounds().expect("rebase bounds");
    assert_eq!((upstream.as_str(), head.as_str()), (FEATURE_OID, HEAD_OID));
    assert_eq!(context(&data, None, None).rebase_bounds().unwrap_err(), OperationRefusal::NoCommit);
}

#[test]
fn integration_refs_resolve_source_and_target_full_names() {
    let data = data();
    let refs = context(&data, Some(FEATURE_ID), None).integration_refs().expect("refs");
    assert_eq!((refs.source, refs.target), ("refs/heads/feature", "refs/heads/main"));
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
                MutationOperation::ContinueNativeRebase {},
            ) | (
                OperationKind::Rebase,
                OperationAction::Skip,
                MutationOperation::SkipNativeRebase {},
            ) | (
                OperationKind::Rebase,
                OperationAction::Abort,
                MutationOperation::AbortNativeRebase {},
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
fn conflict_panes_mark_hunks_and_flag_binary_and_absent_content() {
    let model = ConflictsModel::new(ConflictScope::Repository, &conflicts());
    let first = &model.files()[0];
    let PaneText::Lines(ours) = &first.ours else {
        panic!("ours is text");
    };
    assert_eq!(ours.len(), 3);
    assert_ne!(ours[1].origin, ours[0].origin);
    assert_eq!(ours[0].number, Some(1));
    let second = &model.files()[1];
    assert_eq!(second.ours, PaneText::Binary);
    assert_eq!(second.theirs, PaneText::Absent);
    assert!(first.result().is_none());
}

#[test]
fn repository_conflict_submit_resolves_without_continuing() {
    let mut model = ConflictsModel::new(ConflictScope::Repository, &conflicts());
    assert_eq!(submit_plan(&model).unwrap_err(), OperationRefusal::Unresolved);
    model.choose(ConflictSide::Ours);
    model.select(1);
    model.choose(ConflictSide::Ours);
    let plan = submit_plan(&model).expect("submit plan");
    assert_eq!(plan.operations.len(), 1);
    assert!(matches!(
        &plan.operations[0],
        MutationOperation::ResolveConflicts { resolutions } if resolutions.len() == EXPECTED_FILES
    ));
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
fn rebase_draft_cycles_actions_and_reorders_steps() {
    let mut draft = RebaseDraft::new(plan()).expect("draft");
    let rows = draft.rows();
    assert_eq!(rows.len(), EXPECTED_STEPS);
    assert!(!rows[0].can_up && rows[0].can_down);
    assert!(rows[2].can_up && !rows[2].can_down);
    assert_eq!(rows[0].short, "aaaaaaa");
    assert!(draft.set_action(1, RebaseAction::Reword));
    assert_eq!(draft.rows()[1].label, copy::REBASE_REWORD);
    assert!(draft.set_action(1, RebaseAction::Edit));
    assert_eq!(draft.rows()[1].label, copy::REBASE_EDIT);
    assert!(draft.set_action(1, RebaseAction::Squash));
    assert!(draft.rows()[1].folds);
    assert!(draft.set_action(1, RebaseAction::Drop));
    assert!(draft.rows()[1].dropped);
    assert!(draft.set_action(1, RebaseAction::Pick));
    assert_eq!(draft.rows()[1].label, copy::REBASE_PICK);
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
fn reword_steps_edit_their_message_and_restore_it_when_cycled_away() {
    let mut subjects = plan();
    subjects.steps[1].message = Some("original".to_owned());
    let mut draft = RebaseDraft::new(subjects).expect("draft");
    assert!(!draft.begin_edit(1));
    assert!(draft.editing_text().is_none());
    assert!(draft.rows().iter().all(|row| row.message.is_none() && !row.editing));
    assert!(draft.set_action(1, RebaseAction::Reword));
    assert!(draft.begin_edit(1));
    assert_eq!(draft.editing_text(), Some("original"));
    assert!(draft.set_editing_text("reworded".to_owned()));
    let rows = draft.rows();
    assert_eq!(rows.iter().filter(|row| row.message.is_some()).count(), 1);
    assert_eq!(rows[1].message.as_deref(), Some("reworded"));
    assert!(rows[1].editing);
    let built = draft.execute().expect("execute plan");
    assert!(matches!(
        &built.operations[0],
        MutationOperation::ExecuteRebase { plan }
            if plan.steps[1].action == RebaseAction::Reword
                && plan.steps[1].message.as_deref() == Some("reworded")
    ));
    assert!(draft.set_action(1, RebaseAction::Edit));
    assert!(draft.editing_text().is_none());
    assert!(!draft.set_editing_text("ignored".to_owned()));
    let restored = draft.execute().expect("execute plan");
    assert!(matches!(
        &restored.operations[0],
        MutationOperation::ExecuteRebase { plan }
            if plan.steps[1].message.as_deref() == Some("original")
    ));
}

#[test]
fn reword_without_a_message_is_refused() {
    let mut draft = RebaseDraft::new(plan()).expect("draft");
    assert!(draft.set_action(2, RebaseAction::Reword));
    assert!(draft.begin_edit(2));
    assert_eq!(draft.editing_text(), Some(""));
    assert_eq!(draft.execute().unwrap_err(), OperationRefusal::BlankRewordMessage);
    assert!(draft.set_editing_text("  \n".to_owned()));
    assert_eq!(draft.execute().unwrap_err(), OperationRefusal::BlankRewordMessage);
    assert!(draft.set_editing_text("subject".to_owned()));
    assert!(draft.execute().is_ok());
    assert!(!OperationRefusal::BlankRewordMessage.line().is_empty());
}

#[test]
fn dragging_a_step_reorders_it_and_ends_message_editing() {
    let mut draft = RebaseDraft::new(plan()).expect("draft");
    let before: Vec<_> = draft.rows().iter().map(|row| row.short.clone()).collect();
    assert_eq!(before.len(), EXPECTED_STEPS);
    assert!(draft.set_action(0, RebaseAction::Reword));
    assert!(draft.begin_edit(0));
    assert!(draft.reorder(0, EXPECTED_STEPS - 1));
    let after: Vec<_> = draft.rows().iter().map(|row| row.short.clone()).collect();
    assert_eq!(after, [before[1].clone(), before[2].clone(), before[0].clone()]);
    assert!(draft.rows().iter().all(|row| !row.editing));
    assert!(draft.editing_text().is_none());
    assert!(!draft.reorder(1, 1));
    assert!(!draft.reorder(EXPECTED_STEPS, 0));
    assert!(!draft.reorder(0, EXPECTED_STEPS));
    assert!(draft.reorder(EXPECTED_STEPS - 1, 0));
    let restored: Vec<_> = draft.rows().iter().map(|row| row.short.clone()).collect();
    assert_eq!(restored, before);
}

#[test]
fn integration_dialog_disables_blocked_choices_and_builds_the_request() {
    let blocked = IntegrationDialog::new(preview(vec![candidate(
        true,
        Some(BranchIntegrationBlockReason::Empty),
        None,
    )]))
    .expect("dialog");
    let blocked_options = blocked.options();
    assert_eq!(blocked_options.len(), 3);
    assert!(blocked_options.iter().all(|option| !option.enabled));
    let mut dialog = IntegrationDialog::new(preview(vec![candidate(
        false,
        None,
        Some(BranchIntegrationBlockReason::RebaseCommitLimit),
    )]))
    .expect("dialog");
    let options = dialog.options();
    assert_eq!(options.len(), 3);
    let enabled: Vec<_> = options.iter().filter(|option| option.enabled).collect();
    assert_eq!(enabled.len(), 1);
    assert_eq!(enabled[0].operation, BranchIntegrationOperation::Merge);
    assert_eq!(dialog.confirm().unwrap_err(), OperationRefusal::NoChoice);
    assert!(!dialog.choose(BranchIntegrationOperation::FastForward));
    assert!(!dialog.choose(BranchIntegrationOperation::Rebase));
    assert!(dialog.choose(BranchIntegrationOperation::Merge));
    let confirmed = dialog.confirm().expect("request");
    assert_eq!(confirmed.operation, BranchIntegrationOperation::Merge);
    assert_eq!(confirmed.expected_target_oid, HEAD_OID);
    assert_eq!(integration_slug(confirmed.operation), "merge");
    assert_eq!(
        IntegrationDialog::new(preview(Vec::new())).unwrap_err(),
        OperationRefusal::NoCandidate
    );
}

#[test]
fn recovered_sessions_list_rows_and_flag_unavailable_worktrees() {
    let sessions = vec![
        session(BranchIntegrationOperation::Merge, None, None, None),
        session(
            BranchIntegrationOperation::Rebase,
            None,
            None,
            Some(WorktreeUnavailableReason::Missing),
        ),
    ];
    let rows = session_rows(&sessions);
    assert_eq!(rows.len(), sessions.len());
    assert!(rows[0].resumable);
    assert!(!rows[1].resumable);
    assert!(rows[0].label.contains("refs/heads/feature"));
    assert!(session_rows(&[]).is_empty());
}

#[test]
fn conflicted_outcome_becomes_a_resumable_session() {
    let request = request(BranchIntegrationOperation::Rebase);
    let conflicted = BranchIntegrationOutcome::Conflicted {
        operation: BranchIntegrationOperation::Rebase,
        worktree_path: WORKTREE.to_owned(),
        source_worktree_path: Some("/worktrees/source".to_owned()),
        pause: Some(pause()),
        paths: vec!["a.rs".to_owned()],
    };
    let session = session_from_outcome(&conflicted, &request).expect("session");
    assert_eq!(session.worktree_path, WORKTREE);
    assert_eq!(session.request, request);
    let undone = BranchIntegrationOutcome::Undone {
        branch_ref: request.target_ref.clone(),
        previous_oid: HEAD_OID.to_owned(),
        result_oid: FEATURE_OID.to_owned(),
    };
    assert!(session_from_outcome(&undone, &request).is_none());
}

#[test]
fn operations_model_tracks_open_panels() {
    let mut model = OperationsModel::default();
    assert!(!model.panel_open());
    model.rebase = Some(RebaseDraft::new(plan()).expect("draft"));
    model.conflicts = Some(ConflictsModel::new(ConflictScope::Repository, &conflicts()));
    assert!(model.panel_open());
    model.close_all();
    assert!(!model.panel_open());
}

#[test]
fn closing_surfaces_closes_commands_operations_management_and_history_purge() {
    let mut commands = CommandsModel::default();
    commands.set_options(RepositoryCommandOptions::default());
    commands.toggle(CommandKind::Fetch).expect("open fetch");
    let mut operations = OperationsModel {
        rebase: Some(RebaseDraft::new(plan()).expect("draft")),
        ..OperationsModel::default()
    };
    let mut management = ManagementModel::default();
    management.open(ManagementTab::Stashes);
    let mut history_purge = HistoryPurgeModel::default();
    history_purge.open();
    let open_surfaces = [
        commands.open().is_some(),
        operations.panel_open(),
        management.tab().is_some(),
        history_purge.is_open(),
    ];
    assert_eq!(open_surfaces.iter().filter(|open| **open).count(), open_surfaces.len());
    RepositorySurfaces {
        commands: &mut commands,
        operations: &mut operations,
        management: &mut management,
        history_purge: &mut history_purge,
    }
    .close();
    assert!(!history_purge.is_open());
    assert!(commands.open().is_none());
    assert!(!operations.panel_open());
    assert!(management.tab().is_none());
}

#[test]
fn vanished_and_invalid_repositories_are_typed_unavailable_states() {
    let missing = Error::RepositoryNotFound { path: "/gone".into() };
    assert_eq!(unavailable_reason(&missing), Some(RepositoryUnavailableReason::Missing));
    let invalid = Error::Validation { reason: "bad".to_owned() };
    assert_eq!(unavailable_reason(&invalid), Some(RepositoryUnavailableReason::InvalidRepository));
    let git = Error::Git { operation: "merge", detail: "boom".to_owned() };
    assert_eq!(unavailable_reason(&git), None);
    assert!(!OperationRefusal::ActionUnsupported.line().is_empty());
}

#[test]
fn refused_mutations_keep_the_repository_available() {
    let refused = Error::Validation { reason: "dirty tree".to_owned() };
    assert_eq!(mutation_unavailable_reason(&refused), None);
    let git = Error::Git { operation: "merge", detail: "boom".to_owned() };
    assert_eq!(mutation_unavailable_reason(&git), None);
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
        status,
        head_oid: HEAD_OID.to_owned(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard_backup: None,
    })
}

fn rebase_result(paused: bool) -> MutationResult {
    MutationResult::ExecuteRebase(RebaseExecution {
        sequencer_head_oid: HEAD_OID.to_owned(),
        applied_step_count: 1,
        pause: paused.then(pause),
    })
}

#[test]
fn conflicted_merge_outcome_is_not_a_completed_operation() {
    assert_eq!(
        classify_results(&[merge_result(MergeStatus::Conflicted)], None),
        OperationOutcome::Conflicted(None)
    );
    assert_eq!(
        classify_results(&[merge_result(MergeStatus::Merged)], None),
        OperationOutcome::Completed
    );
}

#[test]
fn paused_rebase_outcome_is_not_a_completed_operation() {
    assert_eq!(classify_results(&[rebase_result(true)], None), OperationOutcome::Paused);
    assert_eq!(classify_results(&[rebase_result(false)], None), OperationOutcome::Completed);
    assert_eq!(
        classify_results(&[merge_result(MergeStatus::Paused)], None),
        OperationOutcome::Paused
    );
}

#[test]
fn conflicted_integration_outcome_carries_the_resumable_session() {
    let request = request(BranchIntegrationOperation::Rebase);
    let conflicted =
        MutationResult::ContinueBranchIntegrationRebase(BranchIntegrationOutcome::Conflicted {
            operation: BranchIntegrationOperation::Rebase,
            worktree_path: WORKTREE.to_owned(),
            source_worktree_path: None,
            pause: Some(pause()),
            paths: vec!["a.rs".to_owned()],
        });
    let classified = classify_results(&[conflicted], Some(&request));
    let OperationOutcome::Conflicted(Some(session)) = classified else {
        panic!("conflicted session expected");
    };
    assert_eq!(session.request, request);
    assert_eq!(session.worktree_path, WORKTREE);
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
    assert!(model.choose_hunk(0, ConflictSide::Theirs));
    let editor = model.files()[0].editor.as_ref().expect("editor");
    assert_eq!(editor.text(), "a\ntheirs\nz\n");
    assert_eq!(editor.hunk_state(0), Some(HunkState::Theirs));
    assert_eq!(model.resolved(), 1);
    assert_eq!(merged_content(&model), b"a\ntheirs\nz\n");
    assert!(model.choose_hunk(0, ConflictSide::Ours));
    assert_eq!(merged_content(&model), b"a\nours\nz\n");
    assert!(!model.choose_hunk(1, ConflictSide::Ours));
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
fn no_op_edit_leaves_the_result_unedited() {
    let mut model = ConflictsModel::new(ConflictScope::Repository, &[editable_conflict()]);
    let current = model.files()[0].editor.as_ref().expect("editor").text();
    assert!(model.edit_result(current.clone()));
    let editor = model.files()[0].editor.as_ref().expect("editor");
    assert_eq!(editor.text(), current);
    assert_eq!(editor.hunk_state(0), Some(HunkState::Unresolved));
    assert_eq!(model.resolved(), 0);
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

#[test]
fn ancestor_pane_is_read_and_toggled_and_editorless_files_refuse_edits() {
    let mut model = ConflictsModel::new(ConflictScope::Repository, &conflicts());
    assert!(!conflicts().is_empty());
    assert_eq!(model.files().len(), conflicts().len());
    assert!(model.files().iter().all(|file| file.ancestor == PaneText::Absent));
    assert!(!model.ancestor_shown());
    model.toggle_ancestor();
    assert!(model.ancestor_shown());
    assert!(!model.choose_hunk(0, ConflictSide::Ours));
    assert!(!model.edit_result("x".to_owned()));
    let editable = ConflictsModel::new(ConflictScope::Repository, &[editable_conflict()]);
    let PaneText::Lines(base) = &editable.files()[0].ancestor else {
        panic!("ancestor is text");
    };
    assert_eq!(base.len(), 3);
}
fn recovery(can_continue: bool, can_abort: bool) -> RebaseRecoveryEntry {
    RebaseRecoveryEntry::Available(RebaseRecovery {
        plan: plan(),
        execution: RebaseExecution {
            sequencer_head_oid: HEAD_OID.to_owned(),
            applied_step_count: 1,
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
fn paused_rebase_continue_and_abort_dispatch_the_recorded_pause() {
    let entries = vec![recovery(true, true), unavailable_recovery()];
    let rows = recovery_rows(&entries);
    assert_eq!(rows.len(), entries.len());
    assert!(rows[0].can_continue && rows[0].can_abort);
    assert!(!rows[1].can_continue && !rows[1].can_abort);
    let populated = rows.iter().filter(|row| row.can_continue).count();
    assert_eq!(populated, 1);
    let proceed = recovery_plan(&entries, 0, OperationAction::Continue).expect("continue plan");
    assert_eq!(proceed.operations.len(), 1);
    assert!(matches!(
        &proceed.operations[0],
        MutationOperation::ContinueRebase { pause: recorded } if *recorded == pause()
    ));
    assert_eq!(proceed.job, copy::JOB_CONTINUING);
    let abandon = recovery_plan(&entries, 0, OperationAction::Abort).expect("abort plan");
    assert_eq!(abandon.operations.len(), 1);
    assert!(matches!(
        &abandon.operations[0],
        MutationOperation::AbortRebase { pause: recorded } if *recorded == pause()
    ));
    assert_eq!(abandon.job, copy::JOB_ABORTING);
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
fn applied_outcome() -> BranchIntegrationOutcome {
    BranchIntegrationOutcome::Applied {
        operation: BranchIntegrationOperation::Merge,
        branch_ref: "refs/heads/main".to_owned(),
        previous_oid: HEAD_OID.to_owned(),
        result_oid: FEATURE_OID.to_owned(),
        moved_commits: 2,
        moved_commit_ids: vec![HEAD_OID.to_owned(), FEATURE_OID.to_owned()],
        undo_ref: "refs/heads/main@{1}".to_owned(),
    }
}
#[test]
fn undo_shows_the_moved_commits_and_does_not_dispatch_until_confirmed() {
    let outcome = applied_outcome();
    let BranchIntegrationOutcome::Applied { moved_commits, moved_commit_ids, .. } = &outcome else {
        panic!("applied outcome expected");
    };
    assert!(!moved_commit_ids.is_empty());
    assert_eq!(moved_commit_ids.len(), *moved_commits as usize);
    let mut offer = undo_offer(&outcome).expect("undo offer");
    assert!(!offer.confirming());
    assert!(offer.confirm().is_none());
    offer.request_confirmation();
    assert!(offer.confirming());
    let summary = offer.summary();
    for id in moved_commit_ids {
        assert!(summary.contains(&id[..7]), "{summary}");
    }
    assert!(summary.contains("refs/heads/main@{1}"), "{summary}");
    assert!(summary.contains("2 commits"), "{summary}");
}
#[test]
fn cancelling_the_undo_preview_dispatches_nothing() {
    let mut offer = undo_offer(&applied_outcome()).expect("undo offer");
    offer.request_confirmation();
    offer.cancel();
    assert!(!offer.confirming());
    assert!(offer.confirm().is_none());
}
#[test]
fn confirming_the_undo_dispatches_the_recorded_oids_once() {
    let mut offer = undo_offer(&applied_outcome()).expect("undo offer");
    offer.request_confirmation();
    let plan = offer.confirm().expect("confirmed plan");
    assert_eq!(plan.operations.len(), 1);
    assert!(matches!(
        &plan.operations[0],
        MutationOperation::UndoBranchIntegration { branch_ref, expected_current_oid, previous_oid }
            if branch_ref == "refs/heads/main"
                && expected_current_oid == FEATURE_OID
                && previous_oid == HEAD_OID
    ));
    assert_eq!(plan.job, copy::JOB_UNDOING_INTEGRATION);
    assert!(offer.confirm().is_none());
}
#[test]
fn only_an_applied_integration_offers_an_undo_and_an_undone_one_completes() {
    let undone = BranchIntegrationOutcome::Undone {
        branch_ref: "refs/heads/main".to_owned(),
        previous_oid: FEATURE_OID.to_owned(),
        result_oid: HEAD_OID.to_owned(),
    };
    let conflicted = BranchIntegrationOutcome::Conflicted {
        operation: BranchIntegrationOperation::Merge,
        worktree_path: WORKTREE.to_owned(),
        source_worktree_path: None,
        pause: None,
        paths: Vec::new(),
    };
    assert!(undo_offer(&undone).is_none());
    assert!(undo_offer(&conflicted).is_none());
    assert_eq!(
        classify_results(&[MutationResult::UndoBranchIntegration(undone)], None),
        OperationOutcome::Completed
    );
}
fn pick_result(conflict: Option<&str>) -> MutationResult {
    MutationResult::CherryPickCommits(CherryPickOutcome {
        commit: CommitOutcome { commit_oid: HEAD_OID.to_owned(), stdout: None, stderr: None },
        conflict: conflict.map(str::to_owned),
    })
}
#[test]
fn a_conflicted_cherry_pick_classifies_as_conflicted() {
    let cases = [
        (None, OperationOutcome::Completed),
        (Some("conflict"), OperationOutcome::Conflicted(None)),
    ];
    for (conflict, expected) in cases {
        assert_eq!(classify_results(&[pick_result(conflict)], None), expected);
    }
}
#[test]
fn the_undo_confirmation_ids_differ_from_the_discard_ids() {
    assert_ne!(UNDO_CONFIRMATION.confirm_id, DISCARD_CONFIRMATION.confirm_id);
    assert_ne!(UNDO_CONFIRMATION.cancel_id, DISCARD_CONFIRMATION.cancel_id);
    assert_ne!(UNDO_CONFIRMATION.selector, DISCARD_CONFIRMATION.selector);
    assert_ne!(UNDO_CONFIRMATION.confirm_id, UNDO_CONFIRMATION.cancel_id);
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
fn a_rebase_draft_blocks_reordering() {
    let mut operations = OperationsModel::default();
    assert_eq!(reorder_block(&operations), None);
    operations.rebase = Some(RebaseDraft::new(plan()).expect("draft"));
    assert_eq!(reorder_block(&operations), Some(ReorderReason::Draft));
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
