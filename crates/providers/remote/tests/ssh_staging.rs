#![cfg(any(target_os = "linux", target_os = "macos"))]

#[path = "support/discovery.rs"]
mod discovery;

use providers_remote::{
    DaemonDeploymentConsent, DeploymentConsentToken, SshStagingConfig, VerifiedDaemonArtifact,
    stage_daemon, verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_consent::RemoteDeploymentTarget;
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const POLICY_REFUSAL_EXIT: i32 = 125;
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");

struct Fixture {
    root: tempfile::TempDir,
    config: SshStagingConfig,
    artifact: Arc<VerifiedDaemonArtifact>,
}

struct Grant;

impl DaemonDeploymentConsent for Grant {
    fn evaluate(
        &self,
        _: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), shared_errors::RemoteConnectError> {
        Ok(())
    }
}

fn target() -> DaemonArtifactTarget {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => DaemonArtifactTarget::Aarch64AppleDarwin,
        ("linux", "aarch64") => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        ("linux", "x86_64") => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        other => panic!("unsupported fixture target: {other:?}"),
    }
}

impl Fixture {
    fn new(probe_version: &str) -> Self {
        #[cfg(target_os = "macos")]
        let root = tempfile::tempdir_in("/private/tmp").unwrap();
        #[cfg(target_os = "linux")]
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let home = root.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        let bundle = root.path().join("bundle");
        fs::create_dir(&bundle).unwrap();
        let probe = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
            "binaryVersion":probe_version,"protocolVersion":REMOTE_PROTOCOL_VERSION,
            "os":target().os(),"arch":target().arch()});
        let image = format!(
            "#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = --probe ] || exit 99\nprintf '%s\\n' '{probe}'\n"
        );
        fs::write(bundle.join("gitvane-daemon"), &image).unwrap();
        let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
            "binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,
            "target":target(),"byteLength":image.len(),"sha256":format!("{:x}",Sha256::digest(image.as_bytes()))});
        fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        let artifact = Arc::new(
            verify_daemon_artifact_bundle(&bundle, target(), env!("CARGO_PKG_VERSION")).unwrap(),
        );
        let shim = root.path().join("ssh-shim.sh");
        std::os::unix::fs::symlink(SSH_SHIM, &shim).unwrap();
        let hosts = root.path().join("known_hosts");
        fs::write(&hosts, b"populated fixture host key\n").unwrap();
        let intent = decode_remote_connect_intent(
            &serde_json::to_vec(&serde_json::json!({
            "schemaVersion":1,"host":"fixture.example.test","user":"fixture","port":2222,
            "repository":{"label":"Fixture","path":"/srv/fixture"}}))
            .unwrap(),
        )
        .unwrap();
        Self {
            root,
            config: SshStagingConfig {
                ssh_binary: shim,
                known_hosts: hosts,
                intent,
                pinned_host: Some("fixture.example.test".to_owned()),
                pinned_proxy_command: None,
                pinned_proxy_jump: None,
            },
            artifact,
        }
    }
    fn stages(&self) -> Vec<PathBuf> {
        fs::read_dir(self.root.path().join("home"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name().unwrap().to_str().unwrap().starts_with(".gitvane-stage-")
            })
            .collect()
    }
    async fn absent(&self) {
        tokio::time::timeout(WAIT, async {
            while !self.stages().is_empty() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
    }
    fn token(&self) -> DeploymentConsentToken {
        let target = RemoteDeploymentTarget::new(
            "fixture.example.test".to_owned(),
            Some("fixture".to_owned()),
            2222,
        )
        .unwrap();
        let request = providers_remote::daemon_deployment_consent_request(
            target,
            std::slice::from_ref(&self.artifact),
        )
        .unwrap();
        Grant.authorize(&request).unwrap()
    }
}

#[tokio::test]
async fn discovery_reports_changed_host_key_without_retrying_ssh() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    fs::write(fixture.root.path().join("shim-host-key-changed"), b"").unwrap();
    let error = match discovery::discover(&fixture.config).await {
        Ok(_) => panic!("changed host key must block discovery"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        shared_errors::RemoteConnectError::HostKeyChanged {
            phase: shared_errors::RemoteConnectPhase::Capability
        }
    ));
    assert_eq!(fs::read_to_string(fixture.root.path().join("calls")).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn discovery_refuses_unsafe_known_hosts_before_ssh_runs() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    let linked = fixture.root.path().join("linked_hosts");
    symlink(&fixture.config.known_hosts, &linked).unwrap();
    let mut config = fixture.config.clone();
    config.known_hosts = linked;
    assert!(discovery::discover(&config).await.is_err());
    fs::set_permissions(&fixture.config.known_hosts, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(discovery::discover(&fixture.config).await.is_err());
    assert!(!fixture.root.path().join("calls").exists());
}

#[tokio::test]
async fn consent_token_rejects_other_target_and_artifact_before_remote_operations() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    let other_artifact = Fixture::new("other-probe-version");
    assert_ne!(fixture.artifact.manifest().sha256(), other_artifact.artifact.manifest().sha256());
    let other_target = RemoteDeploymentTarget::new(
        "other.example.test".to_owned(),
        Some("fixture".to_owned()),
        fixture.config.intent.port(),
    )
    .unwrap();
    let other_request = providers_remote::daemon_deployment_consent_request(
        other_target,
        std::slice::from_ref(&fixture.artifact),
    )
    .unwrap();
    let other_target_token = Grant.authorize(&other_request).unwrap();

    let capabilities = discovery::discover(&fixture.config).await.unwrap();
    let calls = fs::read_to_string(fixture.root.path().join("calls")).unwrap();
    let discovery_calls = calls.lines().count();
    assert!(discovery_calls >= 1);

    assert!(matches!(
        stage_daemon(
            fixture.config.clone(),
            capabilities,
            Arc::clone(&fixture.artifact),
            &other_target_token,
        )
        .await,
        Err(shared_errors::RemoteConnectError::ConsentMissing)
    ));

    let capabilities = discovery::discover(&fixture.config).await.unwrap();
    let calls = fs::read_to_string(fixture.root.path().join("calls")).unwrap();
    let authorized_discovery_calls = calls.lines().count();
    assert!(authorized_discovery_calls > discovery_calls);
    assert!(matches!(
        stage_daemon(
            fixture.config.clone(),
            capabilities,
            Arc::clone(&fixture.artifact),
            &other_artifact.token(),
        )
        .await,
        Err(shared_errors::RemoteConnectError::ConsentArtifactUnapproved)
    ));
    let calls = fs::read_to_string(fixture.root.path().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), authorized_discovery_calls);
}

