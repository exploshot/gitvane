use serde_json::{Value, json};
use shared_errors::AgentLeaseAdvisoryError as Error;
use shared_types::agent_lease::{
    AgentLeaseAdvisoryStatus as Status, MAX_AGENT_LEASE_LABEL_BYTES, MAX_AGENT_LEASE_PATH_BYTES,
    decode_agent_lease_advisory as decode, encode_agent_lease_advisory as encode,
};
fn fixture() -> Value {
    json!({"schema_version":1,"worktree_path":"/srv/repository/worktrees/topic","owner":"worker-one","task_id":"run-284","lease_id":"0123456789abcdef0123456789abcdef","expires_at":"1788912000123","status":"active"})
}
fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}
#[test]
fn populated_statuses_roundtrip_and_preserve_exact_diagnostic_fields() {
    let statuses = [
        ("active", Status::Active),
        ("expired", Status::Expired),
        ("broken", Status::Broken),
        ("owner_closed", Status::OwnerClosed),
        ("draining", Status::Draining),
    ];
    let mut observed = Vec::new();
    for (wire, status) in statuses {
        let mut value = fixture();
        value["status"] = json!(wire);
        let advisory = decode(&bytes(&value)).unwrap();
        assert_eq!(advisory.schema_version(), 1);
        assert_eq!(advisory.worktree_path(), "/srv/repository/worktrees/topic");
        assert_eq!(advisory.owner(), "worker-one");
        assert_eq!(advisory.task_id(), "run-284");
        assert_eq!(advisory.lease_id(), "0123456789abcdef0123456789abcdef");
        assert_eq!(advisory.expires_at_unix_ms(), 1_788_912_000_123);
        assert_eq!(advisory.status(), status);
        let encoded = encode(&advisory).unwrap();
        assert_eq!(decode(&encoded).unwrap(), advisory);
        let emitted: Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(emitted.as_object().unwrap().len(), 7);
        assert_eq!(emitted, value);
        observed.push(advisory.status());
    }
    assert_eq!(observed.len(), 5);
}
#[test]
fn unsupported_schema_and_unknown_status_are_typed_refusals() {
    let mut value = fixture();
    value["schema_version"] = json!(2);
    assert!(matches!(decode(&bytes(&value)), Err(Error::UnsupportedSchema)));
    value = fixture();
    value["status"] = json!("released");
    assert!(matches!(decode(&bytes(&value)), Err(Error::Decode { .. })));
}
#[test]
fn canonical_id_path_and_label_bounds_are_enforced() {
    let cases = [
        ("lease_id", json!("A".repeat(32))),
        ("lease_id", json!("a".repeat(31))),
        ("lease_id", json!("a".repeat(33))),
        ("lease_id", json!("g".repeat(32))),
        ("worktree_path", json!("relative")),
        ("worktree_path", json!("/a/../b")),
        ("worktree_path", json!("/a/./b")),
        ("worktree_path", json!("/a//b")),
        ("worktree_path", json!("/a/")),
        ("worktree_path", json!("/a\n")),
        ("worktree_path", json!(format!("/{}", "a".repeat(MAX_AGENT_LEASE_PATH_BYTES)))),
        ("owner", json!("  ")),
        ("owner", json!("a\u{0000}")),
        ("owner", json!("a".repeat(MAX_AGENT_LEASE_LABEL_BYTES + 1))),
        ("task_id", json!("")),
        ("task_id", json!("a\t")),
        ("task_id", json!("a".repeat(MAX_AGENT_LEASE_LABEL_BYTES + 1))),
    ];
    let mut checked = 0;
    for (field, replacement) in cases {
        let mut value = fixture();
        value[field] = replacement;
        assert!(
            matches!(decode(&bytes(&value)),Err(Error::InvalidField{field:actual}) if actual==field)
        );
        checked += 1;
    }
    assert_eq!(checked, 17);
    let mut valid = fixture();
    valid["worktree_path"] = json!(format!("/{}", "a".repeat(MAX_AGENT_LEASE_PATH_BYTES - 1)));
    valid["owner"] = json!("o".repeat(MAX_AGENT_LEASE_LABEL_BYTES));
    valid["task_id"] = json!("t".repeat(MAX_AGENT_LEASE_LABEL_BYTES));
    let decoded = decode(&bytes(&valid)).unwrap();
    assert_eq!(decoded.worktree_path().len(), MAX_AGENT_LEASE_PATH_BYTES);
    assert_eq!(decoded.owner().len(), MAX_AGENT_LEASE_LABEL_BYTES);
    assert_eq!(decoded.task_id().len(), MAX_AGENT_LEASE_LABEL_BYTES);
}
