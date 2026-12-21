use providers::issue_sources;
use providers::issue_tracker::{
    TrackerIssueQuery, ValidatedTrackerConnection, attachment_image_url, parse_issue_preview,
    validate_prefix,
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
fn hovercard_description_reporter_and_epoch_millis_are_bounded() {
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &issue()).unwrap();
    assert_eq!(
        preview.description_excerpt.as_deref(),
        Some("First **line**\nSecond line\nThird line")
    );
    assert_eq!(preview.reporter.as_ref().unwrap().name.as_deref(), Some("Reporter"));
    assert_eq!(preview.created_at_millis, Some(1_800_000_000_000));
    assert_eq!(preview.updated_at_millis, Some(1_800_000_123_456));
    let mut value = issue();
    value["description"] = json!("é".repeat(2_049));
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value)
            .unwrap()
            .description_excerpt
            .unwrap()
            .len(),
        4_096
    );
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
fn incomplete_tracker_comments_are_explicitly_unavailable() {
    let mut value = issue();
    value["comments"][0]["text"] = json!("Only one body");
    value["comments"].as_array_mut().unwrap().remove(1);
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    let details = preview.details.unwrap();
    assert_eq!(details.comments, None);
    assert!(details.partial);
}

#[test]
fn tracker_links_survive_absent_description_and_comments() {
    let mut value = issue();
    value.as_object_mut().unwrap().remove("description");
    value.as_object_mut().unwrap().remove("comments");
    value.as_object_mut().unwrap().remove("commentsCount");
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    let details = preview.details.unwrap();
    assert!(details.description.is_none());
    assert!(details.comments.is_none());
    assert_eq!(details.linked_issues.as_ref().unwrap().len(), 1);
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
    value["customFields"][0]["value"]["isResolved"] = json!(true);
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::Closed
    );
}

#[test]
fn multiple_unresolved_open_states_do_not_depend_on_the_project_default() {
    let mut value = issue();
    value["customFields"][0]["projectCustomField"] =
        json!({"defaultValues": [{"id": "state-submitted"}]});
    value["customFields"][0]["value"]["isResolved"] = json!(false);
    for (id, name) in [("state-submitted", "Submitted"), ("state-open", "Open")] {
        value["customFields"][0]["value"]["id"] = json!(id);
        value["customFields"][0]["value"]["name"] = json!(name);
        assert_eq!(
            parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
            shared_types::TrackerStateCategory::Open
        );
    }
}

#[test]
fn project_default_is_open_and_other_custom_unresolved_state_is_in_progress() {
    let mut value = issue();
    value["customFields"][0]["projectCustomField"] =
        json!({"defaultValues": [{"id": "state-backlog"}]});
    value["customFields"][0]["value"]["isResolved"] = json!(false);
    value["customFields"][0]["value"]["id"] = json!("state-backlog");
    value["customFields"][0]["value"]["name"] = json!("Backlog");
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::Open
    );
    value["customFields"][0]["value"]["id"] = json!("state-testing");
    value["customFields"][0]["value"]["name"] = json!("In Testing");
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
        shared_types::TrackerStateCategory::InProgress
    );
}

#[test]
fn known_active_default_states_remain_in_progress() {
    let mut value = issue();
    value["customFields"][0]["projectCustomField"] =
        json!({"defaultValues": [{"id": "state-active"}]});
    value["customFields"][0]["value"]["id"] = json!("state-active");
    value["customFields"][0]["value"]["isResolved"] = json!(false);
    for name in ["In Progress", "In Review", "Implementation", "In Testing"] {
        value["customFields"][0]["value"]["name"] = json!(name);
        assert_eq!(
            parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().state_category,
            shared_types::TrackerStateCategory::InProgress
        );
    }
}

#[test]
fn hovercard_links_subtasks_periods_and_comments_are_parsed() {
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &issue()).unwrap();
    assert_eq!(preview.linked_issues.len(), 1);
    assert_eq!(preview.linked_issues[0].link_type, "is required for");
    assert_eq!(preview.linked_issues[0].state.as_ref().unwrap().name, "Open");
    assert_eq!(preview.subtask_progress.as_ref().unwrap().resolved, 1);
    assert_eq!(preview.subtask_progress.as_ref().unwrap().total, 2);
    assert_eq!(preview.estimate_minutes, Some(150));
    assert_eq!(preview.spent_minutes, Some(90));
    assert_eq!(preview.comment_count, Some(2));
    assert_eq!(
        preview.latest_comment.as_ref().unwrap().author.as_ref().unwrap().name.as_deref(),
        Some("Bob")
    );
    let mut reversed = issue();
    reversed["comments"].as_array_mut().unwrap().reverse();
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &reversed)
            .unwrap()
            .latest_comment
            .unwrap()
            .author
            .unwrap()
            .login,
        "bob"
    );
}

