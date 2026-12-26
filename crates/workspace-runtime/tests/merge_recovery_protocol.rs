use shared_types::{
    DiscardCaptureOutcome, MergeCleanup, MergeOutcome, MergeRecoveryToken, MergeStatus,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const WORKTREE: &str = "/repository/lane";
const HEAD_REF: &str = "refs/heads/lane";
const HEAD_OID: &str = "1111111111111111111111111111111111111111";
const SOURCE_OID: &str = "2222222222222222222222222222222222222222";
const FINGERPRINT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const RESOLUTION_PATH: &str = "head-only.txt";
const MERGE_MESSAGE: &str = "chosen merge subject";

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
        local_changes: None,
        status,
        head_oid: HEAD_OID.to_owned(),
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    }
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

    let abort = MutationOperation::AbortMerge {
        expected: session(),
        discard: false,
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        keep_changes: false,
    };
    let abort_json = serde_json::to_value(&abort).unwrap();
    let abort: MutationOperation = serde_json::from_value(abort_json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&abort).unwrap(), abort_json);
    let MutationOperation::AbortMerge {
        expected,
        discard,
        confirm_without_backup,
        confirmed_unsaved_paths,
        keep_changes,
    } = &abort
    else {
        panic!("merge abort expected")
    };
    assert_eq!(*expected, session());
    assert!(!*discard);
    assert!(!*confirm_without_backup);
    assert!(confirmed_unsaved_paths.is_empty());
    assert!(!*keep_changes);
    let aborted = MutationResult::AbortMerge(outcome(MergeStatus::Aborted));
    let decoded: MutationResult =
        serde_json::from_value(serde_json::to_value(&aborted).unwrap()).unwrap();
    assert!(decoded.matches(&abort));
}
