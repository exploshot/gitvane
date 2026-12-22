use serde_json::{Value, json};
use shared_errors::{DaemonArtifactError, DaemonBootstrapError};
use shared_types::daemon_bootstrap::{
    BootstrapInstallDisposition, BootstrapToken, DaemonBootstrapReceipt, MAX_BOOTSTRAP_FRAME_BYTES,
    MAX_BOOTSTRAP_RECEIPT_BYTES, MAX_BOOTSTRAP_REQUEST_BYTES, decode_bootstrap_frame,
    decode_bootstrap_receipt, decode_bootstrap_request, encode_bootstrap_frame,
    encode_bootstrap_receipt,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const VERSION: &str = "0.1.0";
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
