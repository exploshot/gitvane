#![cfg(unix)]
use providers_remote::{
    DaemonDeploymentConsent, SshConnectConfig, SshStagingConfig, TransportLimits,
    VerifiedDaemonArtifact, connect_owned_remote, discover_ssh_host, verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_errors::RemoteConnectError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::{RemoteConnectIntent, decode_remote_connect_intent};
use shared_types::remote_consent::{
    REMOTE_CONSENT_EXECUTABLE_NAME, REMOTE_CONSENT_STAGING_PATH, RemoteDeploymentConsentGrant,
    RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use shared_types::remote_protocol::{ProtocolText, REMOTE_PROTOCOL_VERSION};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const HOST: &str = "consent-gate.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const GRANTED_AT: i64 = 1_757_000_000;
const SHIM_MARKER: &str = "ssh-was-invoked";
const EXECUTABLE_MODE: u32 = 0o755;
const PRIVATE_MODE: u32 = 0o700;

fn capability_reply() -> String {
    format!(
        "printf 'GITVANE_HOST_V2\\nlinux\\n{}\\n1000\\n/home/operator\\n/tmp/gv-1000\\n'; exit 0",
        host_target().arch()
    )
}

#[test]
fn consent_targets_distinguish_configured_and_explicit_ports() {
    let configured = RemoteDeploymentTarget::new(
        HOST.to_owned(),
        Some(USER.to_owned()),
        shared_types::remote_connect::SSH_CONFIG_PORT,
    )
    .unwrap();
    let explicit =
        RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap();
    assert_ne!(configured.consent_key(), explicit.consent_key());
}

struct Refuse;
impl DaemonDeploymentConsent for Refuse {
    fn evaluate(&self, _: &RemoteDeploymentConsentRequest) -> Result<(), RemoteConnectError> {
        Err(RemoteConnectError::ConsentMissing)
    }
}

#[derive(Default)]
struct Permit(Mutex<Vec<RemoteDeploymentConsentRequest>>);
impl DaemonDeploymentConsent for Permit {
    fn evaluate(&self, request: &RemoteDeploymentConsentRequest) -> Result<(), RemoteConnectError> {
        self.0.lock().unwrap().push(request.clone());
        Ok(())
    }
}

struct Recorded(RemoteDeploymentConsentGrant);
impl DaemonDeploymentConsent for Recorded {
    fn evaluate(&self, request: &RemoteDeploymentConsentRequest) -> Result<(), RemoteConnectError> {
        if self.0.consent_key() != request.consent_key() {
            return Err(RemoteConnectError::ConsentMissing);
        }
        if !self.0.authorizes(request) {
            return Err(RemoteConnectError::ConsentArtifactUnapproved);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Observe(Mutex<Vec<RemoteDeploymentConsentRequest>>);
impl DaemonDeploymentConsent for Observe {
    fn evaluate(&self, request: &RemoteDeploymentConsentRequest) -> Result<(), RemoteConnectError> {
        match self.0.lock() {
            Ok(mut seen) => seen.push(request.clone()),
            Err(_) => return Err(RemoteConnectError::ConsentUnreadable),
        }
        Err(RemoteConnectError::ConsentMissing)
    }
}

struct Fixture {
    root: tempfile::TempDir,
    known_hosts: PathBuf,
    ssh_binary: PathBuf,
}

fn host_target() -> DaemonArtifactTarget {
    match std::env::consts::ARCH {
        "aarch64" => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        _ => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    }
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(PRIVATE_MODE)).unwrap();
        let known_hosts = root.path().join("known_hosts");
        fs::write(&known_hosts, b"populated consent gate fixture trust\n").unwrap();
        let ssh_binary = root.path().join("ssh-shim.sh");
        let staged_ssh_binary = ssh_binary.with_extension("tmp");
        let marker = root.path().join(SHIM_MARKER);
        fs::write(
            &staged_ssh_binary,
            format!("#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname {HOST}\\nuser {USER}\\nport {PORT}\\n'; exit 0; fi\ncase \"$*\" in *GITVANE_HOST_V2*) {};; esac\nprintf 'invoked\\n' > '{}'\nexit 99\n", capability_reply(), marker.to_str().unwrap()),
        )
        .unwrap();
        fs::set_permissions(&staged_ssh_binary, fs::Permissions::from_mode(EXECUTABLE_MODE))
            .unwrap();
        fs::rename(&staged_ssh_binary, &ssh_binary).unwrap();
        Self { root, known_hosts, ssh_binary }
    }

    fn bundle(&self, name: &str, body: &str) -> Arc<VerifiedDaemonArtifact> {
        let directory = self.root.path().join(name);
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

    fn repository(&self) -> PathBuf {
        let path = self.root.path().join("repository");
        if !path.exists() {
            fs::create_dir(&path).unwrap();
            fs::write(path.join("tracked"), b"populated consent gate repository").unwrap();
        }
        path
    }

    fn intent(&self) -> RemoteConnectIntent {
        let wire = serde_json::json!({
            "schemaVersion": 1,
            "host": HOST,
            "user": USER,
            "port": PORT,
            "repository": {"label": "Fixture", "path": self.repository()},
        });
        decode_remote_connect_intent(&serde_json::to_vec(&wire).unwrap()).unwrap()
    }

    fn alias_intent(&self) -> RemoteConnectIntent {
        let wire = serde_json::json!({
            "schemaVersion": 1,
            "host": "box",
            "user": null,
            "port": 0,
            "repository": {"label": "Fixture", "path": self.repository()},
        });
        decode_remote_connect_intent(&serde_json::to_vec(&wire).unwrap()).unwrap()
    }

    fn config(
        &self,
        artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
        consent: Arc<dyn DaemonDeploymentConsent>,
    ) -> SshConnectConfig {
        SshConnectConfig {
            ssh_binary: self.ssh_binary.clone(),
            known_hosts: self.known_hosts.clone(),
            artifacts,
            client_version: ProtocolText::try_from("consent-gate-test".to_owned()).unwrap(),
            limits: TransportLimits::default(),
            consent,
        }
    }

    fn ssh_marker(&self) -> PathBuf {
        self.root.path().join(SHIM_MARKER)
    }
}

fn approved(artifact: &Arc<VerifiedDaemonArtifact>) -> RemoteDeploymentConsentGrant {
    let target = RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap();
    let request =
        providers_remote::daemon_deployment_consent_request(target, std::slice::from_ref(artifact))
            .unwrap();
    RemoteDeploymentConsentGrant::approve(&request, GRANTED_AT).unwrap()
}

async fn attempt(
    fixture: &Fixture,
    artifacts: Vec<Arc<VerifiedDaemonArtifact>>,
    consent: Arc<dyn DaemonDeploymentConsent>,
) -> RemoteConnectError {
    let config = fixture.config(artifacts, consent);
    let intent = fixture.intent();
    match connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent).await {
        Ok(_) => panic!("a fixture connect must never authenticate a real daemon"),
        Err(error) => error,
    }
}

fn assert_never_deployed(marker: &Path) {
    assert!(
        !marker.exists(),
        "the consent gate must refuse before deployment, but {} exists",
        marker.display()
    );
}

#[tokio::test]
async fn connect_without_recorded_consent_refuses_before_deployment() {
    let fixture = Fixture::new();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let error = attempt(&fixture, vec![artifact], Arc::new(Refuse)).await;
    match error {
        RemoteConnectError::ConsentMissing => {}
        other => panic!("connect without consent must refuse with ConsentMissing, got {other}"),
    }
    assert_never_deployed(&fixture.ssh_marker());
}

#[tokio::test]
async fn consent_for_one_digest_refuses_a_connect_offering_another_digest() {
    let fixture = Fixture::new();
    let digest_a = fixture.bundle("bundle-a", "digest a");
    let digest_b = fixture.bundle("bundle-b", "digest b");
    assert_ne!(
        digest_a.manifest().sha256(),
        digest_b.manifest().sha256(),
        "the fixture must offer two distinct artifact digests"
    );
    let grant = approved(&digest_a);
    let error = attempt(&fixture, vec![digest_b], Arc::new(Recorded(grant))).await;
    match error {
        RemoteConnectError::ConsentArtifactUnapproved => {}
        other => panic!(
            "consent for one digest must refuse another with ConsentArtifactUnapproved, got {other}"
        ),
    }
    assert_never_deployed(&fixture.ssh_marker());
}

#[tokio::test]
async fn consent_recorded_for_another_host_does_not_authorize_this_host() {
    let fixture = Fixture::new();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let mut grant = approved(&artifact);
    grant.host = "elsewhere.example.test".to_owned();
    let error = attempt(&fixture, vec![artifact], Arc::new(Recorded(grant))).await;
    match error {
        RemoteConnectError::ConsentMissing => {}
        other => panic!("a grant for another host must refuse with ConsentMissing, got {other}"),
    }
    assert_never_deployed(&fixture.ssh_marker());
}

#[tokio::test]
async fn consent_for_the_offered_digest_lets_the_connect_reach_the_capability_probe() {
    let fixture = Fixture::new();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let grant = approved(&artifact);
    let error = attempt(&fixture, vec![artifact], Arc::new(Recorded(grant))).await;
    match &error {
        RemoteConnectError::ConsentMissing
        | RemoteConnectError::ConsentArtifactUnapproved
        | RemoteConnectError::ConsentUnreadable => {
            panic!("matching consent must not be refused by the gate, got {error}")
        }
        _ => {}
    }
    let marker = fixture.ssh_marker();
    assert!(
        marker.exists(),
        "an approved digest must reach the ssh capability probe, but {} is absent (error {error})",
        marker.display()
    );
}

#[tokio::test]
async fn approved_alias_pins_the_destination_during_deployment() {
    let fixture = Fixture::new();
    let marker = fixture.ssh_marker();
    let ssh_config = fixture.root.path().join("ssh-config");
    fs::write(
        &ssh_config,
        "Host box\n  HostName server-b.example.test\n  HostKeyAlias server-b.example.test\n  ProxyCommand ssh -W %h:%p gateway.example.test\n",
    )
    .unwrap();
    fs::write(
        &fixture.ssh_binary,
        format!(
            "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname server-a.example.test\\nuser alice\\nport 2222\\nproxycommand ssh -W %%h:%%p gateway.example.test\\n'; exit 0; fi\nssh -G -F '{}' \"$@\" > '{}'\ncase \"$*\" in *GITVANE_HOST_V2*) {};; esac\nexit 99\n",
            ssh_config.display(),
            marker.display(),
            capability_reply()
        ),
    )
    .unwrap();
    fs::set_permissions(&fixture.ssh_binary, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let permit = Arc::new(Permit::default());
    let config = fixture.config(vec![artifact], permit.clone());

    let result = connect_owned_remote::<RepositoryOperation, RepositoryResult>(
        config,
        fixture.alias_intent(),
    )
    .await;
    assert!(result.is_err());
    let requests = permit.0.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].host(), "server-a.example.test");
    assert_eq!(requests[0].user(), Some("alice"));
    assert_eq!(requests[0].port(), 2222);
    assert_eq!(requests[0].proxy_command(), Some("ssh -W %h:%p gateway.example.test"));
    let effective = fs::read_to_string(marker).unwrap();
    assert!(effective.lines().any(|line| line == "hostname server-a.example.test"));
    assert!(effective.lines().any(|line| line == "hostkeyalias server-b.example.test"));
    assert!(effective.lines().any(|line| line == "user alice"));
    assert!(effective.lines().any(|line| line == "port 2222"));
    assert!(effective.lines().any(|line| line.starts_with("proxycommand ssh -W ")));
}

#[tokio::test]
async fn changed_alias_requires_new_consent_before_deployment() {
    let fixture = Fixture::new();
    let marker = fixture.ssh_marker();
    fs::write(
        &fixture.ssh_binary,
        format!(
            "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname server-b.example.test\\nuser bob\\nport 2222\\n'; exit 0; fi\ncase \"$*\" in *GITVANE_HOST_V2*) {};; esac\nprintf 'invoked\\n' > '{}'\nexit 99\n",
            capability_reply(),
            marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fixture.ssh_binary, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let approved_target = RemoteDeploymentTarget::new(
        "server-a.example.test".to_owned(),
        Some("alice".to_owned()),
        PORT,
    )
    .unwrap();
    let approved_request = providers_remote::daemon_deployment_consent_request(
        approved_target,
        std::slice::from_ref(&artifact),
    )
    .unwrap();
    let grant = RemoteDeploymentConsentGrant::approve(&approved_request, GRANTED_AT).unwrap();
    let config = fixture.config(vec![artifact], Arc::new(Recorded(grant)));

    let result = connect_owned_remote::<RepositoryOperation, RepositoryResult>(
        config,
        fixture.alias_intent(),
    )
    .await;
    assert!(matches!(result, Err(RemoteConnectError::ConsentMissing)));
    assert!(!marker.exists());
}

#[tokio::test]
async fn changed_proxy_route_requires_new_consent_before_deployment() {
    let fixture = Fixture::new();
    let marker = fixture.ssh_marker();
    fs::write(
        &fixture.ssh_binary,
        format!(
            "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname {HOST}\\nuser {USER}\\nport {PORT}\\nproxycommand ssh -W %%h:%%p gateway-b\\n'; exit 0; fi\ncase \"$*\" in *GITVANE_HOST_V2*) {};; esac\nprintf 'invoked\\n' > '{}'\nexit 99\n",
            capability_reply(),
            marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fixture.ssh_binary, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let approved_target = RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT)
        .unwrap()
        .with_proxy_command(Some("ssh -W %h:%p gateway-a".to_owned()))
        .unwrap();
    let approved_request = providers_remote::daemon_deployment_consent_request(
        approved_target,
        std::slice::from_ref(&artifact),
    )
    .unwrap();
    let grant = RemoteDeploymentConsentGrant::approve(&approved_request, GRANTED_AT).unwrap();
    let error = attempt(&fixture, vec![artifact], Arc::new(Recorded(grant))).await;
    assert!(matches!(error, RemoteConnectError::ConsentMissing));
    assert!(!marker.exists());
}

#[tokio::test]
async fn the_request_the_gate_enforces_states_the_destination_the_digest_and_the_remote_path() {
    let fixture = Fixture::new();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let observer = Arc::new(Observe::default());
    let authority: Arc<dyn DaemonDeploymentConsent> = observer.clone();
    let error = attempt(&fixture, vec![Arc::clone(&artifact)], authority).await;
    match error {
        RemoteConnectError::ConsentMissing => {}
        other => panic!("the observing authority must refuse with ConsentMissing, got {other}"),
    }
    let seen = observer.0.lock().unwrap_or_else(|error| panic!("observer poisoned: {error}"));
    let population = seen.len();
    assert_eq!(population, 1, "the gate must ask exactly once, asked {population} times");
    let request = &seen[0];
    assert_eq!(request.host(), HOST);
    assert_eq!(request.user(), Some(USER));
    assert_eq!(request.port(), PORT);
    assert_eq!(request.remote_staging_path(), REMOTE_CONSENT_STAGING_PATH);
    assert_eq!(request.artifacts().len(), 1);
    assert_eq!(request.artifacts()[0].sha256, artifact.manifest().sha256());
    assert_eq!(request.artifacts()[0].byte_length, artifact.manifest().byte_length());
    assert_eq!(request.artifacts()[0].binary_version, env!("CARGO_PKG_VERSION"));
    let rendered = serde_json::to_value(request).unwrap();
    assert_eq!(rendered["remoteExecutableName"], REMOTE_CONSENT_EXECUTABLE_NAME);
    assert_eq!(rendered["remoteRuntimePath"], "/tmp/gv-1000");
    assert_eq!(rendered["runsAsInvokingSshUser"], true);
    assert_eq!(rendered["stagingRemovedAfterLaunch"], true);
    assert_eq!(rendered["stagingMayRemainAfterInterruptedUpload"], true);
    assert_never_deployed(&fixture.ssh_marker());
}

fn consent_request(artifact: &Arc<VerifiedDaemonArtifact>) -> RemoteDeploymentConsentRequest {
    let target = RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap();
    providers_remote::daemon_deployment_consent_request(target, std::slice::from_ref(artifact))
        .unwrap()
}

// NGG-278: the only public route to a DeploymentConsentToken is a granted
// DaemonDeploymentConsent::authorize call; the type has no public constructor.
#[test]
fn a_refusing_authority_never_yields_a_consent_token() {
    let fixture = Fixture::new();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let request = consent_request(&artifact);
    let outcome = Refuse.authorize(&request);
    assert!(outcome.is_err(), "a refused request must never yield a consent token");
}

#[tokio::test]
async fn a_granted_authorize_call_yields_a_token_that_discover_ssh_host_accepts() {
    let fixture = Fixture::new();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let grant = approved(&artifact);
    let request = consent_request(&artifact);
    let token = Recorded(grant)
        .authorize(&request)
        .unwrap_or_else(|error| panic!("a matching grant must authorize, got {error}"));
    let staging = SshStagingConfig {
        ssh_binary: fixture.ssh_binary.clone(),
        known_hosts: fixture.known_hosts.clone(),
        intent: fixture.intent(),
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
    };
    let outcome = discover_ssh_host(&staging, &token).await;
    match &outcome {
        Ok(_) => panic!("the fixture ssh shim always exits nonzero; success is unexpected"),
        Err(RemoteConnectError::ConsentMissing)
        | Err(RemoteConnectError::ConsentArtifactUnapproved)
        | Err(RemoteConnectError::ConsentUnreadable) => {
            panic!("discover_ssh_host must trust the already-granted token, not re-run consent")
        }
        Err(_) => {}
    }
    assert!(
        fixture.ssh_marker().exists(),
        "a real token must let discover_ssh_host reach the ssh binary"
    );
}
