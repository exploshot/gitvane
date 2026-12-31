use providers::issue_tracker::{
    ValidatedTrackerConnection, attachment_image_url, parse_issue_preview,
};
use serde_json::{Value, json};
use shared_types::TrackerConnection;

fn connection(base: &str) -> TrackerConnection {
    TrackerConnection {
        connection_id: "tracker-1".into(),
        base_url: base.into(),
        label: "Work".into(),
        source: Default::default(),
    }
}

fn configured() -> ValidatedTrackerConnection {
    ValidatedTrackerConnection::new(&connection("https://tracker.example/youtrack/")).unwrap()
}

fn issue() -> Value {
    json!({
        "idReadable": "PROJECT_KEY-239",
        "summary": "Render <script> as text",
        "description": "First **line**\nSecond line\nThird line\nFourth line",
        "reporter": {"login": "reporter", "fullName": "Reporter"},
        "created": 1_800_000_000_000_i64,
        "updated": 1_800_000_123_456_i64,
        "resolved": null,
        "project": {"shortName": "PROJECT_KEY", "name": "Project", "iconUrl": "https://evil.example/icon.svg"},
        "tags": [{"name": "triage"}],
        "links": [{"direction": "OUTWARD", "linkType": {"name": "Depend", "sourceToTarget": "is required for", "targetToSource": "depends on", "directed": true}, "issues": [{"idReadable": "PROJECT_KEY-240", "summary": "Dependency", "resolved": null, "customFields": [{"name": "State", "value": {"name": "Open"}}]}]}],
        "subtasks": {"issues": [{"idReadable": "PROJECT_KEY-241", "resolved": 1_800_000_000_000_i64}, {"idReadable": "PROJECT_KEY-242", "resolved": null}]},
        "commentsCount": 2,
        "comments": [{"created": 1_800_000_000_000_i64, "author": {"login": "alice"}}, {"created": 1_800_000_123_456_i64, "author": {"login": "bob", "fullName": "Bob"}}],
        "customFields": [
            {"name": "State", "$type": "StateIssueCustomField", "value": {"name": "Open", "color": {"background": "#aAbBcC"}}},
            {"name": "Priority", "value": null},
            {"name": "Type", "value": {"name": "Bug", "color": null}},
            {"name": "Assignee", "$type": "MultiUserIssueCustomField", "value": [
                {"login": "alice", "fullName": "Alice", "avatarUrl": "https://evil.example/avatar.svg"},
                {"login": "bob", "fullName": null}
            ]},
            {"name": "Due Date", "$type": "DateIssueCustomField", "value": 1_800_000_000_000_i64},
            {"name": "Estimation", "value": {"minutes": 150}},
            {"name": "Spent time", "value": {"minutes": 90}}
        ]
    })
}

#[test]
fn issue_details_keep_full_description_comments_and_links() {
    let mut value = issue();
    value["comments"][0]["text"] = json!("First **reply**");
    value["comments"][1]["text"] = json!("Second reply");
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    let details = preview.details.unwrap();
    assert!(!details.partial);
    assert_eq!(
        details.description.as_deref(),
        Some("First **line**\nSecond line\nThird line\nFourth line")
    );
    let comments = details.comments.unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].body, "First **reply**");
    assert_eq!(comments[1].author.as_deref(), Some("Bob"));
    let links = details.linked_issues.unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].source, shared_types::IssueSource::YouTrack);
    assert_eq!(links[0].id, "PROJECT_KEY-240");
    assert!(details.linked_pull_requests.is_none());
}

#[test]
fn explicit_state_names_separate_active_states_from_open_and_resolved() {
    let mut value = issue();
    let state = &mut value["customFields"][0];
    state["value"]["isResolved"] = json!(false);
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::Open
    );
    value["customFields"][0]["value"]["name"] = json!("Implementation");
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::InProgress
    );
    value["customFields"][0]["value"]["name"] = json!("On hold");
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::Open
    );
    value["customFields"][0]["value"]["isResolved"] = json!(true);
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::Closed
    );
}

#[test]
fn issue_identity_and_project_cannot_be_substituted_by_server() {
    let mut value = issue();
    value["idReadable"] = json!("PROJECT_KEY-240");
    assert!(parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).is_err());
    value = issue();
    value["project"]["shortName"] = json!("OTHER");
    assert!(parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).is_err());
    assert!(parse_issue_preview(&configured(), "../secret", &issue()).is_err());
}