#[tokio::test]
async fn actual_shell_stages_retained_snapshot_and_cleanup_preserves_unrelated_files() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    let caps = discovery::discover(&fixture.config).await.unwrap();
    assert_eq!(caps.target(), target());
    assert_eq!(caps.managed_home(), fixture.root.path().join("home").to_str().unwrap());
    let unrelated = fixture.root.path().join("home/unrelated");
    fs::write(&unrelated, b"preserve").unwrap();
    fs::write(
        fixture.root.path().join("bundle/gitvane-daemon"),
        b"source replaced after verification",
    )
    .unwrap();
    let staged =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await
            .unwrap();
    assert_eq!(fixture.stages().len(), 1);
    assert_eq!(fs::read(staged.executable_path().unwrap()).unwrap(), fixture.artifact.bytes());
    assert_eq!(staged.artifact().unwrap().manifest(), fixture.artifact.manifest());
    staged.cleanup().await.unwrap();
    fixture.absent().await;
    assert_eq!(fs::read(unrelated).unwrap(), b"preserve");
}

#[tokio::test]
async fn capabilities_are_bound_to_the_exact_ssh_destination() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    let caps = discovery::discover(&fixture.config).await.unwrap();
    let mut config = fixture.config.clone();
    config.intent = decode_remote_connect_intent(
        &serde_json::to_vec(&serde_json::json!({
        "schemaVersion":1,"host":"other.example.test","user":"fixture","port":2222,
        "repository":{"label":"Fixture","path":"/srv/fixture"}}))
        .unwrap(),
    )
    .unwrap();
    let refused = stage_daemon(config, caps, Arc::clone(&fixture.artifact), &fixture.token()).await;
    assert!(matches!(
        refused,
        Err(shared_errors::RemoteConnectError::InvalidIntent { field: "capability_destination" })
    ));
    assert!(fixture.stages().is_empty());
    assert_eq!(fs::read_to_string(fixture.root.path().join("calls")).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn upload_revalidates_changed_home_permissions_before_creation() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    let caps = discovery::discover(&fixture.config).await.unwrap();
    fs::set_permissions(fixture.root.path().join("home"), fs::Permissions::from_mode(0o777))
        .unwrap();
    let result =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await;
    fs::set_permissions(fixture.root.path().join("home"), fs::Permissions::from_mode(0o700))
        .unwrap();
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("relaxed home permissions cannot hand off"),
    };
    assert!(has_upload_refusal(&error));
    assert_eq!(fs::read_to_string(fixture.root.path().join("calls")).unwrap().lines().count(), 2);
    assert!(fixture.stages().is_empty());
}

