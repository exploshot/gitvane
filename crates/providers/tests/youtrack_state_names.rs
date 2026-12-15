use providers::issue_tracker::parse_state_names;
use serde_json::{Value, json};

fn project_fields(values: Value) -> Value {
    json!([
        { "field": { "name": "Priority" }, "bundle": { "values": [{ "name": "Major" }] } },
        { "field": { "name": "State" }, "bundle": { "values": values } }
    ])
}

#[test]
fn state_names_read_the_state_bundle() {
    let names = parse_state_names(&project_fields(json!([{ "name": "Open" }, { "name": "Done" }])))
        .expect("valid bundle");
    assert!(names.len() >= 2);
    assert_eq!(names, ["Open", "Done"]);
}

#[test]
fn state_names_reject_a_project_without_a_state_field() {
    let fields = json!([{ "field": { "name": "Priority" }, "bundle": { "values": [] } }]);
    assert!(parse_state_names(&fields).is_err());
}

#[test]
fn state_names_reject_an_over_cap_bundle() {
    let values: Vec<Value> = (0..129).map(|n| json!({ "name": format!("S{n}") })).collect();
    assert!(parse_state_names(&project_fields(Value::Array(values))).is_err());
}

#[test]
fn state_names_reject_control_characters() {
    assert!(parse_state_names(&project_fields(json!([{ "name": "Open\nDone" }]))).is_err());
}
