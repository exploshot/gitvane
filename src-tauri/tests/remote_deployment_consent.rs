#![cfg(unix)]
use gitvane_core::agent_run_setup::resolve_gui_resource_directory;
use gitvane_core::remote_connections::{RemoteTransportConfig, provision_remote_resources};
use gitvane_core::remote_consent::ConsentPreviewFailure;
use ngg::error::{IpcError, IpcErrorCode};
use ngg::remote_consent::{DeploymentConsentService, preview_error};
use providers_remote::{
    DaemonDeploymentConsent, TransportLimits, VerifiedDaemonArtifact, verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_errors::{DaemonArtifactProtocolMismatch, Error, RemoteConnectError};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::{REMOTE_CONNECT_SCHEMA_VERSION, decode_remote_connect_intent};
use shared_types::remote_consent::{
    REMOTE_CONSENT_STAGING_PATH, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
    ResourceBundleStatus,
};
use shared_types::remote_protocol::{ProtocolText, REMOTE_PROTOCOL_VERSION};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

const HOST: &str = "deploy-consent.example.test";
const OTHER_HOST: &str = "never-approved.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const STALE_PROTOCOL_VERSION: u16 = REMOTE_PROTOCOL_VERSION + 1;
const LINUX_HOST_UID: u32 = 1000;
const LINUX_HOST_RUNTIME_ROOT: &str = "/tmp";

fn host_target() -> DaemonArtifactTarget {
    match std::env::consts::ARCH {
        "aarch64" => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        _ => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    }
}

fn bundle(root: &Path, name: &str, body: &str) -> Arc<VerifiedDaemonArtifact> {
    let directory = root.join(name);
    fs::create_dir(&directory).unwrap();
    let image = format!("#!/bin/sh\nexit 0\n# {body}\n");
    fs::write(directory.join("gitvane-daemon"), &image).unwrap();
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "product": "gitvane-daemon",
        "binaryVersion": env!("CARGO_PKG_VERSION"),
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": host_target(),
        "byteLength": image.len(),
        "sha256": format!("{:x}", Sha256::digest(image.as_bytes())),
    });
    fs::write(directory.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    Arc::new(
        verify_daemon_artifact_bundle(&directory, host_target(), env!("CARGO_PKG_VERSION"))
            .unwrap(),
    )
}

fn target(host: &str) -> RemoteDeploymentTarget {
    RemoteDeploymentTarget::new(host.to_owned(), Some(USER.to_owned()), PORT)
        .unwrap_or_else(|error| panic!("consent target rejected: {error}"))
}

struct Harness {
    _root: tempfile::TempDir,
    database: Arc<store::SqlStore>,
    service: Arc<DeploymentConsentService>,
    digest_a: Arc<VerifiedDaemonArtifact>,
    digest_b: Arc<VerifiedDaemonArtifact>,
    ssh_binary: std::path::PathBuf,
}

fn harness() -> Harness {
    let root = tempfile::tempdir().unwrap();
    let digest_a = bundle(root.path(), "bundle-a", "digest a");
    let digest_b = bundle(root.path(), "bundle-b", "digest b");
    assert_ne!(
        digest_a.manifest().sha256(),
        digest_b.manifest().sha256(),
        "the harness must offer two distinct artifact digests"
    );
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let ssh_binary = root.path().join("ssh");
    let artifact_target = host_target();
    fs::write(
        &ssh_binary,
        format!(
            "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname %s\\nuser %s\\nport %s\\n' '{HOST}' '{USER}' '{PORT}'; exit 0; fi\nprintf 'GITVANE_HOST_V2\\n{}\\n{}\\n{LINUX_HOST_UID}\\n/home/operator\\n{LINUX_HOST_RUNTIME_ROOT}/gv-{LINUX_HOST_UID}\\n'\n",
            artifact_target.os(),
            artifact_target.arch(),
        ),
    )
    .unwrap();
    fs::set_permissions(&ssh_binary, fs::Permissions::from_mode(0o700)).unwrap();
    let service = Arc::new(DeploymentConsentService::new(
        Arc::clone(&database),
        vec![Arc::clone(&digest_a)],
        None,
        store::DurableGrantee::Gui,
    ));
    Harness { _root: root, database, service, digest_a, digest_b, ssh_binary }
}

