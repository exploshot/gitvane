use shared_types::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution, MappedProviderRepository,
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, ReverseRepositoryLinkResolution, WorkspaceReview,
};

#[test]
fn mapped_repository_exports_camel_case_stale_remote_url() {
    let wire = serde_json::json!({
        "repository": {
            "connectionId": "connection", "remoteId": "42", "fullPath": "group/current",
            "webUrl": "https://git.example.test/group/current", "canWrite": true
        },
        "staleRemoteUrl": {
            "remoteFullPath": "group/previous", "currentFullPath": "group/current"
        }
    });
    let mapped: MappedProviderRepository = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(mapped).unwrap(), wire);
}

#[test]
fn forward_link_unavailable_is_a_closed_resolution() {
    let value = serde_json::json!({
        "resolution": { "kind": "unavailable" },
        "unrecognizedRemotes": [],
        "unconnectedHosts": [],
    });
    let outcome: ForwardRepositoryLinkOutcome =
        serde_json::from_value(value.clone()).expect("unavailable resolution");
    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::Unavailable);
    assert_eq!(serde_json::to_value(outcome).expect("serialized outcome"), value);
}

#[test]
fn reverse_link_returns_only_an_opaque_repository_id() {
    let value = serde_json::json!({
        "kind": "resolved",
        "localRepositoryId": "0123456789abcdef0123456789abcdef",
    });
    let resolution: ReverseRepositoryLinkResolution =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(resolution).unwrap(), value);
    let injected = serde_json::json!({
        "kind": "resolved",
        "localRepositoryId": "0123456789abcdef0123456789abcdef",
        "repoPath": "/private/checkout",
    });
    assert!(serde_json::from_value::<ReverseRepositoryLinkResolution>(injected).is_err());
}

fn review() -> WorkspaceReview {
    WorkspaceReview {
        connection_id: "connection".to_string(),
        remote_id: "repository".to_string(),
        full_path: "group/repository".to_string(),
        number: 7,
    }
}

#[test]
fn remote_branch_review_request_is_closed_to_its_exact_selection_fence() {
    let value = serde_json::json!({
        "repoPath": "/repositories/project",
        "remoteRefName": "refs/remotes/origin/topic",
        "expectedOid": "0123456789012345678901234567890123456789",
    });
    let request: ResolveRemoteBranchReviewRequest = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(request).unwrap(), value);

    let mut injected = value;
    injected["providerRepositoryId"] = serde_json::json!("fabricated");
    assert!(serde_json::from_value::<ResolveRemoteBranchReviewRequest>(injected).is_err());
}

#[test]
fn remote_branch_review_resolution_preserves_only_closed_outcomes() {
    let resolved = serde_json::json!({ "kind": "resolved", "review": {
        "connectionId": "connection", "remoteId": "repository",
        "fullPath": "group/repository", "number": 7,
    }});
    let value: ResolveRemoteBranchReviewResolution =
        serde_json::from_value(resolved.clone()).unwrap();
    assert_eq!(value, ResolveRemoteBranchReviewResolution::Resolved { review: review() });
    assert_eq!(serde_json::to_value(value).unwrap(), resolved);

    let unavailable = serde_json::json!({ "kind": "unavailable", "reason": "staleExpectedOid" });
    let value: ResolveRemoteBranchReviewResolution =
        serde_json::from_value(unavailable.clone()).unwrap();
    assert_eq!(
        value,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::StaleExpectedOid,
        }
    );
    assert_eq!(serde_json::to_value(value).unwrap(), unavailable);

    let unknown = serde_json::json!({ "kind": "unavailable", "reason": "fallback" });
    assert!(serde_json::from_value::<ResolveRemoteBranchReviewResolution>(unknown).is_err());
}
