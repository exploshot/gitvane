#![cfg(target_os = "linux")]

use providers_remote::{
    DaemonDeploymentConsent, DeploymentConsentToken, VerifiedResourceBundle,
    daemon_deployment_consent_request, discover_ssh_host, prepare_and_launch,
    prepare_and_launch_with_resources, stage_remote_resources, verify_daemon_artifact_bundle,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, RemoteConnectError};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[path = "support/resources.rs"]
mod resources;
#[path = "support/bootstrap.rs"]
mod support;

use resources::{KERNEL_BYTES, SIDECAR_BYTES, digest, resource_fixture, resource_target};
use support::Fixture;
use workspace_runtime::agent_run_microvm::MicroVmBundle;

const HELPER: &str = "bootstrap_process_helper";
const GRANTED_AT: i64 = 1;
const RENEWED_AT: i64 = 2;
const APP_DATA_DIRECTORY: &str = "gitvane-data";
const SYSTEM_SIDECARS: &str = "trusted-resources/sidecars";
const CONCURRENT_SESSIONS: usize = 4;

fn installed_resources(fixture: &Fixture) -> PathBuf {
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.root.path().join("bundle/manifest.json")).unwrap(),
    )
    .unwrap();
    fixture.root.path().join("home/.gitvane/bin").join(manifest["sha256"].as_str().unwrap())
}

fn staged_guest_resources(fixture: &Fixture) -> PathBuf {
    fixture.runtime().parent().unwrap().join(APP_DATA_DIRECTORY).join("guest-image")
}

fn system_sidecars(fixture: &Fixture) -> PathBuf {
    fixture.root.path().join(SYSTEM_SIDECARS)
}

