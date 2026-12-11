use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use shared_types::{
    BranchIntegrationBlockReason, BranchIntegrationCandidate, BranchIntegrationOperation,
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    BranchIntegrationSession, WorktreeUnavailableReason,
};

const SOURCE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TARGET_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) -> Value {
    let wire = serde_json::to_value(&value).expect("serialize integration DTO");
    let decoded = serde_json::from_value::<T>(wire.clone()).expect("decode integration DTO");
    assert_eq!(decoded, value);
    wire
}

fn candidate() -> BranchIntegrationCandidate {
    BranchIntegrationCandidate {
        target_ref: "refs/heads/main".to_owned(),
        target_oid: TARGET_OID.to_owned(),
        fast_forward: true,
        blocked_reason: Some(BranchIntegrationBlockReason::CheckedOutElsewhere {
            branch_ref: "refs/heads/main".to_owned(),
            path: "/worktree".to_owned(),
        }),
        rebase_reason: Some(BranchIntegrationBlockReason::MergeCommitReplay),
        source_commit_count: 2,
        target_commit_count: 1,
        moved_commit_ids: vec![SOURCE_OID.to_owned()],
    }
}

#[test]
fn candidate_and_preview_round_trip_with_typed_reasons_and_commit_ids() {
    let candidate_wire = round_trip(candidate());
    assert_eq!(candidate_wire["blockedReason"]["kind"], "checkedOutElsewhere");
    assert_eq!(candidate_wire["rebaseReason"]["kind"], "mergeCommitReplay");
    assert_eq!(candidate_wire["movedCommitIds"], json!([SOURCE_OID]));

    let preview_wire = round_trip(BranchIntegrationPreview {
        source_ref: "refs/heads/topic".to_owned(),
        source_oid: SOURCE_OID.to_owned(),
        candidates: vec![candidate()],
    });
    assert_eq!(preview_wire["candidates"].as_array().expect("candidates").len(), 1);
}

#[test]
fn request_round_trip_rejects_unknown_fields() {
    let request = BranchIntegrationRequest {
        source_ref: "refs/heads/topic".to_owned(),
        target_ref: "refs/heads/main".to_owned(),
        expected_source_oid: SOURCE_OID.to_owned(),
        expected_target_oid: TARGET_OID.to_owned(),
        operation: BranchIntegrationOperation::Merge,
    };
    let mut wire = round_trip(request);
    wire["untrustedExtra"] = json!(true);
    assert!(serde_json::from_value::<BranchIntegrationRequest>(wire).is_err());
}

#[test]
fn recovered_session_round_trips_with_its_original_request() {
    let request = BranchIntegrationRequest {
        source_ref: "refs/heads/topic".to_owned(),
        target_ref: "refs/heads/main".to_owned(),
        expected_source_oid: SOURCE_OID.to_owned(),
        expected_target_oid: TARGET_OID.to_owned(),
        operation: BranchIntegrationOperation::Merge,
    };
    let wire = round_trip(BranchIntegrationSession {
        request: request.clone(),
        worktree_path: "/worktree".to_owned(),
        source_worktree_path: None,
        pause: None,
        unavailable_reason: None,
    });
    assert_eq!(wire["request"]["sourceRef"], request.source_ref);
    assert_eq!(wire["worktreePath"], "/worktree");
}

#[test]
fn unavailable_integration_session_round_trips_with_a_typed_reason() {
    let wire = round_trip(BranchIntegrationSession {
        request: BranchIntegrationRequest {
            source_ref: "refs/heads/topic".to_owned(),
            target_ref: "refs/heads/main".to_owned(),
            expected_source_oid: SOURCE_OID.to_owned(),
            expected_target_oid: TARGET_OID.to_owned(),
            operation: BranchIntegrationOperation::Merge,
        },
        worktree_path: "/missing".to_owned(),
        source_worktree_path: None,
        pause: None,
        unavailable_reason: Some(WorktreeUnavailableReason::Missing),
    });
    assert_eq!(wire["unavailableReason"], "missing");
}

#[test]
fn outcome_variants_round_trip_with_explicit_kind() {
    let applied = round_trip(BranchIntegrationOutcome::Applied {
        operation: BranchIntegrationOperation::Merge,
        branch_ref: "refs/heads/main".to_owned(),
        previous_oid: TARGET_OID.to_owned(),
        result_oid: SOURCE_OID.to_owned(),
        moved_commits: 1,
        moved_commit_ids: vec![SOURCE_OID.to_owned()],
        undo_ref: "refs/heads/main@{1}".to_owned(),
    });
    assert_eq!(applied["kind"], "applied");
    let conflicted = round_trip(BranchIntegrationOutcome::Conflicted {
        operation: BranchIntegrationOperation::Merge,
        worktree_path: "/worktree".to_owned(),
        source_worktree_path: None,
        pause: None,
        paths: vec!["src/file.rs".to_owned()],
    });
    assert_eq!(conflicted["kind"], "conflicted");
    let undone = round_trip(BranchIntegrationOutcome::Undone {
        branch_ref: "refs/heads/main".to_owned(),
        previous_oid: SOURCE_OID.to_owned(),
        result_oid: TARGET_OID.to_owned(),
    });
    assert_eq!(undone["kind"], "undone");
}
