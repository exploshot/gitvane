use serde_json::{Value, json};
use shared_types::{
    ConnectedIssue, IssueSource, RepositoryTrackerBinding, TrackerAsset, TrackerColor,
    TrackerConnection, TrackerIssueListFailure, TrackerIssueOutcome, TrackerIssuePreview,
};

fn issue_wire() -> Value {
    json!({
        "connectionId": "tracker-1",
        "issueId": "PROJECT_KEY-239",
        "summary": "Review <script> as plain text",
        "project": { "key": "PROJECT_KEY", "name": "Project", "icon": null },
        "issueType": null,
        "state": { "name": "In Progress", "color": { "red": 12, "green": 34, "blue": 56 } },
        "stateCategory": "inProgress",
        "priority": null,
        "assignees": [
            { "login": "alice", "name": "Alice", "avatar": { "assetId": "asset-1" } },
            { "login": "bob", "name": null, "avatar": null }
        ],
        "labels": ["triage"],
        "dueDateMillis": 1_800_000_000_000_i64,
        "resolvedAtMillis": null,
        "descriptionExcerpt": "First **line**",
        "reporter": { "login": "reporter", "name": "Reporter", "avatar": null },
        "createdAtMillis": 1_800_000_000_000_i64,
        "updatedAtMillis": 1_800_000_123_456_i64,
        "linkedIssues": [{ "issueId": "PROJECT_KEY-240", "summary": "Dependency", "linkType": "Depend", "state": null, "resolvedAtMillis": null }],
        "subtaskProgress": { "resolved": 1, "total": 2 },
        "estimateMinutes": 150,
        "spentMinutes": 90,
        "commentCount": 1,
        "latestComment": { "author": { "login": "reviewer", "name": null, "avatar": null }, "createdAtMillis": 1_800_000_123_456_i64 }
    })
}

#[test]
fn hovercard_preview_contract_round_trips_additive_fields_and_nullable_values() {
    let wire = issue_wire();
    let preview: TrackerIssuePreview = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(preview.linked_issues.len(), 1);
    assert_eq!(preview.subtask_progress.as_ref().unwrap().resolved, 1);
    assert_eq!(preview.latest_comment.as_ref().unwrap().author.as_ref().unwrap().login, "reviewer");
    assert_eq!(serde_json::to_value(preview).unwrap(), wire);
    let mut absent = issue_wire();
    for field in [
        "descriptionExcerpt",
        "reporter",
        "createdAtMillis",
        "updatedAtMillis",
        "subtaskProgress",
        "estimateMinutes",
        "spentMinutes",
        "commentCount",
        "latestComment",
    ] {
        absent[field] = Value::Null;
    }
    absent["linkedIssues"] = json!([]);
    let preview: TrackerIssuePreview = serde_json::from_value(absent.clone()).unwrap();
    assert_eq!(serde_json::to_value(preview).unwrap(), absent);
}

#[test]
fn latest_comment_contract_accepts_null_author() {
    let mut wire = issue_wire();
    wire["latestComment"]["author"] = Value::Null;
    let preview: TrackerIssuePreview = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(preview.latest_comment.as_ref().unwrap().author, None);
    assert_eq!(serde_json::to_value(preview).unwrap(), wire);
}

#[test]
fn tracker_issue_details_round_trip_nullable_provider_fields() {
    let mut wire = issue_wire();
    wire["details"] = json!({
        "description": "Full description\nFourth line",
        "comments": [{"body":"Reply","author":"alice","createdAtMillis":1_800_000_000_000_i64}],
        "linkedIssues": [{"source":"youTrack","id":"PROJECT_KEY-240","title":"Dependency","relationship":"blocks","webUrl":null}],
        "linkedPullRequests": null
    });
    let issue: TrackerIssuePreview = serde_json::from_value(wire.clone()).unwrap();
    let details = issue.details.as_ref().unwrap();
    assert_eq!(details.comments.as_ref().unwrap().len(), 1);
    assert_eq!(
        details.linked_issues.as_ref().unwrap()[0].source,
        shared_types::IssueSource::YouTrack
    );
    assert_eq!(serde_json::to_value(issue).unwrap(), wire);
}

