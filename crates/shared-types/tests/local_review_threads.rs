use serde_json::Value;
use shared_types::{
    CreateLocalReviewThreadRequest, DiffSide, ListLocalReviewThreadsRequest, LocalPullRequestId,
    LocalPullRequestProjection, LocalPullRequestRevisionOid, LocalReviewAnchorOutcome,
    LocalReviewAuthor, LocalReviewComment, LocalReviewThread, LocalReviewThreadListOutcome,
    LocalReviewThreadListing, LocalReviewThreadMutation, LocalReviewThreadMutationOutcome,
    LocalReviewThreadRefusal, ReplyLocalReviewThreadRequest, ResolveLocalReviewThreadRequest,
    ReviewAnchor,
};

fn anchor() -> ReviewAnchor {
    ReviewAnchor {
        file_path: "src/lib.rs".to_string(),
        side: DiffSide::New,
        line_start: 7,
        line_end: 7,
        base_oid: "a".repeat(40),
        head_oid: "b".repeat(40),
        context_hash: "c".repeat(64),
        target_hash: "d".repeat(64),
    }
}

fn thread() -> LocalReviewThread {
    LocalReviewThread {
        id: "thread-1".to_string(),
        anchor: anchor(),
        anchor_outcome: LocalReviewAnchorOutcome::Kept,
        comments: vec![LocalReviewComment {
            id: "comment-1".to_string(),
            author: LocalReviewAuthor::Agent { name: "reviewer".to_string() },
            body: "Please adjust this line.".to_string(),
            created_at: 17,
        }],
        resolved: false,
    }
}

fn round_trip<T>(value: T) -> Value
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_value(&value).expect("serialize");
    assert_eq!(serde_json::from_value::<T>(json.clone()).expect("deserialize"), value);
    json
}

#[test]
fn local_review_thread_requests_and_outcomes_round_trip() {
    let requests = [
        serde_json::to_value(CreateLocalReviewThreadRequest {
            repository_path: "/repo".to_string(),
            local_pull_request_id: LocalPullRequestId::new("pr-1"),
            expected_revision_oid: LocalPullRequestRevisionOid::new("revision"),
            thread_id: "thread-1".to_string(),
            comment_id: "comment-1".to_string(),
            author: LocalReviewAuthor::Human,
            body: "body".to_string(),
            created_at: 9,
            file_path: "src/lib.rs".to_string(),
            side: DiffSide::New,
            line: 7,
        })
        .expect("create request"),
        serde_json::to_value(ReplyLocalReviewThreadRequest {
            repository_path: "/repo".to_string(),
            local_pull_request_id: LocalPullRequestId::new("pr-1"),
            expected_revision_oid: LocalPullRequestRevisionOid::new("revision"),
            thread_id: "thread-1".to_string(),
            comment_id: "comment-2".to_string(),
            author: LocalReviewAuthor::Human,
            body: "reply".to_string(),
            created_at: 10,
        })
        .expect("reply request"),
        serde_json::to_value(ResolveLocalReviewThreadRequest {
            repository_path: "/repo".to_string(),
            local_pull_request_id: LocalPullRequestId::new("pr-1"),
            expected_revision_oid: LocalPullRequestRevisionOid::new("revision"),
            thread_id: "thread-1".to_string(),
            resolved: true,
        })
        .expect("resolve request"),
        serde_json::to_value(ListLocalReviewThreadsRequest {
            repository_path: "/repo".to_string(),
            local_pull_request_id: LocalPullRequestId::new("pr-1"),
            expected_revision_oid: LocalPullRequestRevisionOid::new("revision"),
        })
        .expect("list request"),
    ];
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|request| request.get("repositoryPath").is_some()));

    let mutation = LocalReviewThreadMutationOutcome::Updated {
        result: Box::new(LocalReviewThreadMutation {
            revision_oid: LocalPullRequestRevisionOid::new("next"),
            thread: thread(),
            projection: LocalPullRequestProjection::Current,
            projection_failure: None,
        }),
    };
    let listing = LocalReviewThreadListOutcome::Listed {
        result: LocalReviewThreadListing {
            revision_oid: LocalPullRequestRevisionOid::new("next"),
            threads: vec![thread()],
        },
    };
    assert_eq!(round_trip(mutation)["kind"], "updated");
    assert_eq!(round_trip(listing)["kind"], "listed");
    assert_eq!(
        round_trip(LocalReviewThreadMutationOutcome::Refused {
            reason: LocalReviewThreadRefusal::AnchorOutsideDiff,
        })["kind"],
        "refused"
    );
}
