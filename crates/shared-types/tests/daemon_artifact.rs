use serde_json::{Value, json};
use shared_errors::{DaemonArtifactError, DaemonArtifactProtocolMismatch};
use shared_types::daemon_artifact::{
    DAEMON_ARTIFACT_FILENAME, DAEMON_ARTIFACT_SCHEMA_VERSION, DaemonArtifactTarget,
    MAX_DAEMON_ARTIFACT_BYTES, MAX_DAEMON_ARTIFACT_MANIFEST_BYTES, decode_daemon_artifact_manifest,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const VERSION: &str = "0.1.0-rc.1+build_2";

fn fixture() -> Value {
    json!({
        "schemaVersion": DAEMON_ARTIFACT_SCHEMA_VERSION,
        "product": "gitvane-daemon",
        "binaryVersion": VERSION,
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": "aarch64-unknown-linux-musl",
        "byteLength": 12345,
        "sha256": "0123456789abcdef".repeat(4)
    })
}

fn decode(
    value: &Value,
) -> Result<shared_types::daemon_artifact::DaemonArtifactManifest, DaemonArtifactError> {
    decode_daemon_artifact_manifest(&serde_json::to_vec(value).unwrap(), VERSION)
}

#[test]
fn artifact_manifest_validates_every_target_and_exposes_exact_immutable_contract() {
    let targets = [
        (DaemonArtifactTarget::Aarch64UnknownLinuxMusl, "linux", "aarch64"),
        (DaemonArtifactTarget::X86_64UnknownLinuxMusl, "linux", "x86_64"),
        (DaemonArtifactTarget::Aarch64AppleDarwin, "macos", "aarch64"),
    ];
    let mut validated = 0;
    for (target, os, arch) in targets {
        let mut value = fixture();
        value["target"] = json!(target.as_str());
        let manifest = decode(&value).unwrap();
        assert_eq!(manifest.schema_version(), DAEMON_ARTIFACT_SCHEMA_VERSION);
        assert_eq!(manifest.product(), "gitvane-daemon");
        assert_eq!(manifest.binary_version(), VERSION);
        assert_eq!(manifest.protocol_version(), REMOTE_PROTOCOL_VERSION);
        assert_eq!(manifest.target(), target);
        assert_eq!(manifest.target().os(), os);
        assert_eq!(manifest.target().arch(), arch);
        assert_eq!(DaemonArtifactTarget::parse(target.as_str()).unwrap(), target);
        assert_eq!(manifest.byte_length(), 12345);
        assert_eq!(manifest.sha256(), "0123456789abcdef".repeat(4));
        assert_eq!(serde_json::to_value(manifest).unwrap(), value);
        validated += 1;
    }
    assert!(validated >= 2);
    assert_eq!(DAEMON_ARTIFACT_FILENAME, "gitvane-daemon");
}

#[test]
fn artifact_manifest_rejects_missing_unknown_duplicate_and_mistyped_fields() {
    let value = fixture();
    let object = value.as_object().unwrap();
    assert_eq!(object.len(), 7);
    for field in object.keys() {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(matches!(decode(&missing), Err(DaemonArtifactError::InvalidManifest)), "{field}");
        let mut mistyped = value.clone();
        mistyped[field] = Value::Null;
        assert!(matches!(decode(&mistyped), Err(DaemonArtifactError::InvalidManifest)), "{field}");
        let encoded = serde_json::to_string(&value).unwrap();
        let duplicate = format!("{{\"{field}\":{},{}", value[field], &encoded[1..]);
        assert!(
            matches!(
                decode_daemon_artifact_manifest(duplicate.as_bytes(), VERSION),
                Err(DaemonArtifactError::InvalidManifest)
            ),
            "{field}"
        );
    }
    let unknown = ["resourceName", "path", "url", "entries"];
    let results: Vec<_> = unknown
        .into_iter()
        .map(|field| {
            let mut added = value.clone();
            added[field] = json!("../other");
            decode(&added)
        })
        .collect();
    assert_eq!(results.len(), 4);
    for result in results {
        assert!(matches!(result, Err(DaemonArtifactError::InvalidManifest)));
    }
}

#[test]
fn artifact_manifest_bounds_input_before_decoding_and_refuses_trailing_data() {
    let mut bytes = serde_json::to_vec(&fixture()).unwrap();
    assert!(bytes.len() < MAX_DAEMON_ARTIFACT_MANIFEST_BYTES);
    bytes.resize(MAX_DAEMON_ARTIFACT_MANIFEST_BYTES, b' ');
    assert!(decode_daemon_artifact_manifest(&bytes, VERSION).is_ok());
    bytes.push(b' ');
    assert!(matches!(
        decode_daemon_artifact_manifest(&bytes, VERSION),
        Err(DaemonArtifactError::ManifestTooLarge)
    ));
    let malformed: &[&[u8]] = &[b"", b"null", b"[]", b"{", b"\xff"];
    let results: Vec<_> =
        malformed.iter().map(|input| decode_daemon_artifact_manifest(input, VERSION)).collect();
    assert_eq!(results.len(), 5);
    for result in results {
        assert!(matches!(result, Err(DaemonArtifactError::InvalidManifest)));
    }
    let trailing = format!("{}{{}}", fixture());
    assert!(matches!(
        decode_daemon_artifact_manifest(trailing.as_bytes(), VERSION),
        Err(DaemonArtifactError::InvalidManifest)
    ));
}

#[test]
fn artifact_manifest_requires_expected_version_exact_schema_product_and_protocol() {
    let mut value = fixture();
    value["schemaVersion"] = json!(DAEMON_ARTIFACT_SCHEMA_VERSION + 1);
    assert!(matches!(decode(&value), Err(DaemonArtifactError::UnsupportedSchema)));
    value = fixture();
    value["product"] = json!("other-daemon");
    assert!(matches!(decode(&value), Err(DaemonArtifactError::UnexpectedProduct)));
    for protocol in [0, REMOTE_PROTOCOL_VERSION + 1] {
        value = fixture();
        value["protocolVersion"] = json!(protocol);
        assert!(matches!(
            decode(&value),
            Err(DaemonArtifactError::UnsupportedProtocol(DaemonArtifactProtocolMismatch {
                found,
                expected,
            })) if found == protocol && expected == REMOTE_PROTOCOL_VERSION
        ));
    }
    value = fixture();
    value["binaryVersion"] = json!("0.2.0");
    assert!(matches!(decode(&value), Err(DaemonArtifactError::VersionMismatch)));
    let invalid = ["", "a b", "a\nb", "a\0b", "é", "a/b", "a;b", "a'b", "a$b"];
    let encoded = serde_json::to_vec(&fixture()).unwrap();
    let results: Vec<_> = invalid
        .into_iter()
        .map(str::to_owned)
        .chain(["a".repeat(129)])
        .map(|version| {
            let expected = decode_daemon_artifact_manifest(&encoded, &version);
            let mut value = fixture();
            value["binaryVersion"] = json!(version);
            (expected, decode(&value))
        })
        .collect();
    assert_eq!(results.len(), 10);
    for (expected, observed) in results {
        assert!(matches!(expected, Err(DaemonArtifactError::InvalidExpectedVersion)));
        assert!(matches!(observed, Err(DaemonArtifactError::InvalidManifest)));
    }
    let maximum_version = "a".repeat(128);
    value = fixture();
    value["binaryVersion"] = json!(maximum_version);
    assert!(
        decode_daemon_artifact_manifest(&serde_json::to_vec(&value).unwrap(), &maximum_version)
            .is_ok()
    );
}

#[test]
fn artifact_manifest_rejects_unsupported_targets_and_invalid_lengths_and_digests() {
    let targets = ["x86_64-unknown-linux-gnu", "i686-apple-darwin", "linux", "", "../daemon"];
    let results: Vec<_> = targets
        .into_iter()
        .map(|target| {
            let mut value = fixture();
            value["target"] = json!(target);
            (decode(&value), DaemonArtifactTarget::parse(target))
        })
        .collect();
    let mut rejected = 0;
    for (manifest, target) in results {
        assert!(matches!(manifest, Err(DaemonArtifactError::InvalidManifest)));
        assert!(target.is_err());
        rejected += 1;
    }
    assert!(rejected >= 4);
    for length in [0, MAX_DAEMON_ARTIFACT_BYTES + 1, u64::MAX] {
        let mut value = fixture();
        value["byteLength"] = json!(length);
        assert!(matches!(decode(&value), Err(DaemonArtifactError::InvalidLength)));
    }
    for length in [json!(-1), json!(1.5), json!("12")] {
        let mut value = fixture();
        value["byteLength"] = length;
        assert!(matches!(decode(&value), Err(DaemonArtifactError::InvalidManifest)));
    }
    for length in [1, MAX_DAEMON_ARTIFACT_BYTES] {
        let mut value = fixture();
        value["byteLength"] = json!(length);
        assert_eq!(decode(&value).unwrap().byte_length(), length);
    }
    let digests = [
        "".to_owned(),
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
        "é".repeat(32),
    ];
    let results: Vec<_> = digests
        .into_iter()
        .map(|digest| {
            let mut value = fixture();
            value["sha256"] = json!(digest);
            decode(&value)
        })
        .collect();
    assert_eq!(results.len(), 6);
    for result in results {
        assert!(matches!(result, Err(DaemonArtifactError::InvalidDigest)));
    }
}
