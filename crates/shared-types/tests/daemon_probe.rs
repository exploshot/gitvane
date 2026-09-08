use serde_json::{json, Value};
use shared_types::daemon_probe::{
    DaemonProbeIdentity, DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, MAX_DAEMON_PROBE_BYTES,
};

fn identity() -> DaemonProbeIdentity {
    DaemonProbeIdentity {
        schema_version: DAEMON_PROBE_SCHEMA_VERSION,
        product: DAEMON_PROBE_PRODUCT.to_owned(),
        binary_version: "0.1.0-rc.1+build_2".to_owned(),
        protocol_version: 1,
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
    }
}

#[test]
fn identity_has_exact_wire_shape_and_round_trips() {
    let identity = identity();
    assert!(identity.is_valid());
    let encoded = serde_json::to_vec(&identity).unwrap();
    assert!(encoded.len() < MAX_DAEMON_PROBE_BYTES);
    assert_eq!(
        serde_json::from_slice::<Value>(&encoded).unwrap(),
        json!({
            "schemaVersion": 1,
            "product": "gitvane-daemon",
            "binaryVersion": "0.1.0-rc.1+build_2",
            "protocolVersion": 1,
            "os": "linux",
            "arch": "x86_64"
        })
    );
    assert_eq!(serde_json::from_slice::<DaemonProbeIdentity>(&encoded).unwrap(), identity);
}

#[test]
fn wire_shape_rejects_unknown_missing_duplicate_and_mistyped_fields() {
    let value = serde_json::to_value(identity()).unwrap();
    let fields = value.as_object().unwrap();
    assert_eq!(fields.len(), 6);
    for field in fields.keys() {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<DaemonProbeIdentity>(missing).is_err(), "{field}");
        for invalid in [Value::Null, json!([]), json!({}), json!(true)] {
            let mut mistyped = value.clone();
            mistyped[field] = invalid;
            assert!(serde_json::from_value::<DaemonProbeIdentity>(mistyped).is_err(), "{field}");
        }
    }
    for field in ["schemaVersion", "protocolVersion"] {
        for invalid in [json!("1"), json!(-1), json!(65536), json!(1.5)] {
            let mut mistyped = value.clone();
            mistyped[field] = invalid;
            assert!(serde_json::from_value::<DaemonProbeIdentity>(mistyped).is_err(), "{field}");
        }
    }
    for field in ["product", "binaryVersion", "os", "arch"] {
        let mut mistyped = value.clone();
        mistyped[field] = json!(1);
        assert!(serde_json::from_value::<DaemonProbeIdentity>(mistyped).is_err(), "{field}");
    }
    let mut unknown = value.clone();
    unknown["extra"] = json!(true);
    assert!(serde_json::from_value::<DaemonProbeIdentity>(unknown).is_err());
    let encoded = serde_json::to_string(&value).unwrap();
    let duplicate = encoded.replacen('{', "{\"schemaVersion\":1,", 1);
    assert!(serde_json::from_str::<DaemonProbeIdentity>(&duplicate).is_err());
}

#[test]
fn semantic_validation_rejects_wrong_product_schema_and_zero_protocol() {
    let mut value = identity();
    value.product = "another-daemon".to_owned();
    assert!(!value.is_valid());
    value = identity();
    value.schema_version += 1;
    assert!(!value.is_valid());
    value = identity();
    value.protocol_version = 0;
    assert!(!value.is_valid());
}

#[test]
fn semantic_validation_bounds_all_fields_and_rejects_unsafe_characters() {
    let invalid = ["", "a b", "a\tb", "a\nb", "a\rb", "a\0b", "é", "a/b", "a;b", "a'b", "a$b"];
    assert_eq!(invalid.len(), 11);
    for field in ["binaryVersion", "os", "arch"] {
        for text in invalid.into_iter().map(str::to_owned).chain(["a".repeat(129)]) {
            let mut value = serde_json::to_value(identity()).unwrap();
            value[field] = json!(text);
            let decoded: DaemonProbeIdentity = serde_json::from_value(value).unwrap();
            assert!(!decoded.is_valid(), "{field}: {text:?}");
        }
        let mut value = serde_json::to_value(identity()).unwrap();
        value[field] = json!("a".repeat(128));
        let decoded: DaemonProbeIdentity = serde_json::from_value(value).unwrap();
        assert!(decoded.is_valid(), "{field}");
    }
}

#[test]
fn structural_validation_leaves_target_and_protocol_compatibility_to_the_caller() {
    let mut identity = identity();
    identity.os = "future-os.2".to_owned();
    identity.arch = "future_arch-2".to_owned();
    identity.protocol_version = u16::MAX;
    assert!(identity.is_valid());
    identity.os = "linux+extra".to_owned();
    assert!(!identity.is_valid());
    identity.os = "linux".to_owned();
    identity.arch = "aarch64+extra".to_owned();
    assert!(!identity.is_valid());
}