fn request_for(
    host: &str,
    artifact: &Arc<VerifiedDaemonArtifact>,
) -> RemoteDeploymentConsentRequest {
    providers_remote::daemon_deployment_consent_request(
        target(host),
        std::slice::from_ref(artifact),
    )
    .unwrap_or_else(|error| panic!("consent request rejected: {error}"))
}

fn record(harness: &Harness) -> shared_types::remote_consent::RemoteDeploymentConsentGrant {
    store::record_remote_deployment_consent(
        harness.database.as_ref(),
        store::DurableGrantee::Gui,
        &request_for(HOST, &harness.digest_a),
    )
    .unwrap()
}

#[test]
fn authorize_refuses_when_no_consent_is_recorded_for_the_host() {
    let harness = harness();
    let request = request_for(HOST, &harness.digest_a);
    match harness.service.authorize(&request) {
        Err(RemoteConnectError::ConsentMissing) => {}
        Err(other) => panic!("an unapproved host must refuse with ConsentMissing, got {other}"),
        Ok(_) => panic!("an unapproved host must never be authorized"),
    }
}

#[test]
fn grant_without_preview_refuses_a_valid_artifact_catalog() {
    let harness = harness();
    let request = request_for(HOST, &harness.digest_a);
    assert!(matches!(
        harness.service.grant(request.clone()),
        Err(shared_errors::Error::Validation { .. })
    ));
    assert!(matches!(harness.service.evaluate(&request), Err(RemoteConnectError::ConsentMissing)));
}

#[test]
fn recorded_consent_authorizes_exactly_the_recorded_host_and_digest() {
    let harness = harness();
    let grant = record(&harness);
    assert_eq!(grant.host, HOST);
    assert_eq!(grant.user.as_deref(), Some(USER));
    assert_eq!(grant.port, PORT);
    assert_eq!(grant.artifacts.len(), 1);
    assert_eq!(grant.artifacts[0].sha256, harness.digest_a.manifest().sha256());
    assert!(
        grant.granted_at_unix_seconds > 0,
        "the grant must record when it was given, got {}",
        grant.granted_at_unix_seconds
    );

    let approved = request_for(HOST, &harness.digest_a);
    harness
        .service
        .authorize(&approved)
        .unwrap_or_else(|error| panic!("the recorded digest must be authorized, got {error}"));

    let elsewhere = request_for(OTHER_HOST, &harness.digest_a);
    match harness.service.authorize(&elsewhere) {
        Err(RemoteConnectError::ConsentMissing) => {}
        Err(other) => panic!("a different host must refuse with ConsentMissing, got {other}"),
        Ok(_) => panic!("consent for {HOST} must never authorize {OTHER_HOST}"),
    }
}

#[test]
fn consent_for_digest_a_refuses_a_connect_offering_digest_b() {
    let harness = harness();
    record(&harness);
    let other_build = request_for(HOST, &harness.digest_b);
    match harness.service.authorize(&other_build) {
        Err(RemoteConnectError::ConsentArtifactUnapproved) => {}
        Err(other) => {
            panic!("a new daemon build must refuse with ConsentArtifactUnapproved, got {other}")
        }
        Ok(_) => panic!(
            "consent for {} must never authorize {}",
            harness.digest_a.manifest().sha256(),
            harness.digest_b.manifest().sha256()
        ),
    }
}

#[test]
fn revoking_consent_makes_the_next_authorization_refuse_again() {
    let harness = harness();
    record(&harness);
    let request = request_for(HOST, &harness.digest_a);
    harness
        .service
        .authorize(&request)
        .unwrap_or_else(|error| panic!("the recorded digest must be authorized, got {error}"));

    let removed = harness
        .service
        .revoke(&target(HOST))
        .unwrap_or_else(|error| panic!("revoking consent failed: {error}"));
    assert!(removed, "revoking a recorded grant must report the removal");

    match harness.service.authorize(&request) {
        Err(RemoteConnectError::ConsentMissing) => {}
        Err(other) => panic!("a revoked host must refuse with ConsentMissing, got {other}"),
        Ok(_) => panic!("a revoked host must never be authorized"),
    }

    let listed = harness.service.list().unwrap_or_else(|error| panic!("listing failed: {error}"));
    assert_eq!(listed.unreadable_count, 0);
}

