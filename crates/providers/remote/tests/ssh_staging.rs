#![cfg(any(target_os = "linux", target_os = "macos"))]
use providers_remote::{
    DaemonDeploymentConsent, DeploymentConsentToken, SshStagingConfig, VerifiedDaemonArtifact,
    discover_ssh_host, discover_ssh_host_for_consent, stage_daemon, verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_consent::RemoteDeploymentTarget;
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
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
impl Drop for Fixture {
    fn drop(&mut self) {
        let _release = fs::write(self.root.path().join("release"), b"fixture released");
        let end = std::time::Instant::now() + Duration::from_secs(3);
        while self.root.path().join("probe-ready").exists()
            && !self.root.path().join("holder-done").exists()
            && std::time::Instant::now() < end
        {
            std::thread::sleep(POLL);
        }
    }
}
fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}
impl Fixture {
    fn new(probe_version: &str, mode: &str) -> Self {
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
        let waiting = match mode {
            "held" => format!(
                "printf ready > {}\nattempt=0; while [ ! -f {} ] && [ \"$attempt\" -lt 6000 ]; do sleep 0.01; attempt=$((attempt + 1)); done; printf done > {}\n",
                quote(&root.path().join("probe-ready")),
                quote(&root.path().join("release")),
                quote(&root.path().join("holder-done"))
            ),
            "inherited" => format!(
                "(printf ready > {}; attempt=0; while [ ! -f {} ] && [ \"$attempt\" -lt 6000 ]; do sleep 0.01; attempt=$((attempt + 1)); done; printf done > {}) &\n",
                quote(&root.path().join("probe-ready")),
                quote(&root.path().join("release")),
                quote(&root.path().join("holder-done"))
            ),
            "normal" | "fail" | "binary" => String::new(),
            _ => panic!("unknown fixture mode"),
        };
        let ending = if mode == "fail" { "exit 42\n" } else { "" };
        let output = if mode == "binary" {
            "printf '\\377'\n".to_owned()
        } else {
            format!("printf '%s\\n' '{}'\n", probe)
        };
        let image = format!(
            "#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = --probe ] || exit 99\n{waiting}{output}{ending}"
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
                pinned_host: None,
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
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    fs::write(fixture.root.path().join("shim-host-key-changed"), b"").unwrap();
    let error = match discover_ssh_host(&fixture.config, &fixture.token()).await {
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
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let linked = fixture.root.path().join("linked_hosts");
    symlink(&fixture.config.known_hosts, &linked).unwrap();
    let mut config = fixture.config.clone();
    config.known_hosts = linked;
    assert!(discover_ssh_host(&config, &fixture.token()).await.is_err());
    fs::set_permissions(&fixture.config.known_hosts, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(discover_ssh_host(&fixture.config, &fixture.token()).await.is_err());
    assert!(!fixture.root.path().join("calls").exists());
}

#[tokio::test]
async fn consent_token_rejects_other_target_and_artifact_before_remote_operations() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let other_artifact = Fixture::new("other-probe-version", "normal");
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

    assert!(matches!(
        discover_ssh_host(&fixture.config, &other_target_token).await,
        Err(shared_errors::RemoteConnectError::ConsentMissing)
    ));
    assert!(!fixture.root.path().join("calls").exists());

    let capabilities = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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

    let capabilities = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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
async fn read_only_consent_discovery_selects_the_native_runtime_path() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let intent = &fixture.config.intent;
    let destination = RemoteDeploymentTarget::new(
        intent.host().to_owned(),
        intent.user().map(str::to_owned),
        intent.port(),
    )
    .unwrap();
    let capabilities = discover_ssh_host_for_consent(
        &destination,
        &destination,
        fixture.config.ssh_binary.clone(),
        fixture.config.known_hosts.clone(),
        &[],
    )
    .await
    .unwrap();
    assert_eq!(capabilities.target(), target());
    let root = if cfg!(target_os = "macos") { "/private/tmp" } else { "/tmp" };
    assert_eq!(capabilities.runtime_base(), format!("{root}/gv-{}", capabilities.uid()));
}

#[tokio::test]
async fn actual_shell_stages_retained_snapshot_and_cleanup_preserves_unrelated_files() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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
async fn failed_actual_probe_is_cleaned_without_returning_a_staged_handle() {
    let fixture = Fixture::new("incompatible-fixture", "normal");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let result =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await;
    assert!(matches!(result, Err(shared_errors::RemoteConnectError::VersionMismatch)));
    fixture.absent().await;
}

#[tokio::test]
async fn capabilities_are_bound_to_the_exact_ssh_destination() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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
async fn dropped_staged_owner_requests_observed_background_cleanup() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let staged =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await
            .unwrap();
    assert_eq!(fixture.stages().len(), 1);
    drop(staged);
    fixture.absent().await;
}

#[tokio::test]
async fn cancelled_upload_retains_recorded_cleanup_while_probe_is_held() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "held");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let config = fixture.config.clone();
    let artifact = Arc::clone(&fixture.artifact);
    let token = fixture.token();
    let task = tokio::spawn(async move { stage_daemon(config, caps, artifact, &token).await });
    let ready = tokio::time::timeout(WAIT, async {
        while !fixture.root.path().join("probe-ready").exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let population = fixture.stages().len();
    task.abort();
    let stopped = task.await;
    fs::write(fixture.root.path().join("release"), b"release probe").unwrap();
    fixture.absent().await;
    ready.unwrap();
    assert_eq!(population, 1);
    match stopped {
        Err(error) => assert!(error.is_cancelled()),
        Ok(_) => panic!("upload waiter was not cancelled"),
    }
}

#[tokio::test]
async fn actual_short_upload_and_excess_probe_output_never_handoff() {
    let mut outcomes = Vec::new();
    for overflow in [false, true] {
        let version =
            if overflow { "x".repeat(10000) } else { env!("CARGO_PKG_VERSION").to_owned() };
        let fixture = Fixture::new(&version, "normal");
        let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
        if !overflow {
            fs::write(fixture.root.path().join("shim-short-upload"), b"armed").unwrap();
        }
        let result = stage_daemon(
            fixture.config.clone(),
            caps,
            Arc::clone(&fixture.artifact),
            &fixture.token(),
        )
        .await;
        fixture.absent().await;
        if overflow {
            assert!(matches!(
                result,
                Err(shared_errors::RemoteConnectError::OutputTooLarge { .. })
            ));
        } else {
            assert!(matches!(
                result,
                Err(shared_errors::RemoteConnectError::Exited { code: Some(125), .. })
            ));
        }
        outcomes.push(result.is_err());
    }
    assert_eq!(outcomes.len(), 2);
    for failed in outcomes {
        assert!(failed);
    }
}

#[tokio::test]
async fn actual_replaced_inode_and_symlink_are_preserved_on_cleanup_refusal() {
    let mut outcomes = Vec::new();
    for symlink in [false, true] {
        let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
        let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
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
async fn inherited_output_timeout_keeps_inode_prefix_and_cleans_staging() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "inherited");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let config = fixture.config.clone();
    let artifact = Arc::clone(&fixture.artifact);
    let token = fixture.token();
    let task = tokio::spawn(async move { stage_daemon(config, caps, artifact, &token).await });
    let ready = tokio::time::timeout(WAIT, async {
        while !fixture.root.path().join("probe-ready").exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let population = fixture.stages().len();
    let outcome = tokio::time::timeout(WAIT, task).await;
    fs::write(fixture.root.path().join("release"), b"release inherited pipe").unwrap();
    tokio::time::timeout(WAIT, async {
        while !fixture.root.path().join("holder-done").exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    ready.unwrap();
    assert_eq!(population, 1);
    match outcome.unwrap().unwrap() {
        Err(error) => assert!(has_timeout(&error)),
        Ok(_) => panic!("inherited output must prevent successful handoff"),
    }
    assert!(fixture.stages().is_empty(), "complete identities must survive reader timeout");
}
fn has_timeout(error: &shared_errors::RemoteConnectError) -> bool {
    use shared_errors::RemoteConnectError as Error;
    match error {
        Error::Timeout { .. } => true,
        Error::CleanupFailed { primary, cleanup } => has_timeout(primary) || has_timeout(cleanup),
        Error::StagingCleanup { source, .. } => has_timeout(source),
        _ => false,
    }
}

#[tokio::test]
async fn actual_nonzero_probe_and_output_overflow_preserve_both_failures() {
    let fixture = Fixture::new(&"x".repeat(10000), "fail");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let result =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await;
    fixture.absent().await;
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("failed probe cannot hand off"),
    };
    let found = [has_failure(&error, false), has_failure(&error, true)];
    assert_eq!(found.len(), 2);
    for present in found {
        assert!(present, "primary exit and overflow must both survive");
    }
}
fn has_failure(error: &shared_errors::RemoteConnectError, overflow: bool) -> bool {
    use shared_errors::RemoteConnectError as Error;
    match error {
        Error::Exited { code: Some(125), .. } => !overflow,
        Error::OutputTooLarge { .. } => overflow,
        Error::CleanupFailed { primary, cleanup } => {
            has_failure(primary, overflow) || has_failure(cleanup, overflow)
        }
        Error::StagingCleanup { source, .. } => has_failure(source, overflow),
        _ => false,
    }
}

#[tokio::test]
async fn actual_binary_probe_output_keeps_recorded_cleanup_authority() {
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "binary");
    let caps = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let result =
        stage_daemon(fixture.config.clone(), caps, Arc::clone(&fixture.artifact), &fixture.token())
            .await;
    assert!(matches!(
        result,
        Err(shared_errors::RemoteConnectError::Io { operation: "staging_probe", .. })
    ));
    assert!(fixture.stages().is_empty(), "binary tail must not discard valid identity prefix");
}

#[test]
fn capabilities_refuse_malformed_schema_fields_paths_uid_and_architecture() {
    use providers_remote::decode_host_capabilities;
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let valid = "GITVANE_HOST_V2\nlinux\nx86_64\n1000\n/home/fixture\n/tmp/gv-1000\n";
    let parsed = decode_host_capabilities(valid.as_bytes(), &fixture.config).unwrap();
    assert_eq!(parsed.managed_home(), "/home/fixture");
    assert_eq!(parsed.target(), DaemonArtifactTarget::X86_64UnknownLinuxMusl);
    let macos = "GITVANE_HOST_V2\nmacos\naarch64\n501\n/Users/fixture\n/private/tmp/gv-501\n";
    let macos_capabilities = decode_host_capabilities(macos.as_bytes(), &fixture.config).unwrap();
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
        assert!(decode_host_capabilities(candidate.as_bytes(), &fixture.config).is_err());
    }
}

#[test]
fn complete_inode_records_remain_available_when_probe_output_is_invalid() {
    use providers_remote::decode_stage;
    let (directory, file, probe) =
        decode_stage(b"GITVANE_STAGE_V1\n1:2\n1:3\ninvalid probe").unwrap();
    assert_eq!([directory, file], ["1:2", "1:3"]);
    assert!(matches!(
        probe,
        Err(shared_errors::RemoteConnectError::Io { operation: "staging_probe", .. })
    ));
    let candidates: [&[u8]; 4] = [
        b"",
        b"GITVANE_STAGE_V1\n1:2\n",
        b"GITVANE_STAGE_V1\nwrong\n1:3\n{}",
        b"GITVANE_STAGE_V1\n1:2\n1:3:4\n{}",
    ];
    assert_eq!(candidates.len(), 4);
    for candidate in candidates {
        assert!(decode_stage(candidate).is_err());
    }
}

#[tokio::test]
async fn closed_result_receiver_joins_actual_staged_owner_cleanup() {
    use providers_remote::deliver_staged;
    let fixture = Fixture::new(env!("CARGO_PKG_VERSION"), "normal");
    let capabilities = discover_ssh_host(&fixture.config, &fixture.token()).await.unwrap();
    let staged = stage_daemon(
        fixture.config.clone(),
        capabilities,
        Arc::clone(&fixture.artifact),
        &fixture.token(),
    )
    .await
    .unwrap();
    assert_eq!(fixture.stages().len(), 1);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    drop(receiver);
    deliver_staged(sender, Ok(staged)).await.unwrap();
    fixture.absent().await;
}

#[test]
fn secondary_failures_preserve_primary_cancellation_exit_and_both_reader_errors() {
    use providers_remote::append_error;
    use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
    let cases = [
        Error::Cancelled,
        Error::Timeout { phase: Phase::Upload, budget: TIMEOUT_BUDGET },
        Error::Exited { phase: Phase::Upload, code: Some(42) },
    ];
    let outcomes: Vec<_> = cases
        .into_iter()
        .map(|primary| {
            let first = append_error(
                Err(primary),
                Error::Io {
                    phase: Phase::Upload,
                    operation: "upload_stdin",
                    source: std::io::Error::other("writer failed"),
                },
            );
            let second = append_error(
                Err(first),
                Error::Io {
                    phase: Phase::Upload,
                    operation: "read_output",
                    source: std::io::Error::other("stdout failed"),
                },
            );
            append_error(
                Err(second),
                Error::Io {
                    phase: Phase::Upload,
                    operation: "read_output",
                    source: std::io::Error::other("stderr failed"),
                },
            )
        })
        .collect();
    assert_eq!(outcomes.len(), 3);
    for (error, expected) in outcomes.into_iter().zip([
        shared_types::remote_connect::RemoteConnectFailureCode::Cancelled,
        shared_types::remote_connect::RemoteConnectFailureCode::TimedOut,
        shared_types::remote_connect::RemoteConnectFailureCode::ProcessExited,
    ]) {
        let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
        assert_eq!(public.code(), expected);
        assert_eq!(
            public.cleanup_code(),
            Some(shared_types::remote_connect::RemoteConnectFailureCode::IoFailed)
        );
        let Error::CleanupFailed { primary, cleanup } = error else {
            panic!("stderr failure discarded primary")
        };
        assert!(matches!(*cleanup, Error::Io { operation: "read_output", .. }));
        let Error::CleanupFailed { primary, cleanup } = *primary else {
            panic!("stdout failure discarded primary")
        };
        assert!(matches!(*cleanup, Error::Io { operation: "read_output", .. }));
        let Error::CleanupFailed { primary, cleanup } = *primary else {
            panic!("writer failure discarded primary")
        };
        assert!(matches!(*cleanup, Error::Io { operation: "upload_stdin", .. }));
        assert!(matches!(
            *primary,
            Error::Cancelled | Error::Timeout { .. } | Error::Exited { code: Some(42), .. }
        ));
    }
}

#[test]
fn binary_or_truncated_utf8_probe_tail_keeps_complete_ascii_identity_records() {
    use providers_remote::decode_stage;
    let tails: [&[u8]; 2] = [b"\xff", b"{\"version\":\"\xe2\x82"];
    assert_eq!(tails.len(), 2);
    for tail in tails {
        let mut bytes = b"GITVANE_STAGE_V1\n1:2\n1:3\n".to_vec();
        bytes.extend_from_slice(tail);
        let (directory, file, probe) = decode_stage(&bytes).unwrap();
        assert_eq!([directory, file], ["1:2", "1:3"]);
        assert!(matches!(
            probe,
            Err(shared_errors::RemoteConnectError::Io { operation: "staging_probe", .. })
        ));
    }
}
