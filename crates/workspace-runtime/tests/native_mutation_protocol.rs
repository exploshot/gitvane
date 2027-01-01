use shared_types::{CommitOutcome, RebaseExecution, RevertRequest};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

fn assert_remote_pair(operation: MutationOperation, result: MutationResult) {
    let operation_json = serde_json::to_string(&operation).unwrap();
    let decoded_operation: MutationOperation = serde_json::from_str(&operation_json).unwrap();
    assert_eq!(decoded_operation.command_name(), operation.command_name());
    assert!(result.matches(&decoded_operation));

    let result_json = serde_json::to_string(&result).unwrap();
    let decoded_result: MutationResult = serde_json::from_str(&result_json).unwrap();
    assert!(decoded_result.matches(&operation));
}

#[test]
fn native_recovery_mutations_and_results_round_trip_for_remote_targets() {
    let oid = "0123456789abcdef0123456789abcdef01234567".to_owned();
    let commit = CommitOutcome { commit_oid: oid.clone(), stdout: None, stderr: None };
    let execution = RebaseExecution {
        sequencer_head_oid: oid.clone(),
        applied_step_count: 1,
        conflicted_commit_count: 0,
        pause: None,
    };
    let request = RevertRequest { commit_oid: oid.clone(), mainline_parent_index: Some(1) };

    assert_remote_pair(
        MutationOperation::RunNativeRebase {
            upstream_oid: oid.clone(),
            newbase_oid: Some(oid.clone()),
            expected_head_oid: oid,
            keep_other_branches: false,
        },
        MutationResult::RunNativeRebase(execution),
    );
    assert_remote_pair(
        MutationOperation::ContinueNativeRebase { message: None },
        MutationResult::ContinueNativeRebase(commit.clone()),
    );
    assert_remote_pair(
        MutationOperation::SkipNativeRebase {},
        MutationResult::SkipNativeRebase(commit.clone()),
    );
    assert_remote_pair(
        MutationOperation::AbortNativeRebase {
            keep_changes: false,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        MutationResult::AbortNativeRebase(commit.clone()),
    );
    assert_remote_pair(
        MutationOperation::RevertCommitRecoverable { request: request.clone() },
        MutationResult::RevertCommitRecoverable(commit.clone()),
    );
    assert_remote_pair(
        MutationOperation::RevertNoCommit { request },
        MutationResult::RevertNoCommit(commit.clone()),
    );
    assert_remote_pair(
        MutationOperation::ContinueRevert {},
        MutationResult::ContinueRevert(commit.clone()),
    );
    assert_remote_pair(MutationOperation::AbortRevert {}, MutationResult::AbortRevert(commit));
}
