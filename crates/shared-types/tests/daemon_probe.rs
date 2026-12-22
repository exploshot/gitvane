use serde_json::{Value, json};
use shared_types::daemon_probe::{
    DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, DaemonProbeIdentity, MAX_DAEMON_PROBE_BYTES,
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
