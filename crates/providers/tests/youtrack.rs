use providers::contract::auth::{ApiToken, REDACTED};
use providers::youtrack::{
    parse_issue_preview, YOUTRACK_MAX_QUERY_BYTES, YOUTRACK_MAX_SEARCH_RESULTS,
};
use serde_json::{json, Value};
use shared_errors::Error;

const TOKEN: &str = "fixture-youtrack-token-never-live";

fn issue(assignee: Option<&str>) -> Value {
    json!({
        "idReadable": "NGG-238",
        "summary": "Issue tracker client",
        "resolved": false,
        "customFields": [
            {"name": "State", "value": {"name": "Open"}},
            {"name": "Priority", "value": {"name": "Major"}},
            {"name": "Assignee", "value": assignee.map(|login| json!({"login": login}))},
        ],
    })
}

#[test]
fn parses_and_normalizes_an_assigned_issue() {
    let dto = parse_issue_preview(&issue(Some("marc"))).expect("assigned issue parses");
    assert_eq!(dto.id, "NGG-238");
    assert_eq!(dto.summary, "Issue tracker client");
    assert_eq!(dto.state, "Open");
    assert_eq!(dto.priority, "Major");
    assert_eq!(dto.assignee.as_deref(), Some("marc"));
    assert!(!dto.resolved);
    assert_eq!(dto.url, "https://aethercrystal.youtrack.cloud/issue/NGG-238");
}

#[test]
fn parses_an_unassigned_issue_without_error() {
    let dto = parse_issue_preview(&issue(None)).expect("unassigned issue parses");
    assert_eq!(dto.assignee, None);
}

#[test]
fn rejects_malformed_issue_payloads() {
    let mut cases = vec![];

    let mut missing_id = issue(Some("marc"));
    missing_id.as_object_mut().expect("object").remove("idReadable");
    cases.push(missing_id);

    let mut bad_id = issue(Some("marc"));
    bad_id["idReadable"] = json!("../etc/passwd");
    cases.push(bad_id);

    let mut lowercase_project = issue(Some("marc"));
    lowercase_project["idReadable"] = json!("ngg-238");
    cases.push(lowercase_project);

    let mut missing_summary = issue(Some("marc"));
    missing_summary.as_object_mut().expect("object").remove("summary");
    cases.push(missing_summary);

    let mut missing_resolved = issue(Some("marc"));
    missing_resolved.as_object_mut().expect("object").remove("resolved");
    cases.push(missing_resolved);

    let mut missing_state = issue(Some("marc"));
    missing_state["customFields"] = json!([
        {"name": "Priority", "value": {"name": "Major"}},
    ]);
    cases.push(missing_state);

    let mut missing_priority = issue(Some("marc"));
    missing_priority["customFields"] = json!([
        {"name": "State", "value": {"name": "Open"}},
    ]);
    cases.push(missing_priority);

    let mut duplicate_state = issue(Some("marc"));
    duplicate_state["customFields"] = json!([
        {"name": "State", "value": {"name": "Open"}},
        {"name": "State", "value": {"name": "Closed"}},
        {"name": "Priority", "value": {"name": "Major"}},
    ]);
    cases.push(duplicate_state);

    let mut non_array_fields = issue(Some("marc"));
    non_array_fields["customFields"] = json!("not-an-array");
    cases.push(non_array_fields);

    assert!(cases.len() >= 8);
    for case in cases {
        assert!(matches!(parse_issue_preview(&case), Err(Error::Validation { .. })));
    }
}

#[tokio::test]
async fn search_page_size_is_bounded_before_any_request() {
    let token = ApiToken::new(TOKEN).expect("token");
    let client = providers::youtrack::IssueClient::new(token).expect("client");
    let zero = client.search_issues("project: NGG", 0).await;
    assert!(matches!(zero, Err(Error::Validation { .. })));
    let overflow = client.search_issues("project: NGG", YOUTRACK_MAX_SEARCH_RESULTS + 1).await;
    assert!(matches!(overflow, Err(Error::Validation { .. })));
    let oversized_query = "q".repeat(YOUTRACK_MAX_QUERY_BYTES + 1);
    let bad_query = client.search_issues(&oversized_query, 10).await;
    assert!(matches!(bad_query, Err(Error::Validation { .. })));
}

#[test]
fn token_is_never_rendered_or_serialized() {
    let token = ApiToken::new(TOKEN).expect("token");
    assert_eq!(format!("{token:?}"), REDACTED);
    assert_eq!(format!("{token}"), REDACTED);
    assert!(!format!("{token:?}").contains(TOKEN));
    assert!(providers::youtrack::IssueClient::new(token).is_ok());
}