#[test]
fn hovercard_link_names_follow_outward_inward_and_undirected_directions() {
    let depend = json!({"name": "Depend", "sourceToTarget": "is required for", "targetToSource": "depends on", "directed": true});
    let relates = json!({"name": "Relates", "sourceToTarget": "relates to", "targetToSource": "", "directed": false});
    let cases = [
        ("OUTWARD", &depend, "is required for"),
        ("INWARD", &depend, "depends on"),
        ("BOTH", &relates, "relates to"),
    ];
    for (direction, link_type, expected) in cases {
        let mut value = issue();
        value["links"][0]["direction"] = json!(direction);
        value["links"][0]["linkType"] = link_type.clone();
        let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
        assert_eq!(preview.linked_issues[0].link_type, expected);
    }
}

#[test]
fn hovercard_latest_comment_uses_maximum_created_even_when_not_last() {
    let mut value = issue();
    value["comments"].as_array_mut().unwrap().reverse();
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.latest_comment.unwrap().author.unwrap().login, "bob");
}

#[test]
fn hovercard_latest_comment_accepts_null_author() {
    let mut value = issue();
    value["comments"][1]["author"] = Value::Null;
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.latest_comment.unwrap().author, None);
}

#[test]
fn hovercard_incomplete_comment_collection_omits_latest_comment() {
    let mut value = issue();
    let count = value["commentsCount"].as_u64().unwrap();
    value["comments"].as_array_mut().unwrap().remove(1);
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.comment_count, Some(count));
    assert_eq!(preview.latest_comment, None);
    assert!(preview.details.unwrap().partial);
}

#[test]
fn hovercard_comment_collection_over_wire_limit_omits_latest_comment() {
    let mut value = issue();
    value["commentsCount"] = json!(1_001);
    value["comments"] = json!(
        (0..1_001)
            .map(|index| json!({"created": index, "author": {"login": "alice"}}))
            .collect::<Vec<_>>()
    );
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.comment_count, Some(1_001));
    assert_eq!(preview.latest_comment, None);
    assert!(preview.details.unwrap().partial);
}

#[test]
fn hovercard_absent_optional_fields_are_omitted() {
    let mut value = issue();
    for field in [
        "description",
        "reporter",
        "created",
        "updated",
        "links",
        "subtasks",
        "commentsCount",
        "comments",
    ] {
        value.as_object_mut().unwrap().remove(field);
    }
    value["customFields"] = json!([]);
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.description_excerpt, None);
    assert_eq!(preview.reporter, None);
    assert_eq!(preview.created_at_millis, None);
    assert_eq!(preview.updated_at_millis, None);
    assert!(preview.linked_issues.is_empty());
    assert_eq!(preview.subtask_progress, None);
    assert_eq!(preview.estimate_minutes, None);
    assert_eq!(preview.spent_minutes, None);
    assert_eq!(preview.comment_count, None);
    assert_eq!(preview.latest_comment, None);
}

