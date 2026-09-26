use serde_json::{json, Value};
use shared_errors::{DaemonArtifactError, DaemonBootstrapError};
use shared_types::daemon_bootstrap::{
    decode_bootstrap_frame, decode_bootstrap_receipt, decode_bootstrap_request,
    encode_bootstrap_frame, encode_bootstrap_receipt, BootstrapInstallDisposition, BootstrapToken,
    DaemonBootstrapReceipt, MAX_BOOTSTRAP_FRAME_BYTES, MAX_BOOTSTRAP_RECEIPT_BYTES,
    MAX_BOOTSTRAP_REQUEST_BYTES,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const VERSION: &str = "0.1.0";
const EXPECTED_WATCH_CAPACITY: usize = 16;

#[test]
fn bootstrap_cleanup_failure_preserves_the_primary_and_cleanup_causes() {
    let error = DaemonBootstrapError::CleanupFailed {
        primary: Box::new(DaemonBootstrapError::ExecutableMismatch),
        cleanup: Box::new(DaemonBootstrapError::UnsafeResource),
    };
    match error {
        DaemonBootstrapError::CleanupFailed { primary, cleanup } => {
            assert!(matches!(*primary, DaemonBootstrapError::ExecutableMismatch));
            assert!(matches!(*cleanup, DaemonBootstrapError::UnsafeResource));
        }
        other => panic!("unexpected bootstrap error: {other}"),
    }
}

fn fixture() -> Value {
    let artifact = json!({
        "schemaVersion": 1, "product": "gitvane-daemon", "binaryVersion": VERSION,
        "protocolVersion": REMOTE_PROTOCOL_VERSION, "target": "aarch64-unknown-linux-musl",
        "byteLength": 1024, "sha256": "a".repeat(64)
    });
    json!({
        "schemaVersion": 1, "managedHome": "/home/fixture", "runtimeBase": "/run/user/1000",
        "sessionId": "b".repeat(32), "artifactManifestJson": artifact.to_string(),
        "repositories": [{"label": "Fixture repository", "path": "/work/repository"}]
    })
}

fn request(
    value: &Value,
) -> Result<shared_types::daemon_bootstrap::DaemonBootstrapRequest, DaemonBootstrapError> {
    decode_bootstrap_request(&serde_json::to_vec(value).unwrap(), VERSION)
}

#[test]
fn bootstrap_frame_separates_raw_secret_from_public_request_config_and_prepared_receipt() {
    let request = request(&fixture()).unwrap();
    let secret = BootstrapToken::from_bytes([71; 32]);
    let frame = encode_bootstrap_frame(&request, &secret).unwrap();
    assert!(frame.as_bytes().len() <= MAX_BOOTSTRAP_FRAME_BYTES);
    let (decoded, token) = decode_bootstrap_frame(frame.as_bytes(), VERSION).unwrap().into_parts();
    assert_eq!(token.as_bytes(), &[71; 32]);
    assert_eq!(decoded.repositories().len(), 1);
    assert_eq!(decoded.repositories()[0].label().as_str(), "Fixture repository");
    assert_eq!(decoded.repositories()[0].path(), "/work/repository");
    let config: Value = serde_json::from_slice(decoded.runtime_config_json()).unwrap();
    assert_eq!(
        config,
        json!({"version": 1, "repositories": [{"label": "Fixture repository", "path": "/work/repository"}]})
    );
    let outcomes: Vec<_> =
        [BootstrapInstallDisposition::Installed, BootstrapInstallDisposition::Reused]
            .into_iter()
            .map(|install| {
                let receipt = DaemonBootstrapReceipt::prepared(&decoded, install);
                let encoded = encode_bootstrap_receipt(&receipt).unwrap();
                let wire: Value = serde_json::from_slice(&encoded).unwrap();
                assert_eq!(wire["state"], "prepared");
                assert_eq!(wire.as_object().unwrap().len(), 8);
                assert!(wire.get("token").is_none());
                let restored = decode_bootstrap_receipt(&encoded, &decoded).unwrap();
                assert_eq!(restored.install(), install);
                assert_eq!(restored.socket_path(), decoded.socket_path());
                assert_eq!(restored.executable_path(), decoded.executable_path());
                assert_eq!(restored.runtime_directory(), decoded.runtime_directory());
                restored
            })
            .collect();
    assert_eq!(outcomes.len(), 2);
}

#[test]
fn bootstrap_request_refuses_unknown_missing_duplicate_and_embedded_duplicate_artifact_fields() {
    let wire = fixture();
    let fields = wire.as_object().unwrap();
    assert_eq!(fields.len(), 6);
    let results: Vec<_> = fields
        .keys()
        .map(|field| {
            let mut missing = wire.clone();
            missing.as_object_mut().unwrap().remove(field);
            let encoded = wire.to_string();
            let duplicate = format!("{{\"{field}\":{},{}", wire[field], &encoded[1..]);
            (request(&missing), decode_bootstrap_request(duplicate.as_bytes(), VERSION))
        })
        .collect();
    assert_eq!(results.len(), 6);
    for (missing, duplicate) in results {
        assert!(missing.is_err());
        assert!(duplicate.is_err());
    }
    let results: Vec<_> = ["token", "executablePath", "command", "sourcePath"]
        .into_iter()
        .map(|field| {
            let mut value = fixture();
            value[field] = json!("refused");
            request(&value)
        })
        .collect();
    assert_eq!(results.len(), 4);
    for result in results {
        assert!(result.is_err());
    }
    let mut value = fixture();
    let artifact = value["artifactManifestJson"].as_str().unwrap();
    value["artifactManifestJson"] = json!(format!("{{\"byteLength\":1024,{}", &artifact[1..]));
    assert!(matches!(request(&value), Err(DaemonBootstrapError::Artifact(_))));
}

#[test]
fn bootstrap_request_refuses_unsafe_paths_long_sockets_duplicate_repositories_and_invalid_labels() {
    let results: Vec<_> = [
        "/",
        "relative",
        "/tmp/../other",
        "/tmp/./other",
        "/tmp//other",
        "/tmp/",
        "/tmp/a b",
        "/tmp/é",
    ]
    .into_iter()
    .map(|path| {
        let mut value = fixture();
        value["managedHome"] = json!(path);
        request(&value)
    })
    .collect();
    assert_eq!(results.len(), 8);
    for result in results {
        assert!(matches!(result, Err(DaemonBootstrapError::InvalidPath)));
    }
    let mut value = fixture();
    value["runtimeBase"] = json!(format!("/{}", "a".repeat(100)));
    assert!(matches!(request(&value), Err(DaemonBootstrapError::SocketPathTooLong)));
    let results: Vec<_> = [
        json!([]),
        json!([{"label":"x","path":"/repo"},{"label":"y","path":"/repo"}]),
        json!([{"label":"x","path":"relative"}]),
        json!([{"label":"bad\nlabel","path":"/repo"}]),
    ]
    .into_iter()
    .map(|repositories| {
        let mut value = fixture();
        value["repositories"] = repositories;
        request(&value)
    })
    .collect();
    assert_eq!(results.len(), 4);
    for result in results {
        assert!(result.is_err());
    }
    let mut value = fixture();
    value["repositories"] =
        json!((0..65).map(|i| json!({"label":"x","path":format!("/repo{i}")})).collect::<Vec<_>>());
    assert!(matches!(request(&value), Err(DaemonBootstrapError::InvalidRepositories)));
    let results: Vec<_> = ["", "A", "../session", "b"]
        .into_iter()
        .map(|id| {
            let mut value = fixture();
            value["sessionId"] = json!(id);
            request(&value)
        })
        .collect();
    assert_eq!(results.len(), 4);
    for result in results {
        assert!(matches!(result, Err(DaemonBootstrapError::InvalidPath)));
    }
}

#[test]
fn bootstrap_frame_refuses_short_secret_extra_bytes_and_unbounded_lengths() {
    let request = request(&fixture()).unwrap();
    let frame = encode_bootstrap_frame(&request, &BootstrapToken::from_bytes([17; 32])).unwrap();
    let results: Vec<_> = [0, 1, 2, 3, frame.as_bytes().len() - 1]
        .into_iter()
        .map(|len| decode_bootstrap_frame(&frame.as_bytes()[..len], VERSION))
        .collect();
    assert_eq!(results.len(), 5);
    for result in results {
        assert!(matches!(result, Err(DaemonBootstrapError::InvalidFrame)));
    }
    let mut extra = frame.as_bytes().to_vec();
    extra.push(0);
    assert!(matches!(
        decode_bootstrap_frame(&extra, VERSION),
        Err(DaemonBootstrapError::InvalidFrame)
    ));
    assert!(matches!(
        decode_bootstrap_frame(&u32::MAX.to_be_bytes(), VERSION),
        Err(DaemonBootstrapError::InputTooLarge)
    ));
    assert!(matches!(
        decode_bootstrap_request(&vec![b' '; MAX_BOOTSTRAP_REQUEST_BYTES + 1], VERSION),
        Err(DaemonBootstrapError::InputTooLarge)
    ));
    assert!(matches!(
        decode_bootstrap_frame(&vec![0; MAX_BOOTSTRAP_FRAME_BYTES + 1], VERSION),
        Err(DaemonBootstrapError::InputTooLarge)
    ));
}

#[test]
fn bootstrap_socket_boundary_and_schema_are_explicit() {
    let mut value = fixture();
    value["runtimeBase"] = json!(format!("/{}", "a".repeat(53)));
    let valid = request(&value).unwrap();
    assert_eq!(valid.socket_path().len(), 103);
    value["runtimeBase"] = json!(format!("/{}", "a".repeat(54)));
    assert!(matches!(request(&value), Err(DaemonBootstrapError::SocketPathTooLong)));
    value = fixture();
    value["schemaVersion"] = json!(2);
    assert!(matches!(request(&value), Err(DaemonBootstrapError::UnsupportedSchema)));
    value = fixture();
    let capacity = EXPECTED_WATCH_CAPACITY;
    value["repositories"] = json!((0..capacity)
        .map(|i| json!({"label":"x","path":format!("/repo{i}")}))
        .collect::<Vec<_>>());
    assert_eq!(request(&value).unwrap().repositories().len(), capacity);
    value["repositories"] = json!((0..=capacity)
        .map(|i| json!({"label":"x","path":format!("/repo{i}")}))
        .collect::<Vec<_>>());
    assert!(matches!(request(&value), Err(DaemonBootstrapError::InvalidRepositories)));
}

#[test]
fn bootstrap_receipt_is_bound_to_original_request_and_cannot_report_launch_or_secrets() {
    let request = request(&fixture()).unwrap();
    let receipt =
        DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed);
    let value = serde_json::to_value(receipt).unwrap();
    let fields = [
        "state",
        "sessionId",
        "artifactSha256",
        "executablePath",
        "runtimeDirectory",
        "socketPath",
    ];
    let results: Vec<_> = fields
        .into_iter()
        .map(|field| {
            let mut altered = value.clone();
            altered[field] = json!("running");
            decode_bootstrap_receipt(&serde_json::to_vec(&altered).unwrap(), &request)
        })
        .collect();
    assert_eq!(results.len(), 6);
    for result in results {
        assert!(result.is_err());
    }
    let mut altered = value.clone();
    altered["token"] = json!("secret");
    assert!(decode_bootstrap_receipt(&serde_json::to_vec(&altered).unwrap(), &request).is_err());
    assert!(matches!(
        decode_bootstrap_receipt(&vec![0; MAX_BOOTSTRAP_RECEIPT_BYTES + 1], &request),
        Err(DaemonBootstrapError::InputTooLarge)
    ));
}

