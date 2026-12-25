#![cfg(target_os = "linux")]

use providers_remote::{
    VerifiedResourceBundle, daemon_deployment_consent_request, prepare_and_launch,
    verify_daemon_artifact_bundle,
};
use shared_errors::RemoteConnectError;
use std::fs;
use std::sync::Arc;

#[path = "support/resources.rs"]
mod resources;
#[path = "support/bootstrap.rs"]
mod support;

use resources::{digest, resource_fixture, resource_target};
use support::Fixture;

const HELPER: &str = "bootstrap_process_helper";
const GRANTED_AT: i64 = 1;
const RENEWED_AT: i64 = 2;

#[test]
fn self_consistent_unpinned_guest_bundle_is_not_available() {
    let root = tempfile::tempdir().unwrap();
    let resources = resource_fixture(root.path());
    assert_eq!(
        VerifiedResourceBundle::inspect(&resources, resource_target()).err(),
        Some(shared_types::remote_consent::ResourceBundleStatus::FailedVerification)
    );
    assert!(matches!(
        VerifiedResourceBundle::open(&resources, resource_target()),
        Err(RemoteConnectError::ResourceBundleUnavailable)
    ));
}

#[test]
fn consent_requires_every_resource_digest_and_renewed_grant() {
    let fixture = Fixture::new("normal", HELPER);
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(
            &fixture.root.path().join("bundle"),
            resource_target(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap(),
    );
    let target = shared_types::remote_consent::RemoteDeploymentTarget::new(
        "fixture.example.test".to_owned(),
        Some("fixture".to_owned()),
        2222,
    )
    .unwrap();
    let daemon = daemon_deployment_consent_request(target, &[artifact]).unwrap();
    let prior =
        shared_types::remote_consent::RemoteDeploymentConsentGrant::approve(&daemon, GRANTED_AT)
            .unwrap();
    let offered = [
        "guest-image/kernel",
        "guest-image/rootfs.squashfs",
        "guest-image/manifest.json",
        "sidecars/cloud-hypervisor",
        "sidecars/virtiofsd",
        "sidecars/manifest.json",
    ]
    .into_iter()
    .map(|path| shared_types::remote_consent::RemoteConsentResource {
        path: path.to_owned(),
        sha256: digest(path.as_bytes()),
        byte_length: path.len() as u64,
    })
    .collect::<Vec<_>>();
    assert_eq!(offered.len(), shared_types::remote_consent::MAX_REMOTE_CONSENT_RESOURCES);
    let request = daemon.with_resources(offered.clone()).unwrap();
    assert!(!prior.authorizes(&request));
    let renewed =
        shared_types::remote_consent::RemoteDeploymentConsentGrant::approve(&request, RENEWED_AT)
            .unwrap();
    assert!(renewed.authorizes(&request));
    for index in 0..offered.len() {
        let mut changed = offered.clone();
        changed[index].sha256 = digest(b"changed");
        assert!(!renewed.authorizes(&request.clone().with_resources(changed).unwrap()));
    }
}

#[test]
#[ignore]
fn bootstrap_process_helper() {
    support::helper();
}

#[tokio::test]
async fn actual_frame_bound_receipt_launch_and_eof_preserve_installed_artifact() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    let runtime = fixture.runtime();
    assert_eq!(fs::read_dir(&runtime).unwrap().count(), 2);
    let token = fs::read(runtime.join("token")).unwrap();
    assert_eq!(token.len(), 32);
    let secret: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(owner.expected_version(), env!("CARGO_PKG_VERSION"));
    assert_eq!(owner.socket_path(), runtime.join("gitvane.sock").to_str().unwrap());
    let commands = fs::read_to_string(fixture.root.path().join("commands")).unwrap();
    assert!(commands.lines().count() > 3);
    assert!(!commands.contains(&secret));
    assert!(owner.is_running());
    let installed = fs::read_dir(fixture.root.path().join("home/.gitvane/bin"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("gitvane-daemon"))
        .collect::<Vec<_>>();
    assert_eq!(installed.len(), 1);
    let bytes = fs::read(&installed[0]).unwrap();
    assert!(!bytes.is_empty());
    assert_eq!(owner.shutdown().await.unwrap().code, Some(0));
    assert!(!runtime.exists());
    assert_eq!(fs::read(&installed[0]).unwrap(), bytes);
    assert!(fixture.stages().is_empty());
}

fn cleanup_root(error: &shared_errors::RemoteConnectError) -> &shared_errors::RemoteConnectError {
    match error.without_diagnostics() {
        shared_errors::RemoteConnectError::StagingCleanup { source, .. } => cleanup_root(source),
        other => other,
    }
}

#[tokio::test]
async fn lost_unbound_and_nonzero_receipts_preserve_unconfirmed_runtime() {
    let mut outcomes = Vec::new();
    for mode in ["lost", "wrong", "nonzero"] {
        let fixture = Fixture::new(mode, HELPER);
        let staged = fixture.staged().await;
        let error = match prepare_and_launch(staged, fixture.config.intent.clone()).await {
            Ok(_) => panic!("unconfirmed receipt cannot launch"),
            Err(error) => error,
        };
        assert!(matches!(
            error.without_diagnostics(),
            shared_errors::RemoteConnectError::CleanupFailed { cleanup, .. }
                if matches!(cleanup_root(cleanup), shared_errors::RemoteConnectError::Io { .. })
        ));
        assert!(uncertain(&error));
        assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 2);
        assert!(!fixture.root.path().join("serving").exists());
        assert!(fixture.stages().is_empty());
        if mode == "nonzero" {
            assert!(exited(&error));
        }
        outcomes.push(mode);
    }
    assert_eq!(outcomes.len(), 3);
}

