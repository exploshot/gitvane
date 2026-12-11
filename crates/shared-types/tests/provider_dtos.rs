use shared_types::provider::{
    ProviderConnectRequest, ProviderIssue, ProviderIssueState, ProviderKind, ProviderReviewPage,
};

#[test]
fn provider_issue_state_filter_accepts_only_open_and_closed() {
    let cases = [(ProviderIssueState::Open, "open"), (ProviderIssueState::Closed, "closed")];
    assert_eq!(cases.len(), 2);
    for (state, wire) in cases {
        assert_eq!(serde_json::to_value(state).unwrap(), serde_json::json!(wire));
        assert_eq!(
            serde_json::from_str::<ProviderIssueState>(&format!("\"{wire}\"")).unwrap(),
            state
        );
    }
    assert!(serde_json::from_str::<ProviderIssueState>("\"merged\"").is_err());
}

#[test]
fn provider_issue_contract_preserves_intake_fields() {
    let wire = serde_json::json!({"number":17,"id":"17","title":"Review","author":"alice",
        "state":"open","assignee":null,"assignees":[],"labels":[],"source":"gitHub",
        "webUrl":"https://github.com/acme/repo/issues/17","updatedAtMillis":1791365400000_i64,
        "description":"Details","commentCount":4});
    let issue: ProviderIssue = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(issue.updated_at_millis, Some(1_791_365_400_000));
    assert_eq!(issue.description.as_deref(), Some("Details"));
    assert_eq!(issue.comment_count, Some(4));
    assert_eq!(serde_json::to_value(issue).unwrap(), wire);
}

#[test]
fn provider_issue_details_round_trip_comments_and_identity() {
    let wire = serde_json::json!({"number":17,"id":"17","title":"Review","author":"alice",
        "state":"open","assignee":null,"assignees":[],"labels":[],"source":"gitHub",
        "webUrl":"https://github.com/acme/repo/issues/17","updatedAtMillis":null,
        "description":"Details","commentCount":1,
        "details":{"description":"Details","comments":[{"body":"Comment","author":"bob","createdAtMillis":1791365400000_i64}],
        "linkedIssues":[],"linkedPullRequests":[{"source":"gitHub","id":"https://github.com/acme/repo/pull/18","title":"Fix","relationship":"cross-referenced","webUrl":"https://github.com/acme/repo/pull/18"}]}});
    let issue: ProviderIssue = serde_json::from_value(wire.clone()).unwrap();
    let details = issue.details.as_ref().unwrap();
    assert_eq!(details.comments.as_ref().unwrap().len(), 1);
    assert_eq!(
        details.linked_pull_requests.as_ref().unwrap()[0].source,
        shared_types::IssueSource::GitHub
    );
    assert_eq!(serde_json::to_value(issue).unwrap(), wire);
}

#[test]
fn provider_connection_request_rejects_unknown_secret_fields() {
    let value = serde_json::json!({"kind":"gitHub","deployment":"cloud","apiOrigin":"https://api.github.com","webOrigin":"https://github.com", "token":"fixture-token", "tokenKind":"personalAccess","proxy":null,"trustedRootPem":null});
    let parsed: ProviderConnectRequest = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed.kind, ProviderKind::GitHub);
    let mut injected = value;
    injected["redirectCredentials"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ProviderConnectRequest>(injected).is_err());
}

#[test]
fn provider_review_pages_preserve_the_section_discriminator() {
    let pages = vec![
        serde_json::json!({"kind":"files","page":{"items":[],"nextCursor":null}}),
        serde_json::json!({"kind":"comments","page":{"items":[],"pendingReview":null,"nextCursor":null}}),
        // see NGG-1935
        serde_json::json!({"kind":"checks","page":{"items":[],"nextCursor":null,"diagnostics":[]}}),
        // see NGG-1935
        serde_json::json!({"kind":"statuses","page":{"items":[],"nextCursor":null,"diagnostics":[]}}),
    ];
    assert_eq!(pages.len(), 4);
    for value in pages {
        let page: ProviderReviewPage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(page).unwrap(), value);
    }
}