fn has_upload_refusal(error: &shared_errors::RemoteConnectError) -> bool {
    use shared_errors::RemoteConnectError as Error;
    use shared_errors::RemoteConnectPhase as Phase;
    match error {
        Error::Exited { phase: Phase::Upload, code: Some(POLICY_REFUSAL_EXIT) } => true,
        Error::CleanupFailed { primary, cleanup } => {
            has_upload_refusal(primary) || has_upload_refusal(cleanup)
        }
        Error::StagingCleanup { source, .. } => has_upload_refusal(source),
        _ => false,
    }
}

#[tokio::test]
async fn cleanup_refuses_unknown_children_and_preserves_them() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    let caps = discovery::discover(&fixture.config).await.unwrap();
    let staged =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await
            .unwrap();
    let stages = fixture.stages();
    assert_eq!(stages.len(), 1);
    let unrelated = stages[0].join("unrelated");
    fs::write(&unrelated, b"must survive").unwrap();
    let refusal = staged.cleanup().await;
    let error = refusal.expect_err("cleanup must refuse unrelated child");
    let shared_errors::RemoteConnectError::StagingCleanup { path, source } = &error else {
        panic!("cleanup must retain its staging path")
    };
    assert_eq!(path, stages[0].to_str().unwrap());
    assert!(matches!(
        source.as_ref(),
        shared_errors::RemoteConnectError::Exited {
            phase: shared_errors::RemoteConnectPhase::Shutdown,
            code: Some(POLICY_REFUSAL_EXIT)
        }
    ));
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(public.staging_path(), Some(path.as_str()));
    assert_eq!(fs::read(&unrelated).unwrap(), b"must survive");
    assert_eq!(fs::read_to_string(fixture.root.path().join("calls")).unwrap().lines().count(), 3);
}