fn uncertain(error: &RemoteConnectError) -> bool {
    match error {
        RemoteConnectError::Io { operation: "unconfirmed_preparation_runtime", .. } => true,
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            uncertain(primary) || uncertain(cleanup)
        }
        RemoteConnectError::StagingCleanup { source, .. } => uncertain(source),
        _ => false,
    }
}

fn exited(error: &RemoteConnectError) -> bool {
    match error {
        RemoteConnectError::Exited { code: Some(42), .. } => true,
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            exited(primary) || exited(cleanup)
        }
        RemoteConnectError::StagingCleanup { source, .. } => exited(source),
        _ => false,
    }
}

#[tokio::test]
async fn cancelled_before_complete_receipt_never_deletes_unconfirmed_runtime() {
    let fixture = Fixture::new("held", HELPER);
    let staged = fixture.staged().await;
    let intent = fixture.config.intent.clone();
    let task = tokio::spawn(prepare_and_launch(staged, intent));
    fixture.marker("prepared").await;
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 2);
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    fixture.no_stage().await;
    assert!(fixture.runtime().join("token").exists());
    assert!(!fixture.root.path().join("serving").exists());
}

#[tokio::test]
async fn cancelled_after_confirmed_launch_joins_owned_eof_rollback() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    fs::write(fixture.root.path().join("shim-cleanup-gate"), b"armed").unwrap();
    let intent = fixture.config.intent.clone();
    let task = tokio::spawn(prepare_and_launch(staged, intent));
    fixture.marker("cleanup-ready").await;
    fixture.marker("serving").await;
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 2);
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    fs::write(fixture.root.path().join("release"), b"release").unwrap();
    fixture.marker("stopped").await;
    fixture.no_stage().await;
    assert!(!fixture.runtime().exists());
}

#[tokio::test]
async fn generated_frames_bind_one_repository_and_independent_session_and_secret() {
    let fixture = Fixture::new("normal", HELPER);
    let mut sessions = std::collections::HashSet::new();
    let mut secrets = std::collections::HashSet::new();
    for _ in 0..2 {
        let staged = fixture.staged().await;
        let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
        let runtime_name = std::path::Path::new(owner.socket_path())
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let serving = format!("serving-{runtime_name}");
        fixture.marker(&serving).await;
        let session = fs::read_to_string(fixture.root.path().join("session-id")).unwrap();
        let secret = fs::read(fixture.runtime().join("token")).unwrap();
        assert_eq!(session.len(), 32);
        assert_eq!(secret.len(), 32);
        assert!(sessions.insert(session));
        assert!(secrets.insert(secret));
        owner.shutdown().await.unwrap();
    }
    assert_eq!(sessions.len(), 2);
    assert_eq!(secrets.len(), 2);
}
