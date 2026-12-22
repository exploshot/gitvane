#![cfg(any(target_os = "linux", target_os = "macos"))]

use gitvane_core::remote_connections::RemoteTransportConfig;
use gitvane_core::remote_consent::{ConsentPreviewFailure, DeploymentConsentService};
use providers_remote::{
    DaemonDeploymentConsent, RejectedDaemonArtifact, TransportLimits, VerifiedDaemonArtifact,
    verify_daemon_artifact_bundle,
};
use shared_errors::{Error, RemoteConnectError};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::{
    RemoteConsentResource, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
    ResourceBundleStatus,
};
use shared_types::remote_protocol::{ProtocolText, REMOTE_PROTOCOL_VERSION};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::DurableGrantee;

const HOST: &str = "consent.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const FIRST_BODY: &str = "first daemon build";
const SECOND_BODY: &str = "second daemon build";
const PREVIEW_EXPIRATION: std::time::Duration = std::time::Duration::from_secs(300);
const KERNEL_BYTES: &[u8] = b"fixture kernel";
const ROOTFS_BYTES: &[u8] = b"fixture rootfs";
const SIDECAR_BYTES: &[u8] = b"#!/bin/sh\nexit 0\n";
const LINUX_RESOURCE_COUNT: usize = 6;
const MACOS_RESOURCE_COUNT: usize = 3;
const CLIENT_VERSION: &str = "fixture";