#[test]
fn bootstrap_frame_refuses_every_incomplete_raw_token_length() {
    let validated = request(&fixture()).unwrap();
    let secret = BootstrapToken::from_bytes([93; 32]);
    let frame = encode_bootstrap_frame(&validated, &secret).unwrap();
    let (decoded, token) = decode_bootstrap_frame(frame.as_bytes(), VERSION).unwrap().into_parts();
    assert_eq!(decoded.repositories().len(), 1);
    assert_eq!(token.as_bytes(), secret.as_bytes());
    assert_eq!(token.as_bytes().len(), 32);
    let token_start = frame.as_bytes().len() - token.as_bytes().len();
    let results: Vec<_> = (0..token.as_bytes().len())
        .map(|retained| {
            decode_bootstrap_frame(&frame.as_bytes()[..token_start + retained], VERSION)
        })
        .collect();
    assert_eq!(results.len(), 32);
    for result in results {
        assert!(matches!(result, Err(DaemonBootstrapError::InvalidFrame)));
    }
}

#[test]
fn bootstrap_receipt_refuses_each_missing_and_duplicate_actual_field() {
    let validated = request(&fixture()).unwrap();
    let receipt =
        DaemonBootstrapReceipt::prepared(&validated, BootstrapInstallDisposition::Installed);
    let encoded = encode_bootstrap_receipt(&receipt).unwrap();
    let restored = decode_bootstrap_receipt(&encoded, &validated).unwrap();
    assert_eq!(restored.install(), BootstrapInstallDisposition::Installed);
    assert_eq!(restored.socket_path(), validated.socket_path());
    let wire: Value = serde_json::from_slice(&encoded).unwrap();
    let fields = wire.as_object().unwrap();
    assert_eq!(fields.len(), 8);
    let text = std::str::from_utf8(&encoded).unwrap();
    let results: Vec<_> = fields
        .keys()
        .map(|field| {
            let mut missing = wire.clone();
            assert!(missing.as_object_mut().unwrap().remove(field).is_some());
            let duplicate = format!("{{\"{field}\":{},{}", wire[field], &text[1..]);
            (
                decode_bootstrap_receipt(&serde_json::to_vec(&missing).unwrap(), &validated),
                decode_bootstrap_receipt(duplicate.as_bytes(), &validated),
            )
        })
        .collect();
    assert_eq!(results.len(), 8);
    for (missing, duplicate) in results {
        assert!(matches!(missing, Err(DaemonBootstrapError::InvalidMessage)));
        assert!(matches!(duplicate, Err(DaemonBootstrapError::InvalidMessage)));
    }
}

