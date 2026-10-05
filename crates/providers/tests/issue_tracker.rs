use providers::issue_sources;
use providers::issue_tracker::{
    TrackerIssueQuery, ValidatedTrackerConnection, parse_issue_preview, validate_prefix,
};
use serde_json::{Value, json};
use shared_types::TrackerConnection;

fn connection(base: &str) -> TrackerConnection {
    TrackerConnection {
        connection_id: "tracker-1".into(),
        base_url: base.into(),
        label: "Work".into(),
    }
}

fn configured() -> ValidatedTrackerConnection {
    ValidatedTrackerConnection::new(&connection("https://tracker.example/youtrack/")).unwrap()
}

fn issue() -> Value {
    json!({
        "idReadable": "PROJECT_KEY-239",
        "summary": "Render <script> as text",
        "resolved": null,
        "project": {"shortName": "PROJECT_KEY", "name": "Project", "iconUrl": "https://evil.example/icon.svg"},
        "tags": [{"name": "triage"}],
        "customFields": [
            {"name": "State", "$type": "StateIssueCustomField", "value": {"name": "Open", "color": {"background": "#aAbBcC"}}},
            {"name": "Priority", "value": null},
            {"name": "Type", "value": {"name": "Bug", "color": null}},
            {"name": "Assignee", "$type": "MultiUserIssueCustomField", "value": [
                {"login": "alice", "fullName": "Alice", "avatarUrl": "https://evil.example/avatar.svg"},
                {"login": "bob", "fullName": null}
            ]},
            {"name": "Due Date", "$type": "DateIssueCustomField", "value": 1_800_000_000_000_i64},
            {"name": "Estimate", "value": 5}
        ]
    })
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
        issue_sources::youtrack(&connection("https://tracker.example/youtrack/"), &preview)
            .unwrap();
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