fn provision_system_sidecars(fixture: &Fixture, resources: &Path) {
    let destination = system_sidecars(fixture);
    fs::create_dir_all(&destination).unwrap();
    let names = ["cloud-hypervisor", "virtiofsd", "manifest.json"];
    for name in names {
        let target = destination.join(name);
        fs::copy(resources.join("sidecars").join(name), &target).unwrap();
        let mode = if name == "manifest.json" { 0o644 } else { 0o755 };
        fs::set_permissions(target, fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::write(fixture.root.path().join("shim-sidecar-fixture"), b"").unwrap();
    fs::write(fixture.root.path().join("apparmor-enabled"), b"N\n").unwrap();
}

fn rewrite_manifest(path: &Path, field: &str, value: serde_json::Value) {
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    manifest[field] = value;
    fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

#[test]
fn resource_bundle_rejects_invalid_rootfs_digest() {
    let root = tempfile::tempdir().unwrap();
    let resources = resource_fixture(root.path());
    let manifest = resources.join("guest-image/manifest.json");
    rewrite_manifest(&manifest, "rootfsSha256", serde_json::json!(digest(b"wrong")));
    providers_remote::register_resource_bundle_test_pin(&resources).unwrap();
    assert!(matches!(
        VerifiedResourceBundle::open(&resources, resource_target()),
        Err(RemoteConnectError::ResourceBundleUnavailable)
    ));
}

#[test]
fn self_consistent_unpinned_guest_bundle_is_not_available() {
    let root = tempfile::tempdir().unwrap();
    let resources = resource_fixture(root.path());
    providers_remote::clear_resource_bundle_test_pin(&resources).unwrap();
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
    let resources = resource_fixture(fixture.root.path());
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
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
    let offered = bundle.consent_resources();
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

struct RecordedGrant(shared_types::remote_consent::RemoteDeploymentConsentGrant);

impl DaemonDeploymentConsent for RecordedGrant {
    fn evaluate(
        &self,
        request: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> Result<(), RemoteConnectError> {
        if self.0.authorizes(request) {
            return Ok(());
        }
        assert_eq!(
            request.resources().len(),
            shared_types::remote_consent::MAX_REMOTE_CONSENT_RESOURCES
        );
        Err(RemoteConnectError::ConsentArtifactUnapproved)
    }
}

fn resource_token(fixture: &Fixture, bundle: &VerifiedResourceBundle) -> DeploymentConsentToken {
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
    let request = daemon_deployment_consent_request(target, &[artifact])
        .unwrap()
        .with_resources(bundle.consent_resources())
        .unwrap();
    let grant =
        shared_types::remote_consent::RemoteDeploymentConsentGrant::approve(&request, GRANTED_AT)
            .unwrap();
    RecordedGrant(grant).authorize(&request).unwrap()
}

#[tokio::test]
async fn daemon_only_grant_refuses_guest_resource_upload() {
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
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
    let request =
        daemon_deployment_consent_request(target, std::slice::from_ref(&artifact)).unwrap();
    assert!(request.resources().is_empty());
    let grant =
        shared_types::remote_consent::RemoteDeploymentConsentGrant::approve(&request, GRANTED_AT)
            .unwrap();
    let consent = RecordedGrant(grant);
    let token = consent.authorize(&request).unwrap();
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let owner =
        prepare_and_launch(fixture.staged().await, fixture.config.intent.clone()).await.unwrap();
    // see NGG-1817
    assert!(VerifiedResourceBundle::inspect(&resources, resource_target()).is_ok());
    fixture.marker("serving").await;
    let capabilities = discover_ssh_host(&fixture.config, &token).await.unwrap();
    let commands_path = fixture.root.path().join("commands");
    let commands_before_upload = fs::read_to_string(&commands_path).unwrap();
    assert!(!commands_before_upload.is_empty());
    let result = stage_remote_resources(
        fixture.config.clone(),
        capabilities,
        artifact,
        bundle,
        &token,
        None,
    )
    .await;
    assert!(matches!(result, Err(RemoteConnectError::ConsentArtifactUnapproved)));
    assert_eq!(fs::read_to_string(&commands_path).unwrap(), commands_before_upload);
    owner.shutdown().await.unwrap();
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn remote_staged_bundle_reaches_worker_path_and_refuses_unpinned_guest() {
    let fixture = Fixture::new("normal", HELPER);
    assert!(!include_str!("../../../workspace-runtime/src/guest_image_pins.txt").is_empty());
    let resources = resource_fixture(fixture.root.path());
    provision_system_sidecars(&fixture, &resources);
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let consent = resource_token(&fixture, &bundle);
    let owner = prepare_and_launch_with_resources(
        fixture.staged().await,
        fixture.config.intent.clone(),
        bundle,
        &consent,
    )
    .await
    .unwrap();
    fixture.marker("serving").await;
    let installed = installed_resources(&fixture);
    let app_data = fixture.runtime().parent().unwrap().join(APP_DATA_DIRECTORY);
    assert!(matches!(
        MicroVmBundle::locate(&fixture.root.path().join("trusted-resources"), &app_data),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
    ));
    assert_eq!(fs::read(staged_guest_resources(&fixture).join("kernel")).unwrap(), KERNEL_BYTES);
    assert!(!installed.join("guest-image").exists());
    assert!(!installed.join("sidecars").exists());
    assert_eq!(fs::read(system_sidecars(&fixture).join("virtiofsd")).unwrap(), SIDECAR_BYTES);
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn concurrent_identical_guest_uploads_all_succeed() {
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    provision_system_sidecars(&fixture, &resources);
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let consent = resource_token(&fixture, &bundle);
    let owner =
        prepare_and_launch(fixture.staged().await, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    let capabilities = discover_ssh_host(&fixture.config, &consent).await.unwrap();
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(
            &fixture.root.path().join("bundle"),
            resource_target(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap(),
    );
    let uploads = (0..CONCURRENT_SESSIONS).map(|_| {
        stage_remote_resources(
            fixture.config.clone(),
            capabilities.clone(),
            artifact.clone(),
            VerifiedResourceBundle::open(&resources, resource_target()).unwrap(),
            &consent,
            None,
        )
    });
    let results = futures_util::future::join_all(uploads).await;
    for result in results {
        result.unwrap();
    }
    let kernel = staged_guest_resources(&fixture).join("kernel");
    assert_eq!(fs::read(&kernel).unwrap(), KERNEL_BYTES);
    assert_eq!(fs::metadata(&kernel).unwrap().nlink(), 1);
    owner.shutdown().await.unwrap();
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
        let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
        assert_ne!(
            public.code(),
            shared_types::remote_connect::RemoteConnectFailureCode::CleanupFailed
        );
        assert_eq!(
            public.cleanup_code(),
            Some(shared_types::remote_connect::RemoteConnectFailureCode::IoFailed)
        );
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