#[tokio::test]
async fn actual_replaced_inode_and_symlink_are_preserved_on_cleanup_refusal() {
    let mut outcomes = Vec::new();
    for symlink in [false, true] {
        let fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
        let caps = discovery::discover(&fixture.config).await.unwrap();
        let staged = stage_daemon(
            fixture.config.clone(),
            caps,
            Arc::clone(&fixture.artifact),
            &fixture.token(),
        )
        .await
        .unwrap();
        let stages = fixture.stages();
        assert_eq!(stages.len(), 1);
        let executable = PathBuf::from(staged.executable_path().unwrap());
        fs::rename(&executable, fixture.root.path().join("retained-original")).unwrap();
        let replacement = fixture.root.path().join("replacement");
        fs::write(&replacement, b"replacement survives").unwrap();
        if symlink {
            std::os::unix::fs::symlink(&replacement, &executable).unwrap();
        } else {
            fs::write(&executable, b"replacement survives").unwrap();
        }
        let result = staged.cleanup().await;
        assert!(matches!(
            &result,
            Err(shared_errors::RemoteConnectError::StagingCleanup { path, source })
                if path == stages[0].to_str().unwrap()
                    && matches!(
                        source.as_ref(),
                        shared_errors::RemoteConnectError::Exited {
                            phase: shared_errors::RemoteConnectPhase::Shutdown,
                            code: Some(POLICY_REFUSAL_EXIT)
                        }
                    )
        ));
        assert_eq!(fs::read(&executable).unwrap(), b"replacement survives");
        assert_eq!(fs::read(&replacement).unwrap(), b"replacement survives");
        assert_eq!(fs::symlink_metadata(&executable).unwrap().file_type().is_symlink(), symlink);
        outcomes.push(result.is_err());
    }
    assert_eq!(outcomes.len(), 2);
}

#[tokio::test]
async fn capabilities_refuse_malformed_schema_fields_paths_uid_and_architecture() {
    let mut fixture = Fixture::new(env!("CARGO_PKG_VERSION"));
    fixture.config.ssh_binary = fixture.root.path().join("capabilities.sh");
    let valid = "GITVANE_HOST_V2\nlinux\nx86_64\n1000\n/home/fixture\n/tmp/gv-1000\n";
    fs::write(&fixture.config.ssh_binary, format!("#!/bin/sh\nprintf '%s' '{valid}'\n")).unwrap();
    fs::set_permissions(&fixture.config.ssh_binary, fs::Permissions::from_mode(0o700)).unwrap();
    let parsed = discovery::discover(&fixture.config).await.unwrap();
    assert_eq!(parsed.managed_home(), "/home/fixture");
    assert_eq!(parsed.target(), DaemonArtifactTarget::X86_64UnknownLinuxMusl);
    let macos = "GITVANE_HOST_V2\nmacos\naarch64\n501\n/Users/fixture\n/private/tmp/gv-501\n";
    fs::write(&fixture.config.ssh_binary, format!("#!/bin/sh\nprintf '%s' '{macos}'\n")).unwrap();
    fs::set_permissions(&fixture.config.ssh_binary, fs::Permissions::from_mode(0o700)).unwrap();
    let macos_capabilities = discovery::discover(&fixture.config).await.unwrap();
    assert_eq!(macos_capabilities.target(), DaemonArtifactTarget::Aarch64AppleDarwin);
    assert_eq!(macos_capabilities.runtime_base(), "/private/tmp/gv-501");
    assert_eq!(macos_capabilities.uid(), 501);
    let candidates = [
        valid.replace("HOST_V2", "HOST_V1"),
        valid.replace("\nlinux\n", "\nmacos\n"),
        valid.replace("x86_64", "unknown"),
        valid.replace("\n1000\n", "\n01000\n"),
        valid.replace("/home/fixture", "/home/../fixture"),
        valid.replace("/tmp/gv-1000", "/tmp/other"),
        macos.replace("/private/tmp/gv-501", "/tmp/gv-501"),
        macos.replace("aarch64", "x86_64"),
        format!("banner\n{valid}"),
        format!("{valid}extra\n"),
        valid.trim_end().to_owned(),
    ];
    assert_eq!(candidates.len(), 11);
    for candidate in candidates {
        fs::write(&fixture.config.ssh_binary, format!("#!/bin/sh\nprintf '%s' '{candidate}'\n"))
            .unwrap();
        assert!(discovery::discover(&fixture.config).await.is_err());
    }
}
