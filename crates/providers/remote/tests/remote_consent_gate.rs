#![cfg(unix)]

use providers_remote::{
    DaemonDeploymentConsent, SshConnectConfig, TransportLimits, VerifiedDaemonArtifact,
    connect_owned_remote, verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_errors::RemoteConnectError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::{RemoteConnectIntent, decode_remote_connect_intent};
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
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
const HOST_KEY: &str = "SHA256:+Oh9yVB9ixpLLRKWGnX8zluLofSMTdiPB4tjU+olebk";
const FORGED_KEY: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const SHIM_MARKER: &str = "ssh-was-invoked";
const EXECUTABLE_MODE: u32 = 0o755;
const PRIVATE_MODE: u32 = 0o700;

fn capability_reply() -> String {
    format!(
        "printf 'GITVANE_HOST_V2\\nlinux\\n{}\\n1000\\n/home/operator\\n/tmp/gv-1000\\n'; exit 0",
        host_target().arch()
    )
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
            rejected_artifacts: Vec::new(),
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
async fn the_host_key_is_read_from_the_ssh_log_and_not_from_stderr() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.ssh_binary,
        format!(
            "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname {HOST}\\nuser {USER}\\nport {PORT}\\n'; exit 0; fi\nfor argument in \"$@\"; do [ \"$previous\" = -E ] && log=$argument; previous=$argument; done\nprintf 'Host key fingerprint is: {FORGED_KEY}\\n' >&2\ncase \"$*\" in *GITVANE_HOST_V2*) printf 'Host key fingerprint is: {HOST_KEY}\\r\\n+--[ED25519 256]--+\\r\\n' >>\"$log\"; {};; esac\nexit 99\n",
            capability_reply()
        ),
    )
    .unwrap();
    fs::set_permissions(&fixture.ssh_binary, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let artifact = fixture.bundle("bundle-a", "digest a");
    let permit = Arc::new(Permit::default());
    let config = fixture.config(vec![artifact], permit.clone());
    let result =
        connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, fixture.intent())
            .await;
    assert!(result.is_err());
    assert_eq!(permit.0.lock().unwrap()[0].host_keys(), [HOST_KEY]);
}
