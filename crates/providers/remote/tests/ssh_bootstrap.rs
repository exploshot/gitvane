#![cfg(target_os = "linux")]
use providers_remote::{
    DaemonDeploymentConsent, DeploymentConsentToken, ResourceStagedObserver,
    STAGING_UPLOAD_CONCURRENCY, SshStagingConfig, StagedDaemon, StagedFiles,
    VerifiedDaemonArtifact, VerifiedResourceBundle, cancel_prepared_runtime,
    daemon_deployment_consent_request, deliver_owned, discover_ssh_host, prepare_and_launch,
    prepare_and_launch_with_resources, stage_daemon, stage_remote_resources,
    verify_daemon_artifact_bundle,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, RemoteConnectError, RemoteConnectPhase};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[path = "support/resources.rs"]
mod resources;
#[path = "support/bootstrap.rs"]
mod support;
use resources::{
    KERNEL_BYTES, ROOTFS_BYTES, SIDECAR_BYTES, digest, resource_fixture, resource_target,
};
use support::Fixture;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
const HELPER: &str = "bootstrap_process_helper";
const PREVIOUS_PREPARATION_LIMIT: Duration = Duration::from_secs(30);
const PIPE_SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/minimum-pipe.c");
const PIPE_LIBRARY: &str = "minimum-pipe.so";
const PIPE_TEST_CHILD: &str = "GITVANE_MINIMUM_PIPE_TEST_CHILD";
const F_GETPIPE_SZ: i32 = 1032;
const GRANTED_AT: i64 = 1;
const RENEWED_AT: i64 = 2;
const PREPARED_FILE_MODE: u32 = 0o600;
const PREPARED_DIRECTORY_MODE: u32 = 0o700;
const APP_DATA_DIRECTORY: &str = "gitvane-data";
const SYSTEM_SIDECARS: &str = "trusted-resources/sidecars";
const PACKAGE_ROOT: &str = "trusted-resources";
const RESOURCE_CHECK_MARKERS: [&str; 2] = ["GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE", "aa-exec"];
const OWNED_LAUNCH: &str = "--serve-owned";
const UPLOAD_SCRIPT_HEADER: &str = "probe_only=0";
const PROBE_SCRIPT_HEADER: &str = "probe_only=1";
const BUNDLE_FILE_COUNT: usize = 6;
const GUEST_IMAGE_FILE_COUNT: usize = 3;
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

fn direct_app_data() -> PathBuf {
    PathBuf::from(format!("/tmp/gv-{}", rustix::process::getuid().as_raw()))
        .join(APP_DATA_DIRECTORY)
}

fn reset_direct_app_data() {
    let app_data = direct_app_data();
    if app_data.exists() {
        fs::remove_dir_all(&app_data).unwrap();
    }
}

