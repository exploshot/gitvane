use providers::contract::auth::{ApiToken, REDACTED};
use providers::feedback::FEEDBACK_ORIGIN;
use providers::youtrack::parse_issue_preview;
use serde_json::{Value, json};
use shared_errors::Error;

const TOKEN: &str = "fixture-youtrack-token-never-live";

fn issue(assignee: Option<&str>) -> Value {
    json!({
        "idReadable": "PROJ-238",
        "summary": "Issue tracker client",
        "resolved": null,
        "customFields": [
            {"name": "State", "value": {"name": "Open"}},
            {"name": "Priority", "value": {"name": "Major"}},
            {"name": "Assignee", "value": assignee.map(|login| json!({"login": login}))},
        ],
    })
}

#[test]
fn parses_and_normalizes_an_assigned_issue() {
    let dto = parse_issue_preview(&issue(Some("ada"))).expect("assigned issue parses");
    assert_eq!(dto.id, "PROJ-238");
    assert_eq!(dto.summary, "Issue tracker client");
    assert_eq!(dto.state, "Open");
    assert_eq!(dto.priority, "Major");
    assert_eq!(dto.assignee.as_deref(), Some("ada"));
    assert!(!dto.resolved);
    assert_eq!(dto.url, format!("{FEEDBACK_ORIGIN}/issue/PROJ-238"));
}

#[test]
fn rejects_malformed_issue_payloads() {
    let mut cases = vec![];

    let mut missing_id = issue(Some("ada"));
    missing_id.as_object_mut().expect("object").remove("idReadable");
    cases.push(missing_id);

    let mut bad_id = issue(Some("ada"));
    bad_id["idReadable"] = json!("../etc/passwd");
    cases.push(bad_id);

    let mut lowercase_project = issue(Some("ada"));
    lowercase_project["idReadable"] = json!("proj-238");
    cases.push(lowercase_project);

    let mut missing_summary = issue(Some("ada"));
    missing_summary.as_object_mut().expect("object").remove("summary");
    cases.push(missing_summary);

    let mut missing_resolved = issue(Some("ada"));
    missing_resolved.as_object_mut().expect("object").remove("resolved");
    cases.push(missing_resolved);

    let mut missing_state = issue(Some("ada"));
    missing_state["customFields"] = json!([
        {"name": "Priority", "value": {"name": "Major"}},
    ]);
    cases.push(missing_state);

    let mut missing_priority = issue(Some("ada"));
    missing_priority["customFields"] = json!([
        {"name": "State", "value": {"name": "Open"}},
    ]);
    cases.push(missing_priority);

    let mut duplicate_state = issue(Some("ada"));
    duplicate_state["customFields"] = json!([
        {"name": "State", "value": {"name": "Open"}},
        {"name": "State", "value": {"name": "Closed"}},
        {"name": "Priority", "value": {"name": "Major"}},
    ]);
    cases.push(duplicate_state);

    let mut non_array_fields = issue(Some("ada"));
    non_array_fields["customFields"] = json!("not-an-array");
    cases.push(non_array_fields);

    assert!(cases.len() >= 8);
    for case in cases {
        assert!(matches!(parse_issue_preview(&case), Err(Error::Validation { .. })));
    }
}

#[test]
fn token_is_never_rendered_or_serialized() {
    let token = ApiToken::new(TOKEN).expect("token");
    assert_eq!(format!("{token:?}"), REDACTED);
    assert_eq!(format!("{token}"), REDACTED);
    assert!(!format!("{token:?}").contains(TOKEN));
    assert!(providers::youtrack::IssueClient::new(token).is_ok());
}