#[test]
fn hovercard_malformed_and_over_limit_fields_report_paths() {
    let cases = [
        ("description", json!("x".repeat(providers::MAX_PROSE_BYTES + 1))),
        ("reporter.login", json!({"fullName": "Missing login"})),
        ("created", json!(false)),
        ("updated", json!(i64::MAX)),
        ("tags", json!((0..65).map(|i| json!({"name": format!("tag-{i}")})).collect::<Vec<_>>())),
        ("links", json!((0..33).map(|_| json!({"direction": "BOTH", "linkType": {"name": "Relates"}, "issues": []})).collect::<Vec<_>>())),
        ("subtasks.issues", json!({"issues": [false]})),
        ("commentsCount", json!(-1)),
        ("comments[0].created", json!([{"author": {"login": "alice"}, "created": "yesterday"}, {"author": {"login": "bob"}, "created": 1}])),
    ];
    assert_eq!(cases.len(), 9);
    for (path, invalid) in cases {
        let mut value = issue();
        let key = path.split(['.', '[']).next().unwrap();
        value[key] = invalid;
        let error = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap_err();
        assert!(error.to_string().contains(path), "{path}: {error}");
    }
    let mut value = issue();
    value["customFields"][5]["value"] = json!({"minutes": -1});
    assert!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value)
            .unwrap_err()
            .to_string()
            .contains("customFields[5].value.minutes")
    );
    value = issue();
    value["links"][0]["issues"][0]["customFields"][0]["value"] = json!([]);
    assert!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value)
            .unwrap_err()
            .to_string()
            .contains("links[0].issues[0].customFields[0].value.name")
    );
    value = issue();
    value["commentsCount"] = json!(129);
    value["comments"] = json!(
        (0..129)
            .map(|index| json!({"created": index, "author": {"login": "alice"}}))
            .collect::<Vec<_>>()
    );
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.comment_count, Some(129));
    assert_eq!(preview.latest_comment, None);
    for (path, mutate) in [
        (
            "customFields[6].value.minutes",
            ("customFields", 6, "value", json!({"minutes": 10_000_001})),
        ),
        (
            "links[0].issues[0].idReadable",
            ("links", 0, "issues", json!([{"idReadable": "../bad", "summary": "Dependency"}])),
        ),
        (
            "comments[1].author.login",
            ("comments", 1, "author", json!({"fullName": "Missing login"})),
        ),
    ] {
        let mut value = issue();
        let (root, index, field, invalid) = mutate;
        value[root][index][field] = invalid;
        assert!(
            parse_issue_preview(&configured(), "PROJECT_KEY-239", &value)
                .unwrap_err()
                .to_string()
                .contains(path),
            "{path}"
        );
    }
    let mut value = issue();
    value["commentsCount"] = json!(1_000_001);
    assert!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value)
            .unwrap_err()
            .to_string()
            .contains("commentsCount")
    );
}

#[test]
fn real_issue_shape_preserves_optional_fields_assignees_and_dates_without_asset_urls() {
    assert_eq!(
        TrackerIssueQuery::Open.search("PROJECT_KEY").unwrap(),
        "in: PROJECT_KEY #Unresolved"
    );
    assert_eq!(
        TrackerIssueQuery::Assigned.search("PROJECT_KEY").unwrap(),
        "in: PROJECT_KEY for: me #Unresolved"
    );
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &issue()).unwrap();
    assert_eq!(preview.connection_id, "tracker-1");
    assert_eq!(preview.summary, "Render <script> as text");
    assert_eq!(preview.assignees.len(), 2);
    assert_eq!(preview.assignees[0].name.as_deref(), Some("Alice"));
    assert_eq!(preview.assignees[1].name, None);
    assert_eq!(preview.assignees[0].avatar, None);
    assert_eq!(preview.project.icon, None);
    assert_eq!(preview.priority, None);
    assert_eq!(preview.issue_type.as_ref().unwrap().name, "Bug");
    let color = preview.state.as_ref().unwrap().color.unwrap();
    assert_eq!((color.red, color.green, color.blue), (170, 187, 204));
    assert_eq!(preview.due_date_millis, Some(1_800_000_000_000));
    assert_eq!(preview.resolved_at_millis, None);
    let normalized =
        issue_sources::tracker(&connection("https://tracker.example/youtrack/"), &preview).unwrap();
    assert_eq!(normalized.labels, vec!["triage".to_owned()]);
    assert_eq!(normalized.assignee.as_deref(), Some("alice"));
    assert!(normalized.url.ends_with("/issue/PROJECT_KEY-239"));
}

#[test]
fn missing_optional_custom_fields_and_single_or_null_assignee_are_valid() {
    let mut value = issue();
    value["customFields"] = json!([]);
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert!(preview.assignees.is_empty());
    assert_eq!(preview.state, None);
    assert_eq!(preview.priority, None);
    assert_eq!(preview.issue_type, None);
    assert_eq!(preview.due_date_millis, None);
    value["customFields"] = json!([{"name": "Assignee", "value": {"login": "alice"}}]);
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().assignees.len(),
        1
    );
    value["customFields"] = json!([{"name": "Assignee", "value": null}]);
    assert!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().assignees.is_empty()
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
fn resolution_timestamps_are_nullable_safe_date_integers() {
    for millis in [-8_640_000_000_000_000_i64, 0, 1_800_000_000_000, 8_640_000_000_000_000] {
        let mut value = issue();
        value["resolved"] = json!(millis);
        assert_eq!(
            parse_issue_preview(&configured(), "PROJECT_KEY-239", &value)
                .unwrap()
                .resolved_at_millis,
            Some(millis)
        );
    }
    let malformed =
        [json!(false), json!("1800000000000"), json!(0.5), json!(i64::MIN), json!(i64::MAX)];
    assert_eq!(malformed.len(), 5);
    for resolved in malformed {
        let mut value = issue();
        value["resolved"] = resolved;
        assert!(parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).is_err());
    }
    let mut value = issue();
    value.as_object_mut().unwrap().remove("resolved");
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().resolved_at_millis,
        None
    );
}