fn provision_installed_daemon_directory(fixture: &Fixture) {
    let installed = installed_resources(fixture);
    fs::create_dir_all(&installed).unwrap();
    let mut directory = fixture.root.path().join("home");
    for name in [".gitvane", "bin", installed.file_name().unwrap().to_str().unwrap()] {
        directory.push(name);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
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
fn resource_bundle_rejects_invalid_shipped_rootfs_length() {
    let root = tempfile::tempdir().unwrap();
    let resources = resource_fixture(root.path());
    let manifest = resources.join("guest-image/manifest.json");
    rewrite_manifest(&manifest, "rootfsShippedBytes", serde_json::json!(ROOTFS_BYTES.len() - 1));
    providers_remote::register_resource_bundle_test_pin(&resources).unwrap();
    assert!(matches!(
        VerifiedResourceBundle::open(&resources, resource_target()),
        Err(RemoteConnectError::ResourceBundleUnavailable)
    ));
}

#[test]
fn resource_bundle_rejects_invalid_sidecar_schema() {
    let root = tempfile::tempdir().unwrap();
    let resources = resource_fixture(root.path());
    let manifest = resources.join("sidecars/manifest.json");
    rewrite_manifest(
        &manifest,
        "schemaVersion",
        serde_json::json!(shared_types::sidecar_manifest::SIDECAR_MANIFEST_SCHEMA_VERSION + 1),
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
async fn direct_bundle_launch_refuses_daemon_only_token() {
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
    let request = daemon_deployment_consent_request(target, &[artifact]).unwrap();
    let grant =
        shared_types::remote_consent::RemoteDeploymentConsentGrant::approve(&request, GRANTED_AT)
            .unwrap();
    let consent = RecordedGrant(grant).authorize(&request).unwrap();
    let result = prepare_and_launch_with_resources(
        fixture.staged().await,
        fixture.config.intent.clone(),
        bundle,
        &consent,
    )
    .await;
    assert!(matches!(result, Err(RemoteConnectError::ConsentArtifactUnapproved)));
    fixture.no_stage().await;
    assert!(!fixture.root.path().join("prepared").exists());
}

#[tokio::test]
async fn cancelled_prepared_runtime_is_discarded_before_staging_cleanup() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    let runtime_base = PathBuf::from(format!("/tmp/gv-{}", rustix::process::geteuid().as_raw()));
    let runtime = tempfile::Builder::new().prefix("gv-").tempdir_in(&runtime_base).unwrap();
    fs::set_permissions(runtime.path(), fs::Permissions::from_mode(PREPARED_DIRECTORY_MODE))
        .unwrap();
    assert!(runtime.path().starts_with(&runtime_base));
    for name in ["token", "config.json"] {
        let path = runtime.path().join(name);
        fs::write(&path, b"prepared").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(PREPARED_FILE_MODE)).unwrap();
    }
    let directory = runtime.path().to_str().unwrap().to_owned();
    let result = cancel_prepared_runtime(staged, &directory).await;
    assert!(matches!(&result, Err(RemoteConnectError::Cancelled)), "{:?}", result.as_ref().err());
    assert!(!runtime.path().exists());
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

#[tokio::test]
async fn running_daemon_receives_guest_bundle_only_after_contained_task_request() {
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    provision_system_sidecars(&fixture, &resources);
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let consent = resource_token(&fixture, &bundle);
    let owner =
        prepare_and_launch(fixture.staged().await, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    let installed = installed_resources(&fixture);
    assert!(!installed.join("guest-image").exists());
    let capabilities = discover_ssh_host(&fixture.config, &consent).await.unwrap();
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(
            &fixture.root.path().join("bundle"),
            resource_target(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap(),
    );
    stage_remote_resources(fixture.config.clone(), capabilities, artifact, bundle, &consent, None)
        .await
        .unwrap();
    assert_eq!(fs::read(staged_guest_resources(&fixture).join("kernel")).unwrap(), KERNEL_BYTES);
    assert!(!installed.join("guest-image").exists());
    assert!(!installed.join("sidecars").exists());
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_and_mismatched_guest_resources_are_typed_unavailable() {
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    provision_system_sidecars(&fixture, &resources);
    let missing = resources.join("guest-image/kernel");
    fs::remove_file(&missing).unwrap();
    assert!(matches!(
        VerifiedResourceBundle::open(&resources, resource_target()),
        Err(RemoteConnectError::ResourceBundleUnavailable)
    ));
    fs::write(&missing, KERNEL_BYTES).unwrap();
    fs::write(&missing, b"wrong kernel").unwrap();
    assert!(matches!(
        VerifiedResourceBundle::open(&resources, resource_target()),
        Err(RemoteConnectError::ResourceBundleUnavailable)
    ));
    fs::write(&missing, KERNEL_BYTES).unwrap();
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
    owner.shutdown().await.unwrap();
    fs::write(system_sidecars(&fixture).join("virtiofsd"), b"corrupted sidecar").unwrap();
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let consent = resource_token(&fixture, &bundle);
    let result = prepare_and_launch_with_resources(
        fixture.staged().await,
        fixture.config.intent.clone(),
        bundle,
        &consent,
    )
    .await;
    assert!(matches!(result, Err(RemoteConnectError::ResourceBundleUnavailable)));
    assert!(!fixture.runtime().exists());
}

#[tokio::test]
async fn missing_system_sidecars_refuse_resource_staging() {
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    fs::remove_dir_all(system_sidecars(&fixture)).unwrap();
    fs::write(fixture.root.path().join("shim-sidecar-fixture"), b"").unwrap();
    fs::write(fixture.root.path().join("apparmor-enabled"), b"Y\n").unwrap();
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let consent = resource_token(&fixture, &bundle);
    let result = prepare_and_launch_with_resources(
        fixture.staged().await,
        fixture.config.intent.clone(),
        bundle,
        &consent,
    )
    .await;
    assert!(matches!(
        result,
        Err(RemoteConnectError::ResourceDirectoryUnavailable { path: "/usr/lib/GitVane/sidecars" })
    ));
    assert!(!fixture.root.path().join("serving").exists());
    assert!(!fixture.runtime().exists());
    assert!(!installed_resources(&fixture).join("sidecars").exists());
}

#[tokio::test]
async fn missing_packaged_files_refuse_launch_with_and_without_resource_bundle() {
    let mut checked = 0;
    for with_bundle in [true, false] {
        let population = Fixture::new("normal", HELPER);
        let mut names: Vec<_> = fs::read_dir(system_sidecars(&population))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names.len(), 3);
        for name in names {
            let fixture = Fixture::new("normal", HELPER);
            let resources = resource_fixture(fixture.root.path());
            provision_system_sidecars(&fixture, &resources);
            fs::remove_file(system_sidecars(&fixture).join(&name)).unwrap();
            let staged = fixture.staged().await;
            let result = if with_bundle {
                let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
                let consent = resource_token(&fixture, &bundle);
                prepare_and_launch_with_resources(
                    staged,
                    fixture.config.intent.clone(),
                    bundle,
                    &consent,
                )
                .await
            } else {
                prepare_and_launch(staged, fixture.config.intent.clone()).await
            };
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("launched without packaged sidecar {name:?}"),
            };
            let expected_path = format!("/usr/lib/GitVane/sidecars/{}", name.to_str().unwrap());
            assert!(error.to_string().contains(&expected_path));
            let failure = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
            assert_eq!(failure.code(), shared_types::remote_connect::RemoteConnectFailureCode::ResourceDirectoryUnavailable);
            assert!(
                matches!(&error, RemoteConnectError::ResourceDirectoryUnavailable { path } if *path == expected_path),
                "cleanup must not report the launch refusal again: {error:?}"
            );
            assert!(!fixture.root.path().join("serving").exists());
            assert!(!installed_resources(&fixture).join("sidecars").exists());
            if with_bundle {
                assert!(!fixture.runtime().exists());
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 6);
}

#[tokio::test]
async fn absent_package_stages_resources_into_the_per_user_directory() {
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    fs::remove_dir_all(fixture.root.path().join(PACKAGE_ROOT)).unwrap();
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
    assert_eq!(fs::read(installed.join("sidecars/virtiofsd")).unwrap(), SIDECAR_BYTES);
    assert_eq!(fs::read(staged_guest_resources(&fixture).join("kernel")).unwrap(), KERNEL_BYTES);
    assert!(!fixture.root.path().join(PACKAGE_ROOT).exists());
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn absent_package_launches_repository_daemon_and_cleans_up_without_resource_check() {
    let fixture = Fixture::new("normal", HELPER);
    fs::remove_dir_all(fixture.root.path().join(PACKAGE_ROOT)).unwrap();
    fs::write(fixture.root.path().join("apparmor-enabled"), b"Y\n").unwrap();
    let owner =
        prepare_and_launch(fixture.staged().await, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    owner.shutdown().await.unwrap();
    assert!(!fixture.root.path().join(PACKAGE_ROOT).exists());
    let commands = fs::read_to_string(fixture.root.path().join("commands")).unwrap();
    let (launches, others): (Vec<_>, Vec<_>) =
        commands.lines().partition(|command| command.contains(OWNED_LAUNCH));
    assert_eq!(launches.len(), 1);
    assert!(!others.is_empty());
    let checked: Vec<_> = others
        .iter()
        .filter(|command| RESOURCE_CHECK_MARKERS.iter().any(|marker| command.contains(marker)))
        .collect();
    assert!(checked.is_empty(), "cleanup ran a resource check: {checked:?}");
}

#[tokio::test]
async fn without_apparmor_sidecars_use_packaged_directory() {
    let mut checked = 0;
    for enabled in [None, Some("N\n")] {
        let fixture = Fixture::new("normal", HELPER);
        let resources = resource_fixture(fixture.root.path());
        provision_system_sidecars(&fixture, &resources);
        if let Some(enabled) = enabled {
            fs::write(fixture.root.path().join("apparmor-enabled"), enabled).unwrap();
        } else {
            fs::remove_file(fixture.root.path().join("apparmor-enabled")).unwrap();
        }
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
        let installed = system_sidecars(&fixture);
        for name in ["cloud-hypervisor", "virtiofsd"] {
            let sidecar = installed.join(name);
            assert_eq!(fs::read(&sidecar).unwrap(), SIDECAR_BYTES);
            assert_eq!(fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert!(installed.join("manifest.json").exists());
        assert!(!installed_resources(&fixture).join("sidecars").exists());
        owner.shutdown().await.unwrap();
        checked += 1;
    }
    assert!(checked > 0);
}

unsafe extern "C" {
    fn fcntl(fd: i32, operation: i32, ...) -> i32;
}

fn default_pipe_capacity() -> i32 {
    let mut child =
        Command::new("/bin/cat").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let input = child.stdin.take().unwrap();
    let capacity = unsafe { fcntl(input.as_raw_fd(), F_GETPIPE_SZ) };
    assert!(capacity > 0);
    drop(input);
    assert!(child.wait().unwrap().success());
    capacity
}

fn with_minimum_pipe(test_name: &str) -> bool {
    if std::env::var_os(PIPE_TEST_CHILD).is_some() {
        return false;
    }
    let root = tempfile::tempdir().unwrap();
    let library = root.path().join(PIPE_LIBRARY);
    let compiled = Command::new("cc")
        .args(["-shared", "-fPIC", PIPE_SOURCE, "-o"])
        .arg(&library)
        .status()
        .unwrap();
    assert!(compiled.success());
    let mut preload = library.into_os_string();
    if let Some(existing) = std::env::var_os("LD_PRELOAD") {
        preload.push(":");
        preload.push(existing);
    }
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(PIPE_TEST_CHILD, "1")
        .env("LD_PRELOAD", preload)
        .status()
        .unwrap();
    assert!(result.success());
    true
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
async fn progressing_bootstrap_frame_completes_through_ssh_after_thirty_seconds() {
    let fixture = Fixture::new("slow", HELPER);
    let staged = fixture.staged().await;
    let started = Instant::now();
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    assert!(started.elapsed() > PREVIOUS_PREPARATION_LIMIT);
    fixture.marker("serving").await;
    assert!(fixture.runtime().join("token").exists());
    assert_eq!(owner.shutdown().await.unwrap().code, Some(0));
    fixture.no_stage().await;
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
fn incomplete_writer(error: &RemoteConnectError) -> bool {
    match error {
        RemoteConnectError::Io {
            phase: RemoteConnectPhase::Preparation,
            operation: "frame_incomplete",
            source,
        } => source.kind() == std::io::ErrorKind::UnexpectedEof,
        RemoteConnectError::Io {
            phase: RemoteConnectPhase::Preparation,
            operation: "upload_stdin",
            source,
        } => source.kind() == std::io::ErrorKind::BrokenPipe,
        RemoteConnectError::CleanupFailed { primary, .. } => incomplete_writer(primary),
        RemoteConnectError::StagingCleanup { source, .. } => incomplete_writer(source),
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
async fn undelivered_success_joins_actual_owned_child_cleanup() {
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    fs::write(fixture.root.path().join("serve-cleanup-gate"), b"armed").unwrap();
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("serving").await;
    assert!(fixture.runtime().join("token").exists());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);
    let delivery = tokio::spawn(deliver_owned(sender, Ok(owner)));
    fixture.marker("cleanup-ready").await;
    assert!(!delivery.is_finished());
    assert!(fixture.runtime().join("token").exists());
    fs::write(fixture.root.path().join("release"), b"release").unwrap();
    delivery.await.unwrap().unwrap();
    fixture.marker("stopped").await;
    assert!(!fixture.runtime().exists());
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn undelivered_failure_retains_original_error() {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);
    assert!(matches!(
        deliver_owned(sender, Err(RemoteConnectError::Cancelled)).await,
        Err(RemoteConnectError::Cancelled)
    ));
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

#[tokio::test]
async fn incomplete_frame_is_rejected_and_missing_receipt_cannot_launch() {
    use shared_types::daemon_bootstrap::decode_bootstrap_frame;
    let frame = b"{\"schemaVersion\":1,\"sessionId\":";
    assert!(decode_bootstrap_frame(frame, env!("CARGO_PKG_VERSION")).is_err());
    let fixture = Fixture::new("normal", HELPER);
    let staged = fixture.staged().await;
    fs::write(fixture.root.path().join("shim-short-upload"), b"armed").unwrap();
    let result = prepare_and_launch(staged, fixture.config.intent.clone()).await;
    assert!(result.is_err());
    fixture.no_stage().await;
    assert!(!fixture.root.path().join("prepared").exists());
    assert!(!fixture.root.path().join("serving").exists());
}

#[tokio::test]
async fn bootstrap_uses_kernel_default_pipe_capacity() {
    let expected = default_pipe_capacity();
    let fixture = Fixture::new("pipe-default", HELPER);
    let staged = fixture.staged().await;
    let owner = prepare_and_launch(staged, fixture.config.intent.clone()).await.unwrap();
    fixture.marker("bootstrap-pipe-capacity").await;
    let actual: i32 = fs::read_to_string(fixture.root.path().join("bootstrap-pipe-capacity"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(actual, expected);
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn early_receipt_arrives_while_production_bootstrap_writer_is_incomplete() {
    if with_minimum_pipe("early_receipt_arrives_while_production_bootstrap_writer_is_incomplete") {
        return;
    }
    let fixture = Fixture::new("early", HELPER);
    let staged = fixture.staged().await;
    let result = prepare_and_launch(staged, fixture.config.intent.clone()).await;
    fixture.marker("early-receipt").await;
    let error = match result {
        Ok(_) => panic!("early receipt launched before the bootstrap writer completed"),
        Err(error) => error,
    };
    assert!(incomplete_writer(&error), "{error:?}");
    fixture.no_stage().await;
    assert!(!fixture.root.path().join("serving").exists());
    assert!(fixture.runtime().join("token").exists());
}

async fn stage_directly(fixture: &Fixture, resources: &Path) -> Result<(), RemoteConnectError> {
    stage_observed(fixture, resources, None).await
}

async fn stage_observed(
    fixture: &Fixture,
    resources: &Path,
    observer: Option<&ResourceStagedObserver>,
) -> Result<(), RemoteConnectError> {
    provision_installed_daemon_directory(fixture);
    let bundle = VerifiedResourceBundle::open(resources, resource_target()).unwrap();
    let consent = resource_token(fixture, &bundle);
    let capabilities = discover_ssh_host(&fixture.config, &consent).await.unwrap();
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(
            &fixture.root.path().join("bundle"),
            resource_target(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap(),
    );
    stage_remote_resources(
        fixture.config.clone(),
        capabilities,
        artifact,
        bundle,
        &consent,
        observer,
    )
    .await
}

fn script_count(fixture: &Fixture, header: &str) -> usize {
    fs::read_to_string(fixture.root.path().join("commands"))
        .unwrap()
        .lines()
        .filter(|line| *line == header)
        .count()
}

#[tokio::test]
async fn second_staging_with_matching_digests_uploads_nothing() {
    reset_direct_app_data();
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    fs::remove_dir_all(fixture.root.path().join(PACKAGE_ROOT)).unwrap();
    stage_directly(&fixture, &resources).await.unwrap();
    assert_eq!(script_count(&fixture, UPLOAD_SCRIPT_HEADER), BUNDLE_FILE_COUNT);
    assert_eq!(script_count(&fixture, PROBE_SCRIPT_HEADER), BUNDLE_FILE_COUNT);
    stage_directly(&fixture, &resources).await.unwrap();
    assert_eq!(script_count(&fixture, UPLOAD_SCRIPT_HEADER), BUNDLE_FILE_COUNT);
    assert_eq!(script_count(&fixture, PROBE_SCRIPT_HEADER), 2 * BUNDLE_FILE_COUNT);
    assert_eq!(
        fs::read(direct_app_data().join("guest-image").join("kernel")).unwrap(),
        KERNEL_BYTES
    );
}

#[tokio::test]
async fn installed_package_wins_over_the_staged_directory() {
    reset_direct_app_data();
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    provision_system_sidecars(&fixture, &resources);
    stage_directly(&fixture, &resources).await.unwrap();
    assert_eq!(script_count(&fixture, UPLOAD_SCRIPT_HEADER), GUEST_IMAGE_FILE_COUNT);
    assert!(!installed_resources(&fixture).join("sidecars").exists());
    assert_eq!(
        fs::read(direct_app_data().join("guest-image").join("kernel")).unwrap(),
        KERNEL_BYTES
    );
}

#[tokio::test]
async fn staging_uploads_stay_within_the_concurrency_limit() {
    reset_direct_app_data();
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    fs::remove_dir_all(fixture.root.path().join(PACKAGE_ROOT)).unwrap();
    provision_installed_daemon_directory(&fixture);
    let bundle = VerifiedResourceBundle::open(&resources, resource_target()).unwrap();
    let consent = resource_token(&fixture, &bundle);
    let capabilities = discover_ssh_host(&fixture.config, &consent).await.unwrap();
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(
            &fixture.root.path().join("bundle"),
            resource_target(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap(),
    );
    fs::write(fixture.root.path().join("shim-concurrency-log"), b"").unwrap();
    stage_remote_resources(fixture.config.clone(), capabilities, artifact, bundle, &consent, None)
        .await
        .unwrap();
    let events = fs::read_to_string(fixture.root.path().join("concurrency")).unwrap();
    let (mut running, mut peak, mut starts) = (0_usize, 0_usize, 0_usize);
    for event in events.lines() {
        match event {
            "start" => {
                running += 1;
                starts += 1;
                peak = peak.max(running);
            }
            "end" => running -= 1,
            other => panic!("unexpected concurrency event {other}"),
        }
    }
    assert_eq!(starts, 2 * BUNDLE_FILE_COUNT);
    assert_eq!(running, 0);
    assert!(peak > 1, "uploads never overlapped");
    assert!(peak <= STAGING_UPLOAD_CONCURRENCY, "peak {peak} exceeds the limit");
}

#[tokio::test]
async fn staging_reports_monotonic_progress_ending_at_staged_equal_to_total() {
    reset_direct_app_data();
    let fixture = Fixture::new("normal", HELPER);
    let resources = resource_fixture(fixture.root.path());
    fs::remove_dir_all(fixture.root.path().join(PACKAGE_ROOT)).unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let writer = Arc::clone(&recorded);
    let observer: ResourceStagedObserver =
        Arc::new(move |files| writer.lock().unwrap().push(files));
    stage_observed(&fixture, &resources, Some(&observer)).await.unwrap();

    let reported = recorded.lock().unwrap().clone();
    let total = script_count(&fixture, PROBE_SCRIPT_HEADER);
    assert_eq!(total, BUNDLE_FILE_COUNT);
    let total = u32::try_from(total).unwrap();
    let expected: Vec<StagedFiles> =
        (0..=total).map(|staged| StagedFiles { staged, total }).collect();
    assert_eq!(reported, expected);
    assert!(reported.windows(2).all(|pair| pair[0].staged < pair[1].staged));
    let last = reported.last().unwrap();
    assert_eq!(last.staged, last.total);
}
