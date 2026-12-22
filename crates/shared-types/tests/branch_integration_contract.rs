use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use shared_types::{
    BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationRequest,
    BranchIntegrationSession, IntegrationLeftover,
};

const SOURCE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TARGET_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) -> Value {
    let wire = serde_json::to_value(&value).expect("serialize integration DTO");
    let decoded = serde_json::from_value::<T>(wire.clone()).expect("decode integration DTO");
    assert_eq!(decoded, value);
    wire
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
fn outcome_variants_round_trip_with_explicit_kind() {
    let applied = round_trip(BranchIntegrationOutcome::Applied {
        operation: BranchIntegrationOperation::Merge,
        branch_ref: "refs/heads/main".to_owned(),
        previous_oid: TARGET_OID.to_owned(),
        result_oid: SOURCE_OID.to_owned(),
        moved_commits: 1,
        moved_commit_ids: vec![SOURCE_OID.to_owned()],
        undo_ref: "refs/heads/main@{1}".to_owned(),
        leftover: Some(IntegrationLeftover {
            worktree_path: "/temporary".to_owned(),
            reason: "busy".to_owned(),
        }),
    });
    assert_eq!(applied["kind"], "applied");
    assert_eq!(applied["leftover"]["worktreePath"], "/temporary");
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
