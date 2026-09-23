use serde_json::json;
use shared_types::{
    CreateLocalReviewThreadRequest, DiffSide, LocalPullRequestId, LocalPullRequestRevisionOid,
    LocalReviewAuthor, LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
};

#[test]
fn create_local_review_thread_request_uses_the_camel_case_wire_shape() {
    let request = CreateLocalReviewThreadRequest {
        repository_path: "/repo".to_string(),
        local_pull_request_id: LocalPullRequestId::new("pr-1"),
        expected_revision_oid: LocalPullRequestRevisionOid::new("revision"),
        thread_id: "thread-1".to_string(),
        comment_id: "comment-1".to_string(),
        author: LocalReviewAuthor::Agent { name: "reviewer".to_string() },
        body: "body".to_string(),
        created_at: 11,
        file_path: "src/lib.rs".to_string(),
        side: DiffSide::New,
        line: 7,
    };
    let wire = serde_json::to_value(request).expect("serialize request");
    let fields = wire.as_object().expect("request object");
    assert_eq!(fields.len(), 11);
    assert_eq!(wire["repositoryPath"], "/repo");
    assert_eq!(wire["localPullRequestId"], "pr-1");
    assert_eq!(wire["expectedRevisionOid"], "revision");
    assert_eq!(wire["author"], json!({"kind":"agent","name":"reviewer"}));
}

#[test]
fn stale_revision_refusal_is_typed_on_the_wire() {
    let outcome = LocalReviewThreadMutationOutcome::Refused {
        reason: LocalReviewThreadRefusal::Changed {
            expected_revision_oid: LocalPullRequestRevisionOid::new("expected"),
            observed_revision_oid: Some(LocalPullRequestRevisionOid::new("observed")),
        },
    };
    assert_eq!(
        serde_json::to_value(outcome).expect("serialize refusal"),
        json!({
            "kind":"refused",
            "reason":{
                "kind":"changed",
                "expectedRevisionOid":"expected",
                "observedRevisionOid":"observed"
            }
        })
    );
}