#[test]
fn bootstrap_request_and_frame_preserve_typed_artifact_version_mismatch() {
    let mut wire = fixture();
    let validated = request(&wire).unwrap();
    assert_eq!(validated.artifact().binary_version(), VERSION);
    let frame = encode_bootstrap_frame(&validated, &BootstrapToken::from_bytes([29; 32])).unwrap();
    assert!(matches!(
        decode_bootstrap_frame(frame.as_bytes(), "9.9.9"),
        Err(DaemonBootstrapError::Artifact(DaemonArtifactError::VersionMismatch))
    ));
    let mut artifact: Value =
        serde_json::from_str(wire["artifactManifestJson"].as_str().unwrap()).unwrap();
    artifact["binaryVersion"] = json!("9.9.9");
    wire["artifactManifestJson"] = json!(artifact.to_string());
    assert!(matches!(
        request(&wire),
        Err(DaemonBootstrapError::Artifact(DaemonArtifactError::VersionMismatch))
    ));
}

fn assert_bootstrap_individual_bounds(value: &Value) {
    let bytes = serde_json::to_vec(value).unwrap();
    assert!(bytes.len() < MAX_BOOTSTRAP_REQUEST_BYTES);
    assert_eq!(value["repositories"].as_array().unwrap().len(), 1);
    let home = value["managedHome"].as_str().unwrap();
    let runtime = value["runtimeBase"].as_str().unwrap();
    let session = value["sessionId"].as_str().unwrap();
    let artifact: Value =
        serde_json::from_str(value["artifactManifestJson"].as_str().unwrap()).unwrap();
    let digest = artifact["sha256"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    let executable = format!("{home}/.gitvane/bin/{digest}/gitvane-daemon");
    let socket = format!("{runtime}/gv-{session}/gitvane.sock");
    assert!(executable.len() <= 4096);
    assert!(socket.len() <= 103);
    for path in [home, runtime] {
        assert!(path.starts_with('/'));
        assert!(path.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte)));
        assert!(path[1..].split('/').all(|part| !part.is_empty() && part != "." && part != ".."));
    }
}