fn digest(bytes: &[u8]) -> String {
    openssl::sha::sha256(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn verified_resources(root: &Path) -> PathBuf {
    let resources = root.join("verified-resources");
    let guest = resources.join("guest-image");
    let sidecars = resources.join("sidecars");
    fs::create_dir_all(&guest).unwrap();
    fs::create_dir_all(&sidecars).unwrap();
    let arch = format!("{}-linux", host_target().arch());
    fs::write(guest.join("kernel"), KERNEL_BYTES).unwrap();
    fs::write(guest.join("rootfs.squashfs"), ROOTFS_BYTES).unwrap();
    let manifest = serde_json::json!({
        "arch": arch.clone(),
        "kernelSha256": digest(KERNEL_BYTES),
        "kernelBytes": KERNEL_BYTES.len(),
        "rootfsSha256": digest(ROOTFS_BYTES),
        "rootfsUncompressedBytes": ROOTFS_BYTES.len(),
        "rootfsShippedBytes": ROOTFS_BYTES.len(),
        "format": "squashfs",
        "layers": [
            {"name":"codex","version":"1","sha256":digest(ROOTFS_BYTES),"uncompressedBytes":ROOTFS_BYTES.len(),"shippedBytes":ROOTFS_BYTES.len(),"mountPoint":"/run/gitvane/layers/codex","device":"/dev/vdc","format":"squashfs"},
            {"name":"claude-code","version":"1","sha256":digest(ROOTFS_BYTES),"uncompressedBytes":ROOTFS_BYTES.len(),"shippedBytes":ROOTFS_BYTES.len(),"mountPoint":"/run/gitvane/layers/claude-code","device":"/dev/vdd","format":"squashfs"},
            {"name":"rust-toolchain","version":"1","sha256":digest(ROOTFS_BYTES),"uncompressedBytes":ROOTFS_BYTES.len(),"shippedBytes":ROOTFS_BYTES.len(),"mountPoint":"/run/gitvane/layers/rust-toolchain","device":"/dev/vde","format":"squashfs"}
        ],
    });
    fs::write(guest.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    for name in ["cloud-hypervisor", "virtiofsd"] {
        fs::write(sidecars.join(name), SIDECAR_BYTES).unwrap();
    }
    let sidecar_manifest = serde_json::json!({
        "schemaVersion": 1,
        "arch": arch,
        "binaries": [
            {"name":"cloud-hypervisor","version":"1.0.0","byteLength":SIDECAR_BYTES.len(),"sha256":digest(SIDECAR_BYTES)},
            {"name":"virtiofsd","version":"1.0.0","byteLength":SIDECAR_BYTES.len(),"sha256":digest(SIDECAR_BYTES)}
        ]
    });
    fs::write(sidecars.join("manifest.json"), serde_json::to_vec(&sidecar_manifest).unwrap())
        .unwrap();
    providers_remote::register_resource_bundle_test_pin(&resources).unwrap();
    resources
}

fn host_target() -> DaemonArtifactTarget {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => DaemonArtifactTarget::Aarch64AppleDarwin,
        (_, "aarch64") => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        _ => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    }
}

fn artifact(root: &Path, name: &str, body: &str) -> Arc<VerifiedDaemonArtifact> {
    artifact_for_target(root, name, body, host_target())
}

fn artifact_for_target(
    root: &Path,
    name: &str,
    body: &str,
    target: DaemonArtifactTarget,
) -> Arc<VerifiedDaemonArtifact> {
    let directory = root.join(name);
    fs::create_dir(&directory).unwrap();
    let image = format!("#!/bin/sh\nexit 0\n{body}\n");
    fs::write(directory.join("gitvane-daemon"), &image).unwrap();
    let digest = openssl::sha::sha256(image.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "product": "gitvane-daemon",
        "binaryVersion": env!("CARGO_PKG_VERSION"),
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": target,
        "byteLength": image.len(),
        "sha256": digest,
    });
    fs::write(directory.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    Arc::new(verify_daemon_artifact_bundle(&directory, target, env!("CARGO_PKG_VERSION")).unwrap())
}

fn target() -> RemoteDeploymentTarget {
    RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap()
}

struct Fixture {
    _root: tempfile::TempDir,
    database: Arc<store::SqlStore>,
    first_artifact: Arc<VerifiedDaemonArtifact>,
    second_artifact: Arc<VerifiedDaemonArtifact>,
    ssh_binary: PathBuf,
    known_hosts: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
        let first_artifact = artifact(root.path(), "first", FIRST_BODY);
        let second_artifact = artifact(root.path(), "second", SECOND_BODY);
        assert_ne!(first_artifact.manifest().sha256(), second_artifact.manifest().sha256());
        let target = host_target();
        let (uid, runtime_root) =
            if cfg!(target_os = "macos") { (501, "/private/tmp") } else { (1000, "/tmp") };
        let ssh_binary = root.path().join("ssh");
        fs::write(
            &ssh_binary,
            format!(
                "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname %s\\nuser %s\\nport %s\\n' '{HOST}' '{USER}' '{PORT}'; exit 0; fi\nprintf 'GITVANE_HOST_V2\\n{}\\n{}\\n{uid}\\n/home/operator\\n{runtime_root}/gv-{uid}\\n'\n",
                target.os(),
                target.arch(),
            ),
        )
        .unwrap();
        fs::set_permissions(&ssh_binary, fs::Permissions::from_mode(0o700)).unwrap();
        let known_hosts = root.path().join("known_hosts");
        fs::write(&known_hosts, b"populated fixture host key\n").unwrap();
        Self { _root: root, database, first_artifact, second_artifact, ssh_binary, known_hosts }
    }

    fn service(
        &self,
        grantee: DurableGrantee,
        artifact: &Arc<VerifiedDaemonArtifact>,
    ) -> DeploymentConsentService {
        self.service_with_resources(grantee, artifact, None)
    }

    fn service_with_resources(
        &self,
        grantee: DurableGrantee,
        artifact: &Arc<VerifiedDaemonArtifact>,
        resource_dir: Option<PathBuf>,
    ) -> DeploymentConsentService {
        DeploymentConsentService::new(
            Arc::clone(&self.database),
            vec![Arc::clone(artifact)],
            resource_dir,
            grantee,
        )
    }

    fn rejecting_service(
        &self,
        artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
        rejected: Vec<RejectedDaemonArtifact>,
    ) -> DeploymentConsentService {
        DeploymentConsentService::new(
            Arc::clone(&self.database),
            artifacts,
            None,
            DurableGrantee::Gui,
        )
        .with_rejected_artifacts(rejected)
    }

    async fn preview(&self, service: &DeploymentConsentService) -> RemoteDeploymentConsentRequest {
        service.preview(target(), self.ssh_binary.clone(), self.known_hosts.clone()).await.unwrap()
    }
}

#[tokio::test]
async fn preview_requires_exact_approval_and_consumes_it() {
    let fixture = Fixture::new();
    let service = fixture.service(DurableGrantee::Gui, &fixture.first_artifact);
    let preview = fixture.preview(&service).await;
    assert_eq!(preview.resource_bundle_status(), ResourceBundleStatus::Missing);
    assert!(preview.resources().is_empty());
    let other = providers_remote::daemon_deployment_consent_request(
        target(),
        std::slice::from_ref(&fixture.second_artifact),
    )
    .unwrap();
    assert!(matches!(service.grant(other), Err(Error::Validation { .. })));
    assert!(matches!(service.evaluate(&preview), Err(RemoteConnectError::ConsentMissing)));
    let grant = service.grant(preview.clone()).unwrap();
    assert!(grant.authorizes(&preview));
    assert!(service.evaluate(&preview).is_ok());
    assert!(matches!(service.grant(preview), Err(Error::Validation { .. })));
    assert_eq!(service.list().unwrap().grants.len(), 1);
}

#[tokio::test]
async fn tampered_resource_bundle_reports_failure_and_grants_daemon_only_deployment() {
    let fixture = Fixture::new();
    let resource_dir = fixture._root.path().join("tampered-resources");
    let guest_dir = resource_dir.join("guest-image");
    fs::create_dir_all(&guest_dir).unwrap();
    fs::write(guest_dir.join("manifest.json"), b"tampered manifest").unwrap();
    let service = fixture.service_with_resources(
        DurableGrantee::Gui,
        &fixture.first_artifact,
        Some(resource_dir),
    );
    let preview = fixture.preview(&service).await;
    assert_eq!(preview.resource_bundle_status(), ResourceBundleStatus::FailedVerification);
    assert!(preview.resources().is_empty());
    let grant = service.grant(preview.clone()).unwrap();
    assert!(grant.authorizes(&preview));
    assert!(service.evaluate(&preview).is_ok());
}

#[tokio::test]
async fn resource_staging_requires_a_fresh_resource_preview_and_grant() {
    let fixture = Fixture::new();
    let resources = verified_resources(fixture._root.path());
    let service = fixture.service_with_resources(
        DurableGrantee::Gui,
        &fixture.first_artifact,
        Some(resources),
    );
    let daemon_preview = fixture.preview(&service).await;
    service.grant(daemon_preview.clone()).unwrap();
    let resource_preview = service
        .preview_resources(target(), fixture.ssh_binary.clone(), fixture.known_hosts.clone())
        .await
        .unwrap();
    assert_eq!(resource_preview.resource_bundle_status(), ResourceBundleStatus::Available);
    assert_eq!(
        resource_preview.resources().len(),
        if cfg!(target_os = "linux") { LINUX_RESOURCE_COUNT } else { MACOS_RESOURCE_COUNT }
    );
    assert!(matches!(
        service.evaluate(&resource_preview),
        Err(RemoteConnectError::ConsentArtifactUnapproved)
    ));
    service.grant(resource_preview.clone()).unwrap();
    assert!(service.evaluate(&resource_preview).is_ok());
    assert!(service.evaluate(&daemon_preview).is_ok());
}

#[tokio::test]
async fn daemon_only_grant_does_not_authorize_later_guest_staging() {
    let fixture = Fixture::new();
    let service = fixture.service(DurableGrantee::Gui, &fixture.first_artifact);
    let preview = fixture.preview(&service).await;
    let grant = service.grant(preview.clone()).unwrap();
    let staged = preview
        .with_resources(vec![RemoteConsentResource {
            path: "guest-image/kernel".to_owned(),
            sha256: fixture.first_artifact.manifest().sha256().to_owned(),
            byte_length: fixture.first_artifact.manifest().byte_length(),
        }])
        .unwrap();
    assert!(!grant.authorizes(&staged));
    assert!(matches!(
        service.evaluate(&staged),
        Err(RemoteConnectError::ConsentArtifactUnapproved)
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn expired_preview_cannot_be_granted() {
    let fixture = Fixture::new();
    let service = fixture.service(DurableGrantee::Gui, &fixture.first_artifact);
    let preview = fixture.preview(&service).await;
    tokio::time::pause();
    tokio::time::advance(PREVIEW_EXPIRATION).await;
    assert!(matches!(service.grant(preview.clone()), Err(Error::Validation { .. })));
    assert!(matches!(service.evaluate(&preview), Err(RemoteConnectError::ConsentMissing)));
}

#[tokio::test]
async fn revalidated_grant_works_across_service_instances_and_is_scoped_to_grantee() {
    let fixture = Fixture::new();
    let preparation = fixture.service(DurableGrantee::Cli, &fixture.first_artifact);
    let approved = fixture.preview(&preparation).await;
    let grant_service = fixture.service(DurableGrantee::Cli, &fixture.first_artifact);
    let grant = grant_service
        .grant_revalidated(
            approved.clone(),
            target(),
            fixture.ssh_binary.clone(),
            fixture.known_hosts.clone(),
        )
        .await
        .unwrap();
    assert!(grant.authorizes(&approved));
    assert_eq!(grant_service.list().unwrap().grants.len(), 1);
    let gui = fixture.service(DurableGrantee::Gui, &fixture.first_artifact);
    assert_eq!(gui.list().unwrap().grants.len(), 0);
    assert!(matches!(gui.evaluate(&approved), Err(RemoteConnectError::ConsentMissing)));
    assert!(grant_service.revoke(&target()).unwrap());
    assert_eq!(grant_service.list().unwrap().grants.len(), 0);
    assert!(matches!(grant_service.evaluate(&approved), Err(RemoteConnectError::ConsentMissing)));
}

#[tokio::test]
async fn revalidated_grant_refuses_changed_artifact_without_recording_it() {
    let fixture = Fixture::new();
    let preparation = fixture.service(DurableGrantee::Cli, &fixture.first_artifact);
    let approved = fixture.preview(&preparation).await;
    let changed = fixture.service(DurableGrantee::Cli, &fixture.second_artifact);
    let result = changed
        .grant_revalidated(
            approved,
            target(),
            fixture.ssh_binary.clone(),
            fixture.known_hosts.clone(),
        )
        .await;
    assert!(matches!(result, Err(ConsentPreviewFailure::Operation(Error::Validation { .. }))));
    assert_eq!(changed.list().unwrap().grants.len(), 0);
}

#[tokio::test]
async fn transport_config_with_unusable_known_hosts_refuses_to_resolve() {
    let fixture = Fixture::new();
    let config = RemoteTransportConfig {
        known_hosts: Err("known_hosts is a symlink".to_owned()),
        artifacts: vec![Arc::clone(&fixture.first_artifact)],
        rejected_artifacts: Vec::new(),
        artifact_search: Default::default(),
        resource_dir: None,
        client_version: ProtocolText::try_from(CLIENT_VERSION.to_owned()).unwrap(),
        limits: TransportLimits::default(),
        consent: Arc::new(fixture.rejecting_service(Vec::new(), Vec::new())),
    };
    let refusal = config.resolve().err().unwrap();
    assert_eq!(
        refusal.typed_code_class(),
        ("ssh_directory", shared_errors::ErrorClass::Unavailable)
    );
}

#[tokio::test]
async fn a_withdrawn_consent_stops_a_connected_session_from_starting_agents() {
    let fixture = Fixture::new();
    let service = fixture.service(DurableGrantee::Gui, &fixture.first_artifact);
    let preview = fixture.preview(&service).await;
    service.grant(preview.clone()).unwrap();
    service.consume_one_connection(&preview).unwrap();
    assert!(matches!(service.evaluate(&preview), Err(RemoteConnectError::ConsentMissing)));
    assert!(service.still_granted(&preview).is_ok());
    assert!(service.revoke(&target()).unwrap());
    assert!(matches!(service.still_granted(&preview), Err(RemoteConnectError::ConsentMissing)));
}
