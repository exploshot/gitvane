use serde_json::{json, Value};
use shared_errors::AgentLeaseAdvisoryError as Error;
use shared_types::agent_lease::{
    decode_agent_lease_advisory as decode, encode_agent_lease_advisory as encode,
    AgentLeaseAdvisory, AgentLeaseAdvisoryStatus as Status, MAX_AGENT_LEASE_ADVISORY_BYTES,
    MAX_AGENT_LEASE_LABEL_BYTES, MAX_AGENT_LEASE_PATH_BYTES,
};
fn fixture() -> Value {
    json!({"schema_version":1,"worktree_path":"/srv/repository/worktrees/topic","owner":"AgentQ","task_id":"run-284","lease_id":"0123456789abcdef0123456789abcdef","expires_at":"1788912000123","status":"active"})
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
        assert_eq!(advisory.owner(), "AgentQ");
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
fn all_actual_fields_are_required_and_duplicate_fields_are_refused() {
    let value = fixture();
    let fields = value.as_object().unwrap();
    assert_eq!(fields.len(), 7);
    let mut checked = 0;
    for (key, item) in fields {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(matches!(decode(&bytes(&missing)), Err(Error::Decode { .. })));
        let duplicate = format!(
            "{{{}:{},{}",
            serde_json::to_string(key).unwrap(),
            item,
            serde_json::to_string(&value).unwrap().strip_prefix('{').unwrap()
        );
        assert!(matches!(decode(duplicate.as_bytes()), Err(Error::Decode { .. })));
        checked += 1;
    }
    assert_eq!(checked, 7);
    let mut unknown = value;
    unknown["authority"] = json!(true);
    assert!(matches!(decode(&bytes(&unknown)), Err(Error::Decode { .. })));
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
#[test]
fn unix_milliseconds_are_exact_strings_and_past_values_are_not_authority_refusals() {
    let values = [0, 1, 9_007_199_254_740_993, u64::MAX];
    let mut checked = 0;
    for expiry in values {
        let mut value = fixture();
        value["expires_at"] = json!(expiry.to_string());
        let advisory = decode(&bytes(&value)).unwrap();
        assert_eq!(advisory.expires_at_unix_ms(), expiry);
        assert_eq!(
            serde_json::from_slice::<Value>(&encode(&advisory).unwrap()).unwrap()["expires_at"],
            expiry.to_string()
        );
        checked += 1;
    }
    assert_eq!(checked, 4);
    let invalid = ["", "00", "+1", "-1", "1.0", "1e3", " 1", "18446744073709551616"];
    let mut refused = 0;
    for expiry in invalid {
        let mut value = fixture();
        value["expires_at"] = json!(expiry);
        assert!(matches!(decode(&bytes(&value)), Err(Error::InvalidField { field: "expires_at" })));
        refused += 1;
    }
    assert_eq!(refused, 8);
    let mut numeric = fixture();
    numeric["expires_at"] = json!(123);
    assert!(matches!(decode(&bytes(&numeric)), Err(Error::Decode { .. })));
}
#[test]
fn raw_and_encoded_budgets_are_enforced_without_truncation() {
    let mut padded = bytes(&fixture());
    assert!(!padded.is_empty());
    assert!(padded.len() < MAX_AGENT_LEASE_ADVISORY_BYTES);
    padded.resize(MAX_AGENT_LEASE_ADVISORY_BYTES, b' ');
    assert!(decode(&padded).is_ok());
    padded.push(b' ');
    assert!(matches!(decode(&padded), Err(Error::InputTooLarge)));
    let long_escaped = format!("/{}", "\\".repeat(MAX_AGENT_LEASE_PATH_BYTES - 1));
    assert!(matches!(
        AgentLeaseAdvisory::new(
            long_escaped,
            "AgentQ".into(),
            "run-284".into(),
            "a".repeat(32),
            1,
            Status::Active
        ),
        Err(Error::InputTooLarge)
    ));
}
#[test]
fn codec_errors_retain_the_actual_source_without_echoing_input_in_display() {
    let sentinel = b"{\"owner\":\"private-source-sentinel";
    let error = decode(sentinel).unwrap_err();
    assert!(!error.to_string().contains("private-source-sentinel"));
    match error {
        Error::Decode { source } => {
            let original = source.get_ref().unwrap().downcast_ref::<serde_json::Error>().unwrap();
            assert!(original.is_eof());
            assert!(original.column() > 0);
        }
        other => panic!("unexpected error {other:?}"),
    }
}
#[test]
fn constructor_matches_decoder_and_keeps_labels_and_unicode_paths_lossless() {
    let advisory = AgentLeaseAdvisory::new(
        "/srv/répertoire/topic".into(),
        " Agent Q ".into(),
        "run-284".into(),
        "a".repeat(32),
        0,
        Status::Broken,
    )
    .unwrap();
    assert_eq!(decode(&encode(&advisory).unwrap()).unwrap(), advisory);
    assert_eq!(advisory.owner(), " Agent Q ");
    assert_eq!(advisory.worktree_path(), "/srv/répertoire/topic");
    assert!(matches!(
        AgentLeaseAdvisory::new(
            "relative".into(),
            "AgentQ".into(),
            "run".into(),
            "a".repeat(32),
            0,
            Status::Active
        ),
        Err(Error::InvalidField { field: "worktree_path" })
    ));
}