#[test]
fn the_modal_request_states_the_destination_the_digest_and_the_remote_path() {
    let harness = harness();
    let request = harness
        .service
        .request(target(HOST), &harness.ssh_binary)
        .unwrap_or_else(|error| panic!("building the consent request failed: {error:?}"));
    assert_eq!(request.host(), HOST);
    assert_eq!(request.user(), Some(USER));
    assert_eq!(request.port(), PORT);
    assert_eq!(request.remote_staging_path(), REMOTE_CONSENT_STAGING_PATH);
    let population = request.artifacts().len();
    assert_eq!(
        population, 1,
        "the request must enumerate every deployable artifact, saw {population}"
    );
    assert_eq!(request.artifacts()[0].sha256, harness.digest_a.manifest().sha256());
}

#[test]
fn a_build_that_ships_no_artifact_cannot_produce_a_consent_request() {
    let root = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let service =
        DeploymentConsentService::new(database, Vec::new(), None, store::DurableGrantee::Gui);
    match service.request(target(HOST), Path::new("/nonexistent-ssh")) {
        Err(gitvane_core::remote_consent::ConsentPreviewFailure::Operation(
            shared_errors::Error::RemoteDaemonArtifactUnavailable { search: Default::default() },
        )) => {}
        Err(other) => panic!("an empty artifact catalog must refuse, got {other:?}"),
        Ok(request) => panic!(
            "an empty artifact catalog must never yield a consent request, got {} artifacts",
            request.artifacts().len()
        ),
    }
}

#[tokio::test]
async fn unresolved_resource_directory_keeps_consent_and_transport_available() {
    let source = include_str!("../src/main.rs");
    let registration = source
        .split_once("fn register_remote_transport(")
        .expect("remote transport registration")
        .1
        .split_once("fn register_services(")
        .expect("remote transport registration body")
        .0;
    let registration: String =
        registration.chars().filter(|character| !character.is_whitespace()).collect();
    assert_eq!(registration.matches("app.path().resource_dir()").count(), 1);
    assert!(registration.contains(
        "gitvane_core::agent_run_setup::resolve_gui_resource_directory(app.path().resource_dir(),gitvane_core::agent_run_setup::discover_daemon_resource_directory,)"
    ));
    assert!(registration.contains("eprintln!(\"{REMOTE_RESOURCE_DIR_UNAVAILABLE}:{error}\")"));
    assert!(
        registration.contains("gitvane_core::remote_connections::consented_release_transport(")
    );
    assert!(registration.contains("resource_dir,grantee:store::DurableGrantee::Gui,"));

    let core_source = include_str!("../../crates/gitvane-core/src/remote_connections.rs");
    let release_transport = core_source
        .split_once("pub fn consented_release_transport(")
        .expect("core release transport")
        .1
        .split_once("pub fn consented_transport(")
        .expect("core release transport body")
        .0;
    let release_transport: String =
        release_transport.chars().filter(|character| !character.is_whitespace()).collect();
    assert!(release_transport.contains("consented_transport(ConsentedTransportInputs{"));
    assert!(release_transport.contains("client_version:ProtocolText::try_from("));

    let resolution = resolve_gui_resource_directory(
        Err::<std::path::PathBuf, _>(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "unknown path",
        )),
        || Ok(None),
    );
    assert!(
        matches!(&resolution, Err(shared_errors::Error::Ipc { detail }) if detail == "unknown path")
    );
    let resource_dir = resolution.ok();
    assert!(resource_dir.is_none());

    let harness = harness();
    let known_hosts = harness._root.path().join("known_hosts");
    fs::write(&known_hosts, b"populated fixture host key\n").unwrap();
    let service = Arc::new(DeploymentConsentService::new(
        Arc::clone(&harness.database),
        vec![Arc::clone(&harness.digest_a)],
        resource_dir.clone(),
        store::DurableGrantee::Gui,
    ));
    let preview = service
        .preview_resources(target(HOST), harness.ssh_binary.clone(), known_hosts.clone())
        .await
        .unwrap();
    assert_eq!(preview.resource_bundle_status(), ResourceBundleStatus::Missing);

    let intent = decode_remote_connect_intent(
        &serde_json::to_vec(&serde_json::json!({
            "schemaVersion": REMOTE_CONNECT_SCHEMA_VERSION,
            "host": HOST,
            "user": USER,
            "port": PORT,
            "repository": {"label": "Fixture", "path": "/home/operator/repository"},
        }))
        .unwrap(),
    )
    .unwrap();
    let config = RemoteTransportConfig {
        known_hosts,
        artifacts: vec![Arc::clone(&harness.digest_a)],
        rejected_artifacts: Vec::new(),
        artifact_search: Default::default(),
        resource_dir,
        client_version: ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned()).unwrap(),
        limits: TransportLimits::default(),
        consent: service,
    };
    let status = provision_remote_resources(&config, &intent, &target(HOST), None).await.unwrap();
    assert_eq!(status, ResourceBundleStatus::Missing);
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn debug_remote_resource_directory_uses_explicit_discovery_after_bundle_lookup_fails() {
    let directory = tempfile::tempdir().unwrap();
    let resources = directory.path().join("resources");
    fs::create_dir(&resources).unwrap();
    let resolved =
        resolve_gui_resource_directory(Err::<std::path::PathBuf, _>("unknown path"), || {
            Ok(Some(resources.clone()))
        })
        .unwrap();
    assert_eq!(resolved, resources);
}

