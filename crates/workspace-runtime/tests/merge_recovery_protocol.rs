use shared_types::{
    MergeCleanup, MergeOutcome, MergeRecoveryState, MergeRecoveryToken, MergeStatus,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const WORKTREE: &str = "/repository/lane";
const HEAD_REF: &str = "refs/heads/lane";
const HEAD_OID: &str = "1111111111111111111111111111111111111111";
const SOURCE_OID: &str = "2222222222222222222222222222222222222222";
const FINGERPRINT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const CONFLICT_PATH: &str = "conflict.txt";
const RESOLUTION_PATH: &str = "head-only.txt";
const MERGE_MESSAGE: &str = "chosen merge subject";
const MIN_PENDING_CONFLICTS: usize = 1;

fn session() -> MergeRecoveryToken {
    MergeRecoveryToken {
        worktree_path: WORKTREE.to_owned(),
        head_ref: Some(HEAD_REF.to_owned()),
        head_oid: HEAD_OID.to_owned(),
        merge_head_oid: SOURCE_OID.to_owned(),
        orig_head_oid: HEAD_OID.to_owned(),
        merge_head_fingerprint: FINGERPRINT.to_owned(),
    }
}

fn outcome(status: MergeStatus) -> MergeOutcome {
    MergeOutcome {
        status,
        head_oid: HEAD_OID.to_owned(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard_backup: None,
    }
}

#[test]
fn merge_recovery_read_wire_keeps_session_and_pending_paths() {
    let operation = ReadOperation::MergeRecovery {};
    let decoded: ReadOperation =
        serde_json::from_value(serde_json::to_value(&operation).unwrap()).unwrap();
    assert_eq!(decoded.command_name(), operation.command_name());
    let result = ReadResult::MergeRecovery(MergeRecoveryState::Conflicted {
        session: session(),
        pending_conflicts: vec![CONFLICT_PATH.to_owned()],
    });
    let decoded: ReadResult =
        serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
    assert!(decoded.matches(&operation));
    decoded.validate_indexed_history(&operation).unwrap();
    let ReadResult::MergeRecovery(MergeRecoveryState::Conflicted {
        session: actual,
        pending_conflicts,
    }) = decoded
    else {
        panic!("conflicted merge recovery state expected")
    };
    assert_eq!(actual, session());
    assert!(pending_conflicts.len() >= MIN_PENDING_CONFLICTS);
    assert_eq!(pending_conflicts, [CONFLICT_PATH]);
}

#[test]
fn merge_recovery_mutations_require_an_expected_session() {
    assert!(
        serde_json::from_value::<MutationOperation>(serde_json::json!({
            "operation": "continueMerge", "parameters": {"cleanup": false}
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<MutationOperation>(serde_json::json!({
            "operation": "abortMerge", "parameters": {}
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<MutationOperation>(serde_json::json!({
            "operation": "continueMerge", "parameters": {"expected": null}
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<MutationOperation>(serde_json::json!({
            "operation": "abortMerge", "parameters": {"expected": null}
        }))
        .is_err()
    );
}

#[test]
fn merge_recovery_mutations_round_trip_the_expected_session() {
    let resume = MutationOperation::ContinueMerge {
        expected: session(),
        resolution_paths: vec![RESOLUTION_PATH.to_owned()],
        message: Some(MERGE_MESSAGE.to_owned()),
        cleanup: true,
    };
    let resume_json = serde_json::to_value(&resume).unwrap();
    let resume: MutationOperation = serde_json::from_value(resume_json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&resume).unwrap(), resume_json);
    let MutationOperation::ContinueMerge { expected, resolution_paths, message, cleanup } = &resume
    else {
        panic!("merge resume expected")
    };
    assert_eq!(*expected, session());
    assert_eq!(resolution_paths, &[RESOLUTION_PATH]);
    assert_eq!(message.as_deref(), Some(MERGE_MESSAGE));
    assert!(*cleanup);
    let resumed = MutationResult::ContinueMerge(outcome(MergeStatus::Merged));
    let decoded: MutationResult =
        serde_json::from_value(serde_json::to_value(&resumed).unwrap()).unwrap();
    assert!(decoded.matches(&resume));

    let abort = MutationOperation::AbortMerge { expected: session(), discard: false };
    let abort_json = serde_json::to_value(&abort).unwrap();
    let abort: MutationOperation = serde_json::from_value(abort_json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&abort).unwrap(), abort_json);
    let MutationOperation::AbortMerge { expected, discard } = &abort else {
        panic!("merge abort expected")
    };
    assert_eq!(*expected, session());
    assert!(!*discard);
    let aborted = MutationResult::AbortMerge(outcome(MergeStatus::Aborted));
    let decoded: MutationResult =
        serde_json::from_value(serde_json::to_value(&aborted).unwrap()).unwrap();
    assert!(decoded.matches(&abort));
}

#[test]
fn merge_resolution_selection_defaults_to_empty_and_cannot_override_abort() {
    let resume = serde_json::from_value::<MutationOperation>(serde_json::json!({
        "operation": "continueMerge", "parameters": {"expected": session()}
    }))
    .unwrap();
    let MutationOperation::ContinueMerge { expected, resolution_paths, message, .. } = resume
    else {
        panic!("merge resume expected")
    };
    assert_eq!(expected, session());
    assert_eq!(message, None);
    assert_eq!(resolution_paths, Vec::<String>::new());
    assert!(
        serde_json::from_value::<MutationOperation>(serde_json::json!({
            "operation": "abortMerge",
            "parameters": {"expected": session(), "resolutionPaths": [RESOLUTION_PATH]}
        }))
        .is_err()
    );
}

#[test]
fn merge_recovery_results_reject_other_operations() {
    let read = ReadResult::MergeRecovery(MergeRecoveryState::Idle);
    assert!(!read.matches(&ReadOperation::MergeConflicts {}));
    let resume = MutationOperation::ContinueMerge {
        expected: session(),
        resolution_paths: Vec::new(),
        message: None,
        cleanup: false,
    };
    let abort = MutationOperation::AbortMerge { expected: session(), discard: false };
    assert!(!MutationResult::AbortMerge(outcome(MergeStatus::Aborted)).matches(&resume));
    assert!(!MutationResult::ContinueMerge(outcome(MergeStatus::Merged)).matches(&abort));
}