#[test]
fn bootstrap_acceptance_includes_the_joint_receipt_byte_budget() {
    let mut value = fixture();
    let baseline = request(&value).unwrap();
    assert_eq!(baseline.repositories().len(), 1);
    let receipt =
        DaemonBootstrapReceipt::prepared(&baseline, BootstrapInstallDisposition::Installed);
    let baseline_length = encode_bootstrap_receipt(&receipt).unwrap().len();
    assert!(baseline_length > 0 && baseline_length < MAX_BOOTSTRAP_RECEIPT_BYTES);
    let extension = MAX_BOOTSTRAP_RECEIPT_BYTES - baseline_length;
    let home = value["managedHome"].as_str().unwrap().to_owned();
    value["managedHome"] = json!(format!("{home}{}", "a".repeat(extension)));
    assert_bootstrap_individual_bounds(&value);
    let boundary = request(&value).unwrap();
    assert_eq!(boundary.repositories().len(), 1);
    let config: Value = serde_json::from_slice(boundary.runtime_config_json()).unwrap();
    assert_eq!(config["repositories"].as_array().unwrap().len(), 1);
    assert_eq!(config["repositories"][0]["path"], "/work/repository");
    let mut roundtrips = 0;
    for disposition in [BootstrapInstallDisposition::Installed, BootstrapInstallDisposition::Reused]
    {
        let receipt = DaemonBootstrapReceipt::prepared(&boundary, disposition);
        let encoded = encode_bootstrap_receipt(&receipt).unwrap();
        if disposition == BootstrapInstallDisposition::Installed {
            assert_eq!(encoded.len(), MAX_BOOTSTRAP_RECEIPT_BYTES);
        } else {
            assert!(encoded.len() < MAX_BOOTSTRAP_RECEIPT_BYTES);
        }
        let decoded = decode_bootstrap_receipt(&encoded, &boundary).unwrap();
        assert_eq!(decoded.install(), disposition);
        assert_eq!(decoded.executable_path(), boundary.executable_path());
        roundtrips += 1;
    }
    assert_eq!(roundtrips, 2);
    let frame = encode_bootstrap_frame(&boundary, &BootstrapToken::from_bytes([31; 32])).unwrap();
    let (decoded, token) = decode_bootstrap_frame(frame.as_bytes(), VERSION).unwrap().into_parts();
    assert_eq!(decoded.executable_path(), boundary.executable_path());
    assert_eq!(token.as_bytes(), &[31; 32]);
    let mut larger_home = value.clone();
    larger_home["managedHome"] = json!(format!("{}a", value["managedHome"].as_str().unwrap()));
    assert_bootstrap_individual_bounds(&larger_home);
    let mut oversized_receipt = serde_json::to_value(DaemonBootstrapReceipt::prepared(
        &boundary,
        BootstrapInstallDisposition::Installed,
    ))
    .unwrap();
    oversized_receipt["executablePath"] = json!(format!("{}a", boundary.executable_path()));
    assert_eq!(
        serde_json::to_vec(&oversized_receipt).unwrap().len(),
        MAX_BOOTSTRAP_RECEIPT_BYTES + 1
    );
    assert!(matches!(request(&larger_home), Err(DaemonBootstrapError::InputTooLarge)));
    let mut longer_runtime = value;
    longer_runtime["runtimeBase"] = json!(format!("{}a", boundary.runtime_base()));
    assert_bootstrap_individual_bounds(&longer_runtime);
    let mut coupled_receipt = serde_json::to_value(DaemonBootstrapReceipt::prepared(
        &boundary,
        BootstrapInstallDisposition::Installed,
    ))
    .unwrap();
    let runtime = longer_runtime["runtimeBase"].as_str().unwrap();
    coupled_receipt["runtimeDirectory"] = json!(format!("{runtime}/gv-{}", boundary.session_id()));
    coupled_receipt["socketPath"] =
        json!(format!("{runtime}/gv-{}/gitvane.sock", boundary.session_id()));
    assert_eq!(
        serde_json::to_vec(&coupled_receipt).unwrap().len(),
        MAX_BOOTSTRAP_RECEIPT_BYTES + 2
    );
    assert!(matches!(request(&longer_runtime), Err(DaemonBootstrapError::InputTooLarge)));
}

#[test]
fn bootstrap_refuses_a_large_legal_home_when_its_receipt_cannot_fit() {
    let mut value = fixture();
    value["managedHome"] = json!(format!("/{}", "a".repeat(3999)));
    assert_eq!(value["managedHome"].as_str().unwrap().len(), 4000);
    assert_bootstrap_individual_bounds(&value);
    assert!(matches!(request(&value), Err(DaemonBootstrapError::InputTooLarge)));
}