#[test]
fn rich_issue_preserves_nullable_fields_multiple_assignees_and_timestamp_precision() {
    let connected = ConnectedIssue {
        id: "PROJECT_KEY-239".to_owned(),
        title: "Review".to_owned(),
        state: "Open".to_owned(),
        assignee: Some("alice".to_owned()),
        labels: vec!["triage".to_owned()],
        url: "https://tracker.example/issue/PROJECT_KEY-239".to_owned(),
        source: IssueSource::YouTrack,
    };
    assert_eq!(serde_json::to_value(&connected).unwrap()["source"], "youTrack");
    let wire = issue_wire();
    let preview: TrackerIssuePreview = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(preview.assignees.len(), 2);
    assert_eq!(preview.due_date_millis, Some(1_800_000_000_000));
    assert_eq!(preview.resolved_at_millis, None);
    assert_eq!(serde_json::to_value(preview).unwrap(), wire);

    let mut resolved = wire;
    resolved["resolvedAtMillis"] = json!(1_800_000_123_456_i64);
    let preview: TrackerIssuePreview = serde_json::from_value(resolved.clone()).unwrap();
    assert_eq!(preview.resolved_at_millis, Some(1_800_000_123_456));
    assert_eq!(serde_json::to_value(preview).unwrap(), resolved);
}

#[test]
fn issue_outcomes_are_discriminated_without_reading_error_messages() {
    let values = [
        json!({ "kind": "found", "issue": issue_wire() }),
        json!({ "kind": "notFound", "connectionId": "tracker-1", "issueId": "NGG-239" }),
        json!({ "kind": "signInRequired", "connectionId": "tracker-1", "issueId": "NGG-239" }),
        json!({ "kind": "unavailable", "connectionId": "tracker-1", "issueId": "NGG-239", "reason": "connectionUnavailable" }),
        json!({ "kind": "unavailable", "connectionId": "tracker-1", "issueId": "NGG-239", "reason": "network" }),
        json!({ "kind": "unavailable", "connectionId": "tracker-1", "issueId": "NGG-239", "reason": { "rateLimited": { "retryAfterSeconds": 60 } } }),
        json!({ "kind": "unavailable", "connectionId": "tracker-1", "issueId": "NGG-239", "reason": "invalidResponse" }),
    ];
    assert_eq!(values.len(), 7);
    for value in values {
        let outcome: TrackerIssueOutcome = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(outcome).unwrap(), value);
    }
    assert!(serde_json::from_value::<TrackerIssueOutcome>(json!({ "kind": "unknown" })).is_err());
}

#[test]
fn list_rate_limit_round_trips_with_retry_seconds() {
    let value = json!({ "rateLimited": { "retryAfterSeconds": 17 } });
    let failure: TrackerIssueListFailure = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(failure).unwrap(), value);
}

#[test]
fn nonsecret_connection_and_repository_bindings_round_trip_and_reject_tokens() {
    let connection = json!({
        "connectionId": "tracker-1", "baseUrl": "https://tracker.example/youtrack/", "label": "Work", "source": "youTrack"
    });
    let decoded: TrackerConnection = serde_json::from_value(connection.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), connection);
    let mut with_secret = connection;
    with_secret["token"] = json!("must-not-be-persisted");
    assert!(serde_json::from_value::<TrackerConnection>(with_secret).is_err());

    let binding = json!({
        "repositoryPath": "/repositories/project", "connectionId": "tracker-1",
        "prefixes": ["NGG", "PROJECT_KEY"]
    });
    let decoded: RepositoryTrackerBinding = serde_json::from_value(binding.clone()).unwrap();
    assert_eq!(decoded.prefixes.len(), 2);
    assert_eq!(serde_json::to_value(decoded).unwrap(), binding);
}

#[test]
fn colors_accept_only_rgb_bytes_and_assets_do_not_carry_provider_urls() {
    let invalid_colors = [
        json!("url(https://untrusted.example)"),
        json!({ "red": 256, "green": 0, "blue": 0 }),
        json!({ "red": -1, "green": 0, "blue": 0 }),
        json!({ "red": 0, "green": 0, "blue": 0, "css": "background-image:url(x)" }),
    ];
    assert_eq!(invalid_colors.len(), 4);
    for value in invalid_colors {
        assert!(serde_json::from_value::<TrackerColor>(value).is_err());
    }
    assert!(
        serde_json::from_value::<TrackerAsset>(json!({
            "assetId": "asset-1", "url": "https://untrusted.example/avatar.svg"
        }))
        .is_err()
    );
}

#[test]
fn issue_details_omit_false_partial_and_retain_true() {
    use shared_types::IssueDetails;
    for partial in [false, true] {
        let details = IssueDetails {
            jira: None,
            description: None,
            comments: None,
            linked_issues: None,
            linked_pull_requests: None,
            partial,
        };
        let wire = serde_json::to_value(&details).unwrap();
        assert_eq!(wire.get("partial"), partial.then_some(&Value::Bool(true)));
        assert_eq!(serde_json::from_value::<IssueDetails>(wire).unwrap(), details);
    }
}
