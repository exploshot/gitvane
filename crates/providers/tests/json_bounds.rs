#[path = "../src/json_bounds.rs"]
mod json_bounds;

use json_bounds::{Budgets, Violation, check_depth, check_value};

const TEST_BUDGETS: Budgets = Budgets { depth: 2, nodes: 8, collection: 2, string: 3 };

#[test]
fn accepts_escaped_quotes_without_counting_string_delimiters() {
    let bytes = br#"{"a":"quote: \" and delimiters {[]}"}"#;
    let value: serde_json::Value = serde_json::from_slice(bytes).expect("valid JSON");
    let budgets = Budgets { string: 64, ..TEST_BUDGETS };
    assert_eq!(check_depth(bytes, budgets.depth), Ok(()));
    assert_eq!(check_value(&value, budgets), Ok(()));
}

#[test]
fn reports_depth_limit() {
    let bytes = b"[[[]]]";
    assert_eq!(check_depth(bytes, TEST_BUDGETS.depth), Err(Violation::Depth));
}

#[test]
fn reports_malformed_nesting() {
    let bytes = b"]";
    assert_eq!(check_depth(bytes, TEST_BUDGETS.depth), Err(Violation::Nesting));
}

#[test]
fn reports_node_limit() {
    let bytes = b"[1,2]";
    let value: serde_json::Value = serde_json::from_slice(bytes).expect("valid JSON");
    let budgets = Budgets { nodes: 2, ..TEST_BUDGETS };
    assert_eq!(check_value(&value, budgets), Err(Violation::Nodes));
}

#[test]
fn reports_collection_limit() {
    let bytes = b"[1,2,3]";
    let value: serde_json::Value = serde_json::from_slice(bytes).expect("valid JSON");
    assert_eq!(check_value(&value, TEST_BUDGETS), Err(Violation::Collection));
}

#[test]
fn reports_key_limit() {
    let bytes = br#"{"long":1}"#;
    let value: serde_json::Value = serde_json::from_slice(bytes).expect("valid JSON");
    assert_eq!(check_value(&value, TEST_BUDGETS), Err(Violation::Key));
}

#[test]
fn reports_string_limit() {
    let bytes = br#"{"a":"long"}"#;
    let value: serde_json::Value = serde_json::from_slice(bytes).expect("valid JSON");
    assert_eq!(check_value(&value, TEST_BUDGETS), Err(Violation::String));
}