fn fixture_field(shape: &str) -> Value {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/youtrack/issue-list-shapes.json")).unwrap();
    fixture.get(shape).unwrap().clone()
}

fn preview_with_field(field: Value) -> shared_types::TrackerIssuePreview {
    let mut value = issue();
    value["customFields"] = json!([field]);
    parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap()
}

#[test]
fn issue_list_fixture_accepts_single_enum_field() {
    let preview = preview_with_field(fixture_field("singleEnum"));
    assert_eq!(preview.priority.unwrap().name, "Major");
}

#[test]
fn issue_list_fixture_accepts_single_user_field() {
    let preview = preview_with_field(fixture_field("user"));
    assert_eq!(preview.assignees.len(), 1);
    assert_eq!(preview.assignees[0].login, "alice");
}

#[test]
fn issue_list_fixture_accepts_state_field() {
    let preview = preview_with_field(fixture_field("state"));
    assert_eq!(preview.state.unwrap().name, "Open");
}

#[test]
fn issue_list_fixture_accepts_period_field() {
    let preview = preview_with_field(fixture_field("period"));
    assert_eq!(preview.due_date_millis, None);
    assert_eq!(preview.estimate_minutes, Some(90));
}

#[test]
fn issue_list_fixture_accepts_multi_value_field() {
    let preview = preview_with_field(fixture_field("multiValue"));
    assert_eq!(preview.issue_type, None);
}

#[test]
fn issue_list_fixture_accepts_null_field() {
    let preview = preview_with_field(fixture_field("null"));
    assert_eq!(preview.priority, None);
}

#[test]
fn absent_or_null_optional_issue_list_fields_are_valid() {
    let mut value = issue();
    let object = value.as_object_mut().unwrap();
    object.remove("resolved");
    object.remove("customFields");
    object.insert("tags".into(), Value::Null);
    let preview = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap();
    assert_eq!(preview.resolved_at_millis, None);
    assert!(preview.labels.is_empty());
    assert!(preview.assignees.is_empty());
    value["customFields"] = Value::Null;
    assert!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().assignees.is_empty()
    );
    value["customFields"] = json!([{"name": "Priority"}]);
    assert_eq!(
        parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap().priority,
        None
    );
}

#[test]
fn invalid_issue_field_reports_structural_path() {
    let mut value = issue();
    value["customFields"] = json!([{"name": "State", "value": {
        "name": "secret-payload", "color": {"background": "secret-token"}
    }}]);
    let error = parse_issue_preview(&configured(), "PROJECT_KEY-239", &value).unwrap_err();
    let diagnostic = error.to_string();
    assert!(diagnostic.contains("customFields[0].value.color.background"));
    assert!(!diagnostic.contains("secret-payload"));
    assert!(!diagnostic.contains("secret-token"));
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
fn prefixes_and_connection_identity_have_explicit_bounds() {
    for prefix in ["PROJECT_KEY", "A", "A123456789012345"] {
        assert!(validate_prefix(prefix).is_ok());
    }
    for prefix in ["", "_KEY", "key", "A-B", "A1234567890123456"] {
        assert!(validate_prefix(prefix).is_err());
    }
    for id in ["", "_leading", "space id", &"a".repeat(65)] {
        let mut value = connection("https://tracker.example/");
        value.connection_id = id.into();
        assert!(ValidatedTrackerConnection::new(&value).is_err());
    }
    for label in ["", " padded", "line\nbreak", &"a".repeat(129)] {
        let mut value = connection("https://tracker.example/");
        value.label = label.into();
        assert!(ValidatedTrackerConnection::new(&value).is_err());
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
