use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest,
    RemoteDeploymentTarget,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

#[test]
fn consent_accepts_every_catalog_target_and_rejects_duplicate_target() {
    let targets = [
        DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        DaemonArtifactTarget::Aarch64AppleDarwin,
    ];
    let artifacts: Vec<_> = targets
        .into_iter()
        .map(|target| RemoteConsentArtifact {
            target,
            binary_version: "0.1.0".to_owned(),
            protocol_version: REMOTE_PROTOCOL_VERSION,
            sha256: "a".repeat(64),
            byte_length: 1,
        })
        .collect();
    let target = RemoteDeploymentTarget::new("fixture.example.test".to_owned(), None, 22).unwrap();
    let request = RemoteDeploymentConsentRequest::new(target.clone(), artifacts.clone()).unwrap();
    assert_eq!(request.artifacts().len(), 3);
    let mut duplicate = artifacts;
    duplicate[2] = duplicate[0].clone();
    assert!(RemoteDeploymentConsentRequest::new(target, duplicate).is_err());
}

#[test]
fn discovered_runtime_path_matches_only_the_validated_host_target() {
    let linux = DaemonArtifactTarget::X86_64UnknownLinuxMusl;
    let linux_arm = DaemonArtifactTarget::Aarch64UnknownLinuxMusl;
    let macos = DaemonArtifactTarget::Aarch64AppleDarwin;
    let artifacts = [linux, linux_arm, macos]
        .into_iter()
        .map(|target| RemoteConsentArtifact {
            target,
            binary_version: "0.1.0".to_owned(),
            protocol_version: REMOTE_PROTOCOL_VERSION,
            sha256: "a".repeat(64),
            byte_length: 1,
        })
        .collect();
    let target = RemoteDeploymentTarget::new("fixture.example.test".to_owned(), None, 22).unwrap();
    let request = RemoteDeploymentConsentRequest::new(target, artifacts).unwrap();
    let pending_wire = serde_json::to_value(&request).unwrap();
    assert!(pending_wire["remoteRuntimePath"].is_null());
    assert!(request.clone().for_discovered_host(macos, 501, "/tmp/gv-501").is_err());
    let linux_wire = serde_json::to_value(
        request.clone().for_discovered_host(linux, 1000, "/tmp/gv-1000").unwrap(),
    )
    .unwrap();
    let linux_arm_wire = serde_json::to_value(
        request.clone().for_discovered_host(linux_arm, 1000, "/tmp/gv-1000").unwrap(),
    )
    .unwrap();
    let macos_wire = serde_json::to_value(
        request.for_discovered_host(macos, 501, "/private/tmp/gv-501").unwrap(),
    )
    .unwrap();
    assert_eq!(linux_wire["remoteRuntimePath"], "/tmp/gv-1000");
    assert_eq!(linux_arm_wire["remoteRuntimePath"], "/tmp/gv-1000");
    assert_eq!(macos_wire["remoteRuntimePath"], "/private/tmp/gv-501");
    assert_eq!(linux_wire["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(linux_wire["artifacts"][0]["target"], "x86_64-unknown-linux-musl");
    assert_eq!(linux_arm_wire["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(linux_arm_wire["artifacts"][0]["target"], "aarch64-unknown-linux-musl");
    assert_eq!(macos_wire["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(macos_wire["artifacts"][0]["target"], "aarch64-apple-darwin");
}

fn keyed_request(binary_version: &str, host_key: char) -> RemoteDeploymentConsentRequest {
    let artifact = RemoteConsentArtifact {
        target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        binary_version: binary_version.to_owned(),
        protocol_version: REMOTE_PROTOCOL_VERSION,
        sha256: "a".repeat(64),
        byte_length: 1,
    };
    let target = RemoteDeploymentTarget::new("fixture.example.test".to_owned(), None, 22).unwrap();
    RemoteDeploymentConsentRequest::new(target, vec![artifact])
        .unwrap()
        .with_host_keys(vec![format!("SHA256:{}", host_key.to_string().repeat(43))])
        .unwrap()
}

#[test]
fn an_unchanged_computer_and_daemon_are_not_asked_again() {
    let grant = RemoteDeploymentConsentGrant::approve(&keyed_request("0.1.0", 'a'), 1).unwrap();
    assert!(grant.authorizes(&keyed_request("0.1.0", 'a')));
}

#[test]
fn a_changed_host_key_or_daemon_version_asks_again() {
    let grant = RemoteDeploymentConsentGrant::approve(&keyed_request("0.1.0", 'a'), 1).unwrap();
    assert!(!grant.authorizes(&keyed_request("0.1.0", 'b')));
    assert!(!grant.authorizes(&keyed_request("0.2.0", 'a')));
}