#[cfg(not(all(target_os = "macos", debug_assertions)))]
#[test]
fn release_remote_resource_directory_never_discovers_debug_directory() {
    let directory = tempfile::tempdir().unwrap();
    let discovered = std::cell::Cell::new(false);
    let resolution =
        resolve_gui_resource_directory(Err::<std::path::PathBuf, _>("unknown path"), || {
            discovered.set(true);
            Ok(Some(directory.path().to_path_buf()))
        });
    assert!(matches!(resolution, Err(shared_errors::Error::Ipc { .. })));
    assert!(!discovered.get());
}
fn remote_connect_json(error: &IpcError) -> serde_json::Value {
    serde_json::to_value(error.remote_connect.as_ref().unwrap()).unwrap()
}
#[test]
fn preview_error_maps_a_rejected_artifact_to_the_incompatible_ipc_code_with_its_target() {
    let mismatch = DaemonArtifactProtocolMismatch {
        found: STALE_PROTOCOL_VERSION,
        expected: REMOTE_PROTOCOL_VERSION,
    };
    let target = host_target();
    let operation =
        preview_error(ConsentPreviewFailure::Operation(Error::RemoteDaemonArtifactIncompatible {
            target: target.as_str().to_owned(),
            protocol_mismatch: Some(mismatch),
        }));
    let discovery = preview_error(ConsentPreviewFailure::Discovery(RemoteConnectError::Protocol(
        Error::RemoteDaemonArtifactIncompatible {
            target: target.as_str().to_owned(),
            protocol_mismatch: Some(mismatch),
        },
    )));
    assert_eq!(operation, discovery);
    assert_eq!(operation.code, IpcErrorCode::RemoteDaemonArtifactIncompatible);
    let failure = remote_connect_json(&operation);
    assert_eq!(failure["code"], "artifactIncompatible");
    assert_eq!(failure["artifactTarget"], target.as_str());
    assert_eq!(failure["serverVersion"], STALE_PROTOCOL_VERSION);
    assert_eq!(failure["clientVersion"], REMOTE_PROTOCOL_VERSION);
}
#[test]
fn preview_error_maps_a_missing_artifact_to_the_unavailable_ipc_code() {
    let error =
        preview_error(ConsentPreviewFailure::Operation(Error::RemoteDaemonArtifactUnavailable {
            search: Default::default(),
        }));
    assert_eq!(error.code, IpcErrorCode::RemoteDaemonArtifactUnavailable);
    assert_eq!(remote_connect_json(&error)["code"], "artifactUnavailable");
}
#[test]
fn preview_error_leaves_other_failures_without_remote_connect_detail() {
    let operation = preview_error(ConsentPreviewFailure::Operation(Error::Validation {
        reason: "preview refused".to_owned(),
    }));
    assert_eq!(
        operation,
        IpcError::from(Error::Validation { reason: "preview refused".to_owned() })
    );
    assert!(operation.remote_connect.is_none());
    let discovery =
        preview_error(ConsentPreviewFailure::Discovery(RemoteConnectError::UnsupportedHost));
    assert_eq!(remote_connect_json(&discovery)["code"], "unsupportedHost");
}
