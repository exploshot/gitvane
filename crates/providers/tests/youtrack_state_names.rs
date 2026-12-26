use providers::issue_tracker::{creation_body, parse_state_options, required_field_prompt};
use serde_json::{Value, json};
use shared_types::NewTrackerIssue;

#[test]
fn a_new_issue_carries_its_list_and_text_fields() {
    let body = creation_body(&NewTrackerIssue {
        project_key: "PROJ".to_owned(),
        summary: "Summary".to_owned(),
        description: None,
        priority: None,
        assignee: None,
        issue_type: None,
        list_fields: vec![("Subsystem".to_owned(), "Core".to_owned())],
        text_fields: vec![("Steps".to_owned(), "open it".to_owned())],
    })
    .expect("body");
    let sent: Vec<(&str, &Value)> = body["customFields"]
        .as_array()
        .expect("fields")
        .iter()
        .filter_map(|field| Some((field["name"].as_str()?, &field["value"])))
        .collect();
    assert_eq!(
        sent,
        [("Subsystem", &json!({ "name": "Core" })), ("Steps", &json!({ "text": "open it" }))]
    );
}

fn issue(values: Value) -> Value {
    json!({ "customFields": [
        { "name": "Priority", "$type": "SingleEnumIssueCustomField" },
        { "name": "State", "$type": "StateIssueCustomField",
          "projectCustomField": { "bundle": { "values": values } } }
    ] })
}

fn names(value: &Value) -> Vec<(String, String, bool)> {
    let options = parse_state_options(value).expect("states");
    options.into_iter().map(|(option, event)| (option.id, option.name, event)).collect()
}

fn owned(id: &str, name: &str, event: bool) -> (String, String, bool) {
    (id.to_owned(), name.to_owned(), event)
}

#[test]
fn states_come_from_the_field_of_the_issue_itself() {
    let found = names(&issue(json!([{ "name": "Open" }, { "name": "Done" }])));
    assert_eq!(found, [owned("Open", "Open", false), owned("Done", "Done", false)]);
}

#[test]
fn a_state_machine_offers_its_events() {
    let value = json!({ "customFields": [
        { "name": "State", "$type": "StateMachineIssueCustomField",
          "value": { "name": "Open" },
          "possibleEvents": [{ "id": "start", "presentation": "Start work" }] }
    ] });
    assert_eq!(names(&value), [owned("start@Open", "Start work", true)]);
}

#[test]
fn states_reject_an_over_cap_bundle() {
    let values: Vec<Value> = (0..129).map(|n| json!({ "name": format!("S{n}") })).collect();
    assert!(parse_state_options(&issue(Value::Array(values))).is_err());
}

#[test]
fn a_refused_creation_asks_for_the_field_with_its_option_and_values() {
    let refused = json!({ "error": "Field required", "error_field": "Subsystem" });
    let sample = json!([{ "customFields": [{
        "name": "Subsystem",
        "$type": "SingleEnumIssueCustomField",
        "projectCustomField": { "bundle": { "values": [{ "name": "App" }, { "name": "CLI" }] } },
    }] }]);
    assert_eq!(
        required_field_prompt(&refused, Ok(&sample)).unwrap(),
        "YouTrack requires the field 'Subsystem' for this issue; add --field 'Subsystem=VALUE' \
         with one of: App, CLI"
    );
    let other = json!({ "error": "bad_request", "error_field": "Subsystem" });
    assert_eq!(required_field_prompt(&other, Ok(&sample)), None);
}
