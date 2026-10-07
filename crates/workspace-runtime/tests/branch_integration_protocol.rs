use shared_types::{
    BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationPreview,
    BranchIntegrationRequest, BranchIntegrationSession, RebasePause,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const SOURCE_REF: &str = "refs/heads/feature";
const TARGET_REF: &str = "refs/heads/main";
const SOURCE_OID: &str = "1111111111111111111111111111111111111111";
const TARGET_OID: &str = "2222222222222222222222222222222222222222";
const WORKTREE: &str = "/repo";
const SEQUENCER: &str = "/repo/.git/rebase";
const EXPECTED_READ_OPERATIONS: usize = 7;
const EXPECTED_MUTATION_OPERATIONS: usize = 8;

#[test]
fn branch_integration_reads_round_trip_for_remote_targets() {
    let request = request();
    let mut rebase_request = request.clone();
    rebase_request.operation = BranchIntegrationOperation::Rebase;
    let pause = RebasePause {
        sequencer_path: SEQUENCER.to_owned(),
        edit_commit_oid: SOURCE_OID.to_owned(),
        next_step_index: 1,
    };
    let reads = [
        (
            ReadOperation::PreviewBranchIntegration {
                source_ref: SOURCE_REF.to_owned(),
                target_ref: None,
            },
            ReadResult::PreviewBranchIntegration(BranchIntegrationPreview {
                source_ref: SOURCE_REF.to_owned(),
                source_oid: SOURCE_OID.to_owned(),
                candidates: Vec::new(),
            }),
        ),
        (
            ReadOperation::PreviewBranchIntegration {
                source_ref: SOURCE_REF.to_owned(),
                target_ref: Some(TARGET_REF.to_owned()),
            },
            ReadResult::PreviewBranchIntegration(BranchIntegrationPreview {
                source_ref: SOURCE_REF.to_owned(),
                source_oid: SOURCE_OID.to_owned(),
                candidates: Vec::new(),
            }),
        ),
        (
            ReadOperation::PreviewBranchIntegrationUndo {
                branch_ref: TARGET_REF.to_owned(),
                expected_current_oid: SOURCE_OID.to_owned(),
                previous_oid: TARGET_OID.to_owned(),
            },
            ReadResult::PreviewBranchIntegrationUndo(()),
        ),
        (
            ReadOperation::BranchIntegrationSessions {},
            ReadResult::BranchIntegrationSessions(vec![session(&request)]),
        ),
        (
            ReadOperation::BranchIntegrationMovedCommits {
                source_oid: SOURCE_OID.to_owned(),
                target_oid: TARGET_OID.to_owned(),
                offset: 0,
                limit: 1,
            },
            ReadResult::BranchIntegrationMovedCommits(vec![SOURCE_OID.to_owned()]),
        ),
        (
            ReadOperation::BranchIntegrationConflicts {
                source_worktree_path: None,
                worktree_path: WORKTREE.to_owned(),
                request,
                pause: None,
            },
            ReadResult::BranchIntegrationConflicts(Vec::new()),
        ),
        (
            ReadOperation::BranchIntegrationConflicts {
                source_worktree_path: Some(WORKTREE.to_owned()),
                worktree_path: SEQUENCER.to_owned(),
                request: rebase_request,
                pause: Some(pause),
            },
            ReadResult::BranchIntegrationConflicts(Vec::new()),
        ),
    ];
    assert_eq!(reads.len(), EXPECTED_READ_OPERATIONS);
    for (operation, result) in reads {
        let operation_json = serde_json::to_string(&operation).expect("encode read");
        let decoded_operation: ReadOperation =
            serde_json::from_str(&operation_json).expect("decode read");
        assert_eq!(
            serde_json::to_string(&decoded_operation).expect("reencode read"),
            operation_json
        );
        assert_eq!(decoded_operation.command_name(), operation.command_name());
        assert!(result.matches(&decoded_operation));
        let result_json = serde_json::to_string(&result).expect("encode result");
        let decoded_result: ReadResult = serde_json::from_str(&result_json).expect("decode result");
        assert!(decoded_result.matches(&operation));
        decoded_result.validate_indexed_history(&operation).expect("read contract");
    }
}

#[test]
fn branch_integration_mutations_round_trip_for_remote_targets() {
    let request = request();
    let mut rebase_request = request.clone();
    rebase_request.operation = BranchIntegrationOperation::Rebase;
    let pause = RebasePause {
        sequencer_path: SEQUENCER.to_owned(),
        edit_commit_oid: SOURCE_OID.to_owned(),
        next_step_index: 1,
    };
    let applied = BranchIntegrationOutcome::Applied {
        operation: BranchIntegrationOperation::Merge,
        branch_ref: TARGET_REF.to_owned(),
        previous_oid: TARGET_OID.to_owned(),
        result_oid: SOURCE_OID.to_owned(),
        moved_commits: 1,
        moved_commit_ids: vec![SOURCE_OID.to_owned()],
        undo_ref: format!("{TARGET_REF}@{{1}}"),
    };
    let mutations = [
        (
            MutationOperation::IntegrateBranches { request: request.clone() },
            MutationResult::IntegrateBranches(applied.clone()),
        ),
        (
            MutationOperation::ResolveBranchIntegrationConflicts {
                source_worktree_path: None,
                worktree_path: WORKTREE.to_owned(),
                request: request.clone(),
                pause: None,
                resolutions: Vec::new(),
            },
            MutationResult::ResolveBranchIntegrationConflicts(()),
        ),
        (
            MutationOperation::ResolveBranchIntegrationConflicts {
                source_worktree_path: Some(WORKTREE.to_owned()),
                worktree_path: SEQUENCER.to_owned(),
                request: rebase_request,
                pause: Some(pause.clone()),
                resolutions: Vec::new(),
            },
            MutationResult::ResolveBranchIntegrationConflicts(()),
        ),
        (
            MutationOperation::ContinueBranchIntegrationMerge {
                worktree_path: WORKTREE.to_owned(),
                request: request.clone(),
            },
            MutationResult::ContinueBranchIntegrationMerge(applied.clone()),
        ),
        (
            MutationOperation::AbortBranchIntegrationMerge {
                worktree_path: WORKTREE.to_owned(),
                request: request.clone(),
            },
            MutationResult::AbortBranchIntegrationMerge(()),
        ),
        (
            MutationOperation::ContinueBranchIntegrationRebase {
                source_worktree_path: WORKTREE.to_owned(),
                request: request.clone(),
                pause: pause.clone(),
            },
            MutationResult::ContinueBranchIntegrationRebase(applied),
        ),
        (
            MutationOperation::AbortBranchIntegrationRebase {
                source_worktree_path: WORKTREE.to_owned(),
                request,
                pause,
            },
            MutationResult::AbortBranchIntegrationRebase(()),
        ),
        (
            MutationOperation::UndoBranchIntegration {
                branch_ref: TARGET_REF.to_owned(),
                expected_current_oid: SOURCE_OID.to_owned(),
                previous_oid: TARGET_OID.to_owned(),
            },
            MutationResult::UndoBranchIntegration(BranchIntegrationOutcome::Undone {
                branch_ref: TARGET_REF.to_owned(),
                previous_oid: SOURCE_OID.to_owned(),
                result_oid: TARGET_OID.to_owned(),
            }),
        ),
    ];
    assert_eq!(mutations.len(), EXPECTED_MUTATION_OPERATIONS);
    for (operation, result) in mutations {
        let operation_json = serde_json::to_string(&operation).expect("encode mutation");
        let decoded_operation: MutationOperation =
            serde_json::from_str(&operation_json).expect("decode mutation");
        assert_eq!(
            serde_json::to_string(&decoded_operation).expect("reencode mutation"),
            operation_json
        );
        assert_eq!(decoded_operation.command_name(), operation.command_name());
        assert!(result.matches(&decoded_operation));
        let result_json = serde_json::to_string(&result).expect("encode result");
        let decoded_result: MutationResult =
            serde_json::from_str(&result_json).expect("decode result");
        assert!(decoded_result.matches(&operation));
    }
}

fn request() -> BranchIntegrationRequest {
    BranchIntegrationRequest {
        source_ref: SOURCE_REF.to_owned(),
        target_ref: TARGET_REF.to_owned(),
        expected_source_oid: SOURCE_OID.to_owned(),
        expected_target_oid: TARGET_OID.to_owned(),
        operation: BranchIntegrationOperation::Merge,
    }
}

fn session(request: &BranchIntegrationRequest) -> BranchIntegrationSession {
    BranchIntegrationSession {
        request: request.clone(),
        worktree_path: WORKTREE.to_owned(),
        source_worktree_path: None,
        pause: None,
        unavailable_reason: None,
    }
}
