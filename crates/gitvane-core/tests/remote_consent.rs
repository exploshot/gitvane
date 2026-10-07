#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::remote_consent::{ConsentPreviewFailure, DeploymentConsentService};
use providers_remote::{
    DaemonDeploymentConsent, VerifiedDaemonArtifact, verify_daemon_artifact_bundle,
};
use shared_errors::{Error, RemoteConnectError};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::{RemoteDeploymentConsentRequest, RemoteDeploymentTarget};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use store::DurableGrantee;

const HOST: &str = "consent.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const FIRST_BODY: &str = "first daemon build";
const SECOND_BODY: &str = "second daemon build";
const PREVIEW_EXPIRATION: std::time::Duration = std::time::Duration::from_secs(300);

fn host_target() -> DaemonArtifactTarget {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => DaemonArtifactTarget::Aarch64AppleDarwin,
        (_, "aarch64") => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        _ => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    }
}

fn artifact(root: &Path, name: &str, body: &str) -> Arc<VerifiedDaemonArtifact> {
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
        "target": host_target(),
        "byteLength": image.len(),
        "sha256": digest,
    });
    fs::write(directory.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    Arc::new(
        verify_daemon_artifact_bundle(&directory, host_target(), env!("CARGO_PKG_VERSION"))
            .unwrap(),
    )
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
        DeploymentConsentService::new(
            Arc::clone(&self.database),
            vec![Arc::clone(artifact)],
            None,
            grantee,
        )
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
    let other = providers_remote::daemon_deployment_consent_request(
        target(),
        std::slice::from_ref(&fixture.second_artifact),
    )
    .unwrap();
    assert!(matches!(service.grant(other), Err(Error::Validation { .. })));
    assert!(matches!(service.evaluate(&preview), Err(RemoteConnectError::ConsentMissing)));
    let grant = service.grant(preview.clone()).unwrap();
    assert!(grant.authorizes(&preview));
    assert!(matches!(service.grant(preview), Err(Error::Validation { .. })));
    assert_eq!(service.list().unwrap().grants.len(), 1);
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
async fn preview_reports_typed_ssh_failure_without_recording_consent() {
    let fixture = Fixture::new();
    let service = fixture.service(DurableGrantee::Cli, &fixture.first_artifact);
    let result = service
        .preview(target(), fixture.ssh_binary.with_file_name("missing-ssh"), fixture.known_hosts)
        .await;
    assert!(matches!(
        result,
        Err(ConsentPreviewFailure::Discovery(RemoteConnectError::ConsentUnreadable))
    ));
    assert_eq!(service.list().unwrap().grants.len(), 0);
}

#[tokio::test]
async fn revalidated_grant_preserves_alias_proxy_settings() {
    const ALIAS: &str = "build-alias";
    const PROXY: &str = "jump.example.test";
    const PROXY_COMMAND: &str = "ssh gateway.example.test";
    let fixture = Fixture::new();
    let (uid, runtime_root) =
        if cfg!(target_os = "macos") { (501, "/private/tmp") } else { (1000, "/tmp") };
    fs::write(
        &fixture.ssh_binary,
        format!(
            "#!/bin/sh\nif [ \"$1\" = '-G' ]; then\n  for arg do case \"$arg\" in {ALIAS}) printf 'hostname {HOST}\\nuser {USER}\\nport {PORT}\\nproxyjump {PROXY}\\nproxycommand {PROXY_COMMAND}\\n'; exit 0;; esac; done\n  printf 'hostname {HOST}\\nuser {USER}\\nport {PORT}\\n'; exit 0\nfi\nprintf 'GITVANE_HOST_V2\\n{}\\n{}\\n{uid}\\n/home/operator\\n{runtime_root}/gv-{uid}\\n'\n",
            host_target().os(),
            host_target().arch(),
        ),
    )
    .unwrap();
    let service = fixture.service(DurableGrantee::Cli, &fixture.first_artifact);
    let original = RemoteDeploymentTarget::new(ALIAS.to_owned(), None, 22).unwrap();
    let approved = service
        .preview(original.clone(), fixture.ssh_binary.clone(), fixture.known_hosts.clone())
        .await
        .unwrap();
    assert_eq!(approved.proxy_jump(), Some(PROXY));
    assert_eq!(approved.proxy_command(), Some(PROXY_COMMAND));
    let grant = service
        .grant_revalidated(
            approved.clone(),
            original,
            fixture.ssh_binary.clone(),
            fixture.known_hosts.clone(),
        )
        .await
        .unwrap();
    assert!(grant.authorizes(&approved));
}