#[test]
fn rejects_malformed_or_unsafe_optional_field_values_instead_of_silently_defaulting() {
    let cases = [
        json!([{"name": "State", "value": {"name": "Open", "color": {"background": "url(https://evil.example)"}}}]),
        json!([{"name": "State", "value": {"name": "Open", "color": {"background": "#ffff"}}}]),
        json!([{"name": "State", "value": []}]),
        json!([{"name": "Assignee", "value": null}, {"name": "Assignee", "value": null}]),
        json!([{"name": "Assignee", "value": [{"login": "alice"}, {"login": "alice"}]}]),
        json!([{"name": "Assignee", "value": {"fullName": "Missing login"}}]),
        json!([{"name": "Due Date", "value": false}]),
        json!([{"name": "Due Date", "value": 8_640_000_000_000_001_i64}]),
    ];
    assert_eq!(cases.len(), 8);
    for custom_fields in cases {
        let mut value = issue();
        value["customFields"] = custom_fields;
        assert!(parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).is_err());
    }
}

#[test]
fn canonical_base_retains_context_path_and_binds_credentials_to_connection_and_origin() {
    let first =
        ValidatedTrackerConnection::new(&connection("https://TRACKER.example:443/youtrack"))
            .unwrap();
    assert_eq!(first.connection().base_url, "https://tracker.example/youtrack/");
    assert_eq!(
        first.issue_url("PROJECT_KEY-239").unwrap(),
        "https://tracker.example/youtrack/issue/PROJECT_KEY-239"
    );
    let same = configured();
    assert_eq!(first.credential_account(), same.credential_account());
    let mut renamed = connection("https://tracker.example/youtrack/");
    renamed.label = "Renamed".into();
    assert_eq!(
        first.credential_account(),
        ValidatedTrackerConnection::new(&renamed).unwrap().credential_account()
    );
    renamed.connection_id = "tracker-2".into();
    assert_ne!(
        first.credential_account(),
        ValidatedTrackerConnection::new(&renamed).unwrap().credential_account()
    );
    for base in [
        "https://other.example/youtrack/",
        "https://tracker.example/another/",
        "https://tracker.example:8443/youtrack/",
    ] {
        assert_ne!(
            first.credential_account(),
            ValidatedTrackerConnection::new(&connection(base)).unwrap().credential_account()
        );
    }
}

#[test]
fn rejects_credential_and_path_smuggling_urls() {
    let bases = [
        "http://tracker.example/",
        "https://user:password@tracker.example/",
        "https://tracker.example/?token=secret",
        "https://tracker.example/#secret",
        "https://tracker.example/../admin",
        "https://tracker.example/%2e%2e/admin",
        "https://tracker.example/one//two/",
        "https://tracker.example/one/./two/",
        "https://tracker.example/one\\two",
        "https://tracker.example/one two",
        "https://tracker.example/ü/",
    ];
    assert_eq!(bases.len(), 11);
    for base in bases {
        assert!(ValidatedTrackerConnection::new(&connection(base)).is_err(), "{base}");
    }
}

#[test]
fn attachment_names_resolve_only_to_files_of_the_connection() {
    let outside = [
        "https://evil.example/youtrack/api/files/1",
        "//evil.example/youtrack/api/files/1",
        "http://tracker.example/youtrack/api/files/1",
        "https://tracker.example:8443/youtrack/api/files/1",
        "https://user@tracker.example/youtrack/api/files/1",
        "/youtrack/api/files/../users/me",
        "/youtrack/api/files/%2e%2e/users/me",
        "/youtrack/api/files/a%2f..%2fusers",
        "/youtrack/api/users/me",
        "/api/files/1",
    ];
    let listing = json!([
        {"name": "empty.png", "url": null},
        {"name": "image.png", "url": "/youtrack/api/files/7-2?sign=fake"}
    ]);
    let resolved = |listing: &Value, name| attachment_image_url(&configured(), listing, name);
    assert_eq!(
        resolved(&listing, "image.png").unwrap().unwrap().as_str(),
        "https://tracker.example/youtrack/api/files/7-2?sign=fake"
    );
    assert!(resolved(&listing, "empty.png").unwrap().is_none());
    assert!(resolved(&listing, "other.png").unwrap().is_none());
    assert_eq!(outside.len(), 10);
    for url in outside {
        let listing = json!([{"name": "image.png", "url": url}]);
        assert!(resolved(&listing, "image.png").unwrap().is_none(), "{url}");
    }
}
