#![cfg(all(
    target_os = "linux",
    target_env = "musl",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(15);
const REAP_DEADLINE: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: u64 = 4097;
const POLL: Duration = Duration::from_millis(10);
const DAEMON_BINARY: &str = env!("CARGO_BIN_EXE_gitvane-daemon");
const COPY_COMMAND: &str = "cp";
const EXECUTABLE_MODE: u32 = 0o700;
const RESOURCE_DIRECTORY: &str = "resources";
const SIDECAR_DIRECTORY: &str = "sidecars";
const SIDECAR_FILES: [&str; 3] = ["cloud-hypervisor", "virtiofsd", "manifest.json"];
const SIDECAR_FIXTURE: &[u8] = b"#!/bin/sh\nexit 1\n";
const APPARMOR_ENABLED_FILE: &str = "apparmor-enabled";
const APPARMOR_DISABLED_FIXTURE: &[u8] = b"N\n";
const SSH_RESOURCE_DIRECTORY_FILE: &str = "shim-resource-dir";
const SSH_SHIM_FILE: &str = "ssh-shim";
const MIN_SIDECAR_FILES: usize = 3;
const MICRO_VM_REFUSAL_PREFIX: &str = "agent run microVM isolation unavailable";

fn assert_optional_micro_vm_refusal(bytes: &[u8]) {
    let diagnostic = std::str::from_utf8(bytes).unwrap();
    if diagnostic.is_empty() {
        return;
    }
    let missing_kvm =
        format!("{MICRO_VM_REFUSAL_PREFIX}: {}\n", shared_errors::MicroVmRefusal::MissingKvm);
    let denied_namespace = format!(
        "{MICRO_VM_REFUSAL_PREFIX}: {}\n",
        shared_errors::MicroVmRefusal::UserNamespaceDenied
    );
    let missing_guest = format!(
        "{MICRO_VM_REFUSAL_PREFIX}: {}\n",
        shared_errors::MicroVmRefusal::MissingGuestImage
    );
    assert!(
        diagnostic == missing_kvm || diagnostic == denied_namespace || diagnostic == missing_guest,
        "unexpected daemon diagnostic: {diagnostic}"
    );
}

fn assert_nonce_ready(bytes: &[u8]) {
    let fixed = providers_remote::DAEMON_READY_LINE;
    let prefix = &fixed[..fixed.len() - 1];
    let nonce_bytes = providers_remote::DAEMON_READY_NONCE_HEX_BYTES;
    assert_eq!(bytes.len(), prefix.len() + 1 + nonce_bytes + 1);
    assert_eq!(&bytes[..prefix.len()], prefix);
    assert_eq!(bytes[prefix.len()], b' ');
    assert_eq!(bytes[bytes.len() - 1], b'\n');
    let nonce = &bytes[prefix.len() + 1..bytes.len() - 1];
    assert_eq!(nonce.len(), nonce_bytes);
    assert!(nonce.iter().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)));
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.0.kill();
        let end = Instant::now() + REAP_DEADLINE;
        while Instant::now() < end {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(POLL);
        }
    }
}
fn spawn(binary: &Path, arguments: &[&str]) -> Running {
    Running(
        Command::new(binary)
            .args(arguments)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}
fn finish(mut child: Running) -> Output {
    let stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let readers = [
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(OUTPUT_LIMIT).read_to_end(&mut bytes).unwrap();
            bytes
        }),
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.take(OUTPUT_LIMIT).read_to_end(&mut bytes).unwrap();
            bytes
        }),
    ];
    let deadline = Instant::now() + DEADLINE;
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "preparation child failed to exit");
        std::thread::sleep(POLL);
    };
    for reader in &readers {
        while !reader.is_finished() {
            assert!(Instant::now() < deadline, "preparation output pipe failed to drain");
            std::thread::sleep(POLL);
        }
    }
    let [stdout, stderr] = readers.map(|reader| reader.join().unwrap());
    assert!(stdout.len() < OUTPUT_LIMIT as usize);
    assert!(stderr.len() < OUTPUT_LIMIT as usize);
    Output { status, stdout, stderr }
}
fn stage_executable(destination: &Path, image: &[u8]) {
    let status = Command::new(COPY_COMMAND)
        .arg("--")
        .arg(DAEMON_BINARY)
        .arg(destination)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::metadata(destination).unwrap().len(), image.len() as u64);
    assert_eq!(fs::symlink_metadata(destination).unwrap().nlink(), 1);
    fs::set_permissions(destination, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
}
fn invoke(binary: &Path, arguments: &[&str], frame: &[u8]) -> Output {
    let mut child = spawn(binary, arguments);
    let mut input = child.0.stdin.take().unwrap();
    if !frame.is_empty() {
        let _ = input.write_all(frame);
    }
    drop(input);
    finish(child)
}

use daemon_binding::{RepositoryOperation, RepositoryResult};
use providers_remote::{
    AuthSecret, DaemonDeploymentConsent, DeploymentConsentToken, RemoteClient, SshDaemonLauncher,
    SshLauncherConfig, SshStagingConfig, TransportLimits, VerifiedDaemonArtifact,
    daemon_deployment_consent_request, discover_ssh_host, stage_daemon,
    verify_daemon_artifact_bundle,
};
use sha2::{Digest, Sha256};
use shared_types::daemon_artifact::{DaemonArtifactTarget, MAX_DAEMON_ARTIFACT_BYTES};
use shared_types::daemon_bootstrap::{
    BootstrapToken, DaemonBootstrapReceipt, decode_bootstrap_receipt, decode_bootstrap_request,
    encode_bootstrap_frame,
};
use shared_types::remote_consent::RemoteDeploymentTarget;
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RpcResponse,
};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::Arc;

struct FixtureDeploymentConsent;
impl providers_remote::DaemonDeploymentConsent for FixtureDeploymentConsent {
    fn evaluate(
        &self,
        _: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), shared_errors::RemoteConnectError> {
        Ok(())
    }
}
fn consent_token(artifact: &Arc<VerifiedDaemonArtifact>) -> DeploymentConsentToken {
    let target = RemoteDeploymentTarget::new(
        "fixture.example.test".to_owned(),
        Some("fixture-user".to_owned()),
        2222,
    )
    .unwrap();
    let request =
        daemon_deployment_consent_request(target, std::slice::from_ref(artifact)).unwrap();
    FixtureDeploymentConsent.authorize(&request).unwrap()
}
use tokio::net::UnixStream;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TOKEN: [u8; 32] = [71; 32];
const OWNER_GRACE: Duration = Duration::from_secs(5);
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");
const LABEL: &str = "Composed repository";
const ARTIFACT: &[u8] = b"unrelated immutable artifact";
type Client = RemoteClient<RepositoryOperation, RepositoryResult>;
static HOST_RUNTIME_BASE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fixture_resources(root: &Path) -> PathBuf {
    let resources = root.join(RESOURCE_DIRECTORY);
    let sidecars = resources.join(SIDECAR_DIRECTORY);
    fs::create_dir(&resources).unwrap();
    fs::create_dir(&sidecars).unwrap();
    fs::set_permissions(&resources, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    fs::set_permissions(&sidecars, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    for name in SIDECAR_FILES {
        let path = sidecars.join(name);
        fs::write(&path, SIDECAR_FIXTURE).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    }
    let entries: Vec<_> = fs::read_dir(&sidecars).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(entries.len() >= MIN_SIDECAR_FILES);
    assert_eq!(entries.len(), SIDECAR_FILES.len());
    fs::write(root.join(APPARMOR_ENABLED_FILE), APPARMOR_DISABLED_FIXTURE).unwrap();
    resources
}

fn fixture_ssh(root: &Path, resources: &Path) -> PathBuf {
    let root_text = root.to_str().unwrap();
    let resources_text = resources.to_str().unwrap();
    assert!(shared_types::remote_path::is_valid_ssh_absolute_path(root_text));
    assert!(shared_types::remote_path::is_valid_ssh_absolute_path(resources_text));
    fs::write(root.join(SSH_RESOURCE_DIRECTORY_FILE), resources_text).unwrap();
    let destination = root.join(SSH_SHIM_FILE);
    fs::copy(SSH_SHIM, &destination).unwrap();
    fs::set_permissions(&destination, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    destination
}

struct Fixture {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    resources: PathBuf,
    receipt: DaemonBootstrapReceipt,
    sha: String,
    image_digest: String,
}
impl Fixture {
    fn prepared() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let resources = fixture_resources(&root);
        for name in ["home", "runtime", "repository"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let repo = git2::Repository::init(root.join("repository")).unwrap();
        fs::write(root.join("repository/tracked.txt"), b"composed repository fixture\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("tracked.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        assert_eq!(tree.len(), 1);
        let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let sha = repo
            .commit(Some("HEAD"), &signature, &signature, "Composed fixture", &tree, &[])
            .unwrap()
            .to_string();
        let image = fs::read(DAEMON_BINARY).unwrap();
        assert!(!image.is_empty());
        assert!(image.len() as u64 <= MAX_DAEMON_ARTIFACT_BYTES);
        let staging = root.join("staging-daemon");
        stage_executable(&staging, &image);
        let image_digest = format!("{:x}", Sha256::digest(&image));
        let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
            "binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,
            "target":target(),"byteLength":image.len(),"sha256":image_digest});
        let wire = serde_json::json!({"schemaVersion":1,"managedHome":root.join("home"),
            "runtimeBase":root.join("runtime"),"sessionId":"1".repeat(32),
            "artifactManifestJson":manifest.to_string(),
            "repositories":[{"label":LABEL,"path":root.join("repository")}]});
        let request = decode_bootstrap_request(
            &serde_json::to_vec(&wire).unwrap(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap();
        assert_eq!(request.repositories().len(), 1);
        let frame = encode_bootstrap_frame(&request, &BootstrapToken::from_bytes(TOKEN)).unwrap();
        let output = invoke(&staging, &["--prepare-bootstrap"], frame.as_bytes());
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.stderr.is_empty());
        assert!(!output.stdout.is_empty());
        let receipt = decode_bootstrap_receipt(&output.stdout, &request).unwrap();
        assert_eq!(fs::read_dir(receipt.runtime_directory()).unwrap().count(), 2);
        assert_eq!(fs::read(Path::new(receipt.runtime_directory()).join("token")).unwrap(), TOKEN);
        fs::write(root.join("unrelated-artifact"), ARTIFACT).unwrap();
        Self { _temporary: temporary, root, resources, receipt, sha, image_digest }
    }
    fn launcher(&self) -> SshDaemonLauncher {
        let hosts = self.root.join("known_hosts");
        fs::write(&hosts, b"fixture host-key population\n").unwrap();
        fs::write(self.root.join("shim-home"), self.root.join("home").to_str().unwrap()).unwrap();
        SshDaemonLauncher::start(
            SshLauncherConfig {
                ssh_binary: fixture_ssh(&self.root, &self.resources),
                known_hosts: hosts,
                host: "fixture.example.test".to_owned(),
                user: Some("fixture-user".to_owned()),
                port: 2222,
                pinned_host: None,
                pinned_proxy_command: None,
                pinned_proxy_jump: None,
                graceful_timeout: OWNER_GRACE,
            },
            &self.receipt,
        )
        .unwrap()
    }
    async fn authenticate(&self, launcher: &SshDaemonLauncher) -> Client {
        let stream = tokio::time::timeout(DEADLINE, async {
            loop {
                match UnixStream::connect(self.receipt.socket_path()).await {
                    Ok(stream) => break stream,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        ) => {}
                    Err(error) => panic!("fixture socket failed: {error}"),
                }
                assert!(launcher.is_running(), "launcher exited before authenticated read");
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
        let client = tokio::time::timeout(
            DEADLINE,
            Client::connect_private_stream(
                stream,
                &AuthSecret::from_bytes(TOKEN),
                ClientHello {
                    protocol_version: REMOTE_PROTOCOL_VERSION,
                    client_nonce: HandshakeNonce::try_from(
                        "composed-fixture-nonce-1234567".to_owned(),
                    )
                    .unwrap(),
                    client_version: ProtocolText::try_from("composition-test".to_owned()).unwrap(),
                },
                TransportLimits::default(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(client.repository_grants().repositories.len(), 1);
        assert_eq!(client.repository_grants().repositories[0].label.as_str(), LABEL);
        let response = tokio::time::timeout(
            DEADLINE,
            client.request(
                client.repository_grants().repositories[0].grant_id.clone(),
                ReadOperation::CommitGraph { seed_filter: None }.into(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        match response {
            RpcResponse::Success(success) => match success.result {
                RepositoryResult::Read(ReadResult::CommitGraph(nodes)) => {
                    assert_eq!(nodes.len(), 1);
                    assert_eq!(nodes[0].sha, self.sha);
                }
                other => panic!("unexpected repository result: {other:?}"),
            },
            other => panic!("unexpected read response: {other:?}"),
        }
        client
    }
}
fn target() -> DaemonArtifactTarget {
    #[cfg(target_arch = "aarch64")]
    {
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl
    }
    #[cfg(target_arch = "x86_64")]
    {
        DaemonArtifactTarget::X86_64UnknownLinuxMusl
    }
}

#[tokio::test]
async fn absent_package_fixture_launches_for_repository_access() {
    let fixture = Fixture::prepared();
    assert!(fixture.resources.is_dir());
    fs::remove_dir_all(&fixture.resources).unwrap();
    assert!(!fixture.resources.exists());
    let launcher = fixture.launcher();
    let client = fixture.authenticate(&launcher).await;
    tokio::time::timeout(DEADLINE, client.shutdown()).await.unwrap().unwrap();
    assert!(launcher.is_running());
    let output = tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap().unwrap();
    assert_eq!(output.code, Some(0));
    assert!(!fixture.resources.exists());
}

#[tokio::test]
async fn actual_prepared_daemon_launcher_reads_and_joins_before_owned_runtime_cleanup() {
    let fixture = Fixture::prepared();
    let launcher = fixture.launcher();
    let client = fixture.authenticate(&launcher).await;
    let runtime = Path::new(fixture.receipt.runtime_directory());
    let resources = [
        (runtime.to_path_buf(), 0o700),
        (runtime.join("config.json"), 0o600),
        (runtime.join("token"), 0o600),
        (runtime.join("gitvane.sock"), 0o600),
    ];
    let modes: Vec<_> = resources
        .iter()
        .map(|(path, expected)| {
            let metadata = fs::symlink_metadata(path).unwrap();
            assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
            (metadata.mode() & 0o7777, *expected)
        })
        .collect();
    assert_eq!(modes.len(), 4);
    for (actual, expected) in modes {
        assert_eq!(actual, expected);
    }
    let installed_inode = fs::symlink_metadata(fixture.receipt.executable_path()).unwrap().ino();
    tokio::time::timeout(DEADLINE, client.shutdown()).await.unwrap().unwrap();
    assert!(launcher.is_running());
    assert!(runtime.is_dir(), "client join is not owner-channel EOF");
    let output = tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap().unwrap();
    assert_eq!(output.code, Some(0));
    assert!(!output.stdout.truncated);
    assert!(!output.stderr.truncated);
    assert_nonce_ready(&output.stdout.bytes);
    assert_optional_micro_vm_refusal(&output.stderr.bytes);
    assert!(!runtime.exists());
    assert_eq!(fs::read(fixture.root.join("unrelated-artifact")).unwrap(), ARTIFACT);
    assert_eq!(
        fs::symlink_metadata(fixture.receipt.executable_path()).unwrap().ino(),
        installed_inode
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(fs::read(fixture.receipt.executable_path()).unwrap())),
        fixture.image_digest
    );
}

#[tokio::test]
async fn actual_native_bundle_stages_probes_and_cleans_only_its_owned_candidate() {
    let _host_runtime_base = HOST_RUNTIME_BASE.lock().await;
    use shared_types::daemon_probe::DaemonProbeIdentity;
    use shared_types::remote_connect::decode_remote_connect_intent;
    let fixture = Fixture::prepared();
    let home = fixture.root.join("home");
    let neighbor = home.join("unrelated-stage-neighbor");
    fs::write(&neighbor, ARTIFACT).unwrap();
    let cache = home.join(".cache");
    fs::create_dir(&cache).unwrap();
    let cache_sentinel = cache.join("unrelated-cache-entry");
    fs::write(&cache_sentinel, ARTIFACT).unwrap();
    let cache_inode = fs::symlink_metadata(&cache_sentinel).unwrap().ino();
    let original_entries: BTreeSet<_> =
        fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    let expected_original: BTreeSet<_> = [".gitvane", ".cache", "unrelated-stage-neighbor"]
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect();
    assert_eq!(original_entries.len(), 3);
    assert_eq!(original_entries, expected_original);
    let installed_inode = fs::symlink_metadata(fixture.receipt.executable_path()).unwrap().ino();
    let image = fs::read(DAEMON_BINARY).unwrap();
    assert!(!image.is_empty());
    assert!(image.len() as u64 <= MAX_DAEMON_ARTIFACT_BYTES);
    assert_eq!(format!("{:x}", Sha256::digest(&image)), fixture.image_digest);
    let bundle = fixture.root.join("native-bundle");
    fs::create_dir(&bundle).unwrap();
    fs::write(bundle.join("gitvane-daemon"), &image).unwrap();
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
        "binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,
        "target":target(),"byteLength":image.len(),"sha256":fixture.image_digest});
    fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(fs::read_dir(&bundle).unwrap().count(), 2);
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(&bundle, target(), env!("CARGO_PKG_VERSION")).unwrap(),
    );
    let hosts = fixture.root.join("staging-known-hosts");
    fs::write(&hosts, b"fixture host-key population\n").unwrap();
    fs::write(fixture.root.join("shim-home"), home.to_str().unwrap()).unwrap();
    let intent = decode_remote_connect_intent(
        &serde_json::to_vec(&serde_json::json!({
        "schemaVersion":1,"host":"fixture.example.test","user":"fixture-user","port":2222,
        "repository":{"label":LABEL,"path":fixture.root.join("repository")}}))
        .unwrap(),
    )
    .unwrap();
    let config = SshStagingConfig {
        ssh_binary: fixture_ssh(&fixture.root, &fixture.resources),
        known_hosts: hosts,
        intent,
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
    };
    let token = consent_token(&artifact);
    let capabilities = discover_ssh_host(&config, &token).await.unwrap();
    assert_eq!(capabilities.target(), target());
    assert_eq!(capabilities.managed_home(), home.to_str().unwrap());
    assert_eq!(
        capabilities.runtime_base(),
        format!("/tmp/gv-{}", rustix::process::geteuid().as_raw())
    );
    let staged = stage_daemon(config, capabilities, Arc::clone(&artifact), &token).await.unwrap();
    let executable = PathBuf::from(staged.executable_path().unwrap());
    let staging_directory = executable.parent().unwrap().to_path_buf();
    let staged_entries: BTreeSet<_> =
        fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    let mut expected_entries = original_entries.clone();
    assert!(expected_entries.insert(staging_directory.file_name().unwrap().to_owned()));
    assert_eq!(staged_entries, expected_entries);
    assert_eq!(fs::read_dir(&staging_directory).unwrap().count(), 1);
    let staged_bytes = fs::read(&executable).unwrap();
    assert_eq!(staged_bytes, image);
    assert_eq!(format!("{:x}", Sha256::digest(&staged_bytes)), fixture.image_digest);
    let output = invoke(&executable, &["--probe"], &[]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    assert!(!output.stdout.is_empty());
    let identity: DaemonProbeIdentity = serde_json::from_slice(&output.stdout).unwrap();
    assert!(identity.is_valid());
    assert_eq!(identity.binary_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(identity.protocol_version, REMOTE_PROTOCOL_VERSION);
    assert_eq!(identity.os, target().os());
    assert_eq!(identity.arch, target().arch());
    staged.cleanup().await.unwrap();
    assert!(!staging_directory.exists());
    let remaining: BTreeSet<_> =
        fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(remaining, original_entries);
    assert_eq!(fs::read(&cache_sentinel).unwrap(), ARTIFACT);
    assert_eq!(fs::symlink_metadata(&cache_sentinel).unwrap().ino(), cache_inode);
    assert_eq!(fs::read(&neighbor).unwrap(), ARTIFACT);
    assert_eq!(fs::read(fixture.root.join("unrelated-artifact")).unwrap(), ARTIFACT);
    assert_eq!(fs::read(bundle.join("gitvane-daemon")).unwrap(), artifact.bytes());
    assert_eq!(
        fs::symlink_metadata(fixture.receipt.executable_path()).unwrap().ino(),
        installed_inode
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(fs::read(fixture.receipt.executable_path()).unwrap())),
        fixture.image_digest
    );
    let repository = git2::Repository::open(fixture.root.join("repository")).unwrap();
    let commit = repository.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.id().to_string(), fixture.sha);
    assert_eq!(commit.tree().unwrap().len(), 1);
}

#[tokio::test]
async fn actual_discovered_native_preparation_authenticates_and_owned_eof_cleans_runtime() {
    let _host_runtime_base = HOST_RUNTIME_BASE.lock().await;
    use providers_remote::prepare_and_launch;
    use shared_types::remote_connect::decode_remote_connect_intent;
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let resources = fixture_resources(&root);
    for name in ["home", "repository", "bundle", "home/.cache"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let home = root.join("home");
    let sentinels = [home.join("unrelated"), home.join(".cache/preserve")];
    for path in &sentinels {
        fs::write(path, ARTIFACT).unwrap();
    }
    let original_inodes: Vec<_> =
        sentinels.iter().map(|path| fs::symlink_metadata(path).unwrap().ino()).collect();
    assert_eq!(original_inodes.len(), 2);
    assert!(!home.join(".gitvane").exists());
    let repository = git2::Repository::init(root.join("repository")).unwrap();
    fs::write(root.join("repository/tracked"), b"automatic native preparation fixture").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("tracked")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    assert_eq!(tree.len(), 1);
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let sha = repository
        .commit(Some("HEAD"), &signature, &signature, "Native preparation fixture", &tree, &[])
        .unwrap()
        .to_string();
    let image = fs::read(DAEMON_BINARY).unwrap();
    assert!(!image.is_empty());
    assert!(image.len() as u64 <= MAX_DAEMON_ARTIFACT_BYTES);
    let digest = format!("{:x}", Sha256::digest(&image));
    let bundle = root.join("bundle");
    fs::write(bundle.join("gitvane-daemon"), &image).unwrap();
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
        "binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,
        "target":target(),"byteLength":image.len(),"sha256":digest});
    fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(fs::read_dir(&bundle).unwrap().count(), 2);
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(&bundle, target(), env!("CARGO_PKG_VERSION")).unwrap(),
    );
    let hosts = root.join("known-hosts");
    fs::write(&hosts, b"populated fixture host-key file\n").unwrap();
    fs::write(root.join("shim-home"), home.to_str().unwrap()).unwrap();
    let intent = decode_remote_connect_intent(
        &serde_json::to_vec(&serde_json::json!({
        "schemaVersion":1,"host":"fixture.example.test","user":"fixture-user","port":2222,
        "repository":{"label":LABEL,"path":root.join("repository")}}))
        .unwrap(),
    )
    .unwrap();
    let config = SshStagingConfig {
        ssh_binary: fixture_ssh(&root, &resources),
        known_hosts: hosts,
        intent: intent.clone(),
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
    };
    let token = consent_token(&artifact);
    let capabilities = discover_ssh_host(&config, &token).await.unwrap();
    let runtime_base = PathBuf::from(capabilities.runtime_base());
    assert_eq!(
        runtime_base,
        PathBuf::from(format!("/tmp/gv-{}", rustix::process::geteuid().as_raw()))
    );
    assert_eq!(capabilities.managed_home(), home.to_str().unwrap());
    assert_eq!(capabilities.target(), target());
    let staged = stage_daemon(config, capabilities, Arc::clone(&artifact), &token).await.unwrap();
    let staged_path = PathBuf::from(staged.executable_path().unwrap());
    assert_eq!(fs::read(&staged_path).unwrap(), image);
    assert!(!home.join(".gitvane").exists(), "no pre-preparation installation fixture");
    let owned = prepare_and_launch(staged, intent).await.unwrap();
    let socket = PathBuf::from(owned.socket_path());
    let runtime = socket.parent().unwrap().to_path_buf();
    assert_eq!(runtime.parent().unwrap(), runtime_base);
    assert!(!staged_path.parent().unwrap().exists());
    let installed = home.join(".gitvane/bin").join(&digest).join("gitvane-daemon");
    let installed_inode = fs::symlink_metadata(&installed).unwrap().ino();
    assert_eq!(fs::read(&installed).unwrap(), image);
    let stream = tokio::time::timeout(DEADLINE, async {
        loop {
            match UnixStream::connect(&socket).await {
                Ok(stream) => break stream,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(error) => panic!("native fixture socket failed: {error}"),
            }
            assert!(owned.is_running());
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    let client = tokio::time::timeout(
        DEADLINE,
        Client::connect_private_stream(
            stream,
            owned.secret(),
            ClientHello {
                protocol_version: REMOTE_PROTOCOL_VERSION,
                client_nonce: HandshakeNonce::try_from(
                    "automatic-native-fixture-nonce-1234".to_owned(),
                )
                .unwrap(),
                client_version: ProtocolText::try_from("native-preparation-test".to_owned())
                    .unwrap(),
            },
            TransportLimits::default(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(owned.expected_version(), env!("CARGO_PKG_VERSION"));
    assert_eq!(client.welcome().daemon_version.as_str(), owned.expected_version());
    assert_eq!(client.repository_grants().repositories.len(), 1);
    assert_eq!(client.repository_grants().repositories[0].label.as_str(), LABEL);
    let response = tokio::time::timeout(
        DEADLINE,
        client.request(
            client.repository_grants().repositories[0].grant_id.clone(),
            ReadOperation::CommitGraph { seed_filter: None }.into(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::Read(ReadResult::CommitGraph(nodes)) => {
                assert_eq!(nodes.len(), 1);
                assert_eq!(nodes[0].sha, sha);
            }
            other => panic!("unexpected native result: {other:?}"),
        },
        other => panic!("unexpected native response: {other:?}"),
    }
    let resources = [
        (runtime.clone(), 0o700),
        (runtime.join("token"), 0o600),
        (runtime.join("config.json"), 0o600),
        (socket, 0o600),
    ];
    let observed: Vec<_> = resources
        .iter()
        .map(|(path, mode)| {
            let metadata = fs::symlink_metadata(path).unwrap();
            assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
            (metadata.mode() & 0o7777, *mode)
        })
        .collect();
    assert_eq!(observed.len(), 4);
    for (actual, expected) in observed {
        assert_eq!(actual, expected);
    }
    assert!(owned.is_running());
    assert!(runtime.is_dir(), "owner channel remains open during client requests");
    let output = tokio::time::timeout(DEADLINE, owned.shutdown()).await.unwrap().unwrap();
    drop(client);
    assert_eq!(output.code, Some(0));
    assert!(!output.stdout.truncated);
    assert!(!output.stderr.truncated);
    assert_nonce_ready(&output.stdout.bytes);
    assert_optional_micro_vm_refusal(&output.stderr.bytes);
    assert!(!runtime.exists());
    assert!(runtime_base.is_dir());
    assert_eq!(fs::symlink_metadata(&installed).unwrap().ino(), installed_inode);
    assert_eq!(format!("{:x}", Sha256::digest(fs::read(&installed).unwrap())), digest);
    assert_eq!(fs::read(bundle.join("gitvane-daemon")).unwrap(), image);
    for (path, inode) in sentinels.iter().zip(original_inodes) {
        assert_eq!(fs::read(path).unwrap(), ARTIFACT);
        assert_eq!(fs::symlink_metadata(path).unwrap().ino(), inode);
    }
    let commit = repository.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.id().to_string(), sha);
    assert_eq!(commit.tree().unwrap().len(), 1);
}

const COORDINATOR_LIMIT: Duration = Duration::from_secs(120);
const FORWARD_LIMIT: Duration = Duration::from_secs(60);
const FORWARD_HELPER: &str = "native_coordinator_forwarder";
const FORWARD_ENV: &str = "GITVANE_FIXTURE_FORWARD";
const ROOT_ENV: &str = "GITVANE_FIXTURE_ROOT";

#[test]
#[ignore]
fn native_coordinator_forwarder() {
    let forward = std::env::var(FORWARD_ENV).unwrap();
    let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
    let (local, remote) = forward.split_once(':').unwrap();
    fs::write(root.join("forward-local"), local).unwrap();
    fs::write(root.join("forward-remote"), remote).unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        use rustix::fs::Mode;
        rustix::process::umask(
            Mode::XUSR
                | Mode::RGRP
                | Mode::WGRP
                | Mode::XGRP
                | Mode::ROTH
                | Mode::WOTH
                | Mode::XOTH,
        );
        let listener = tokio::net::UnixListener::bind(local).unwrap();
        fs::set_permissions(local, fs::Permissions::from_mode(0o600)).unwrap();
        let (mut incoming, _) =
            tokio::time::timeout(FORWARD_LIMIT, listener.accept()).await.unwrap().unwrap();
        let mut outgoing = tokio::time::timeout(FORWARD_LIMIT, async {
            loop {
                match UnixStream::connect(remote).await {
                    Ok(stream) => break stream,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        ) =>
                    {
                        tokio::time::sleep(POLL).await
                    }
                    Err(error) => panic!("native forwarding failed: {error}"),
                }
            }
        })
        .await
        .unwrap();
        let _transferred = tokio::time::timeout(
            FORWARD_LIMIT,
            tokio::io::copy_bidirectional(&mut incoming, &mut outgoing),
        )
        .await
        .unwrap()
        .unwrap();
        tokio::time::sleep(FORWARD_LIMIT).await;
        panic!("owning tunnel did not stop its forwarding child");
    });
}

#[tokio::test]
async fn actual_native_coordinator_authenticates_forwarded_git_read_and_joins_cleanup() {
    let _host_runtime_base = HOST_RUNTIME_BASE.lock().await;
    use providers_remote::{SshConnectConfig, connect_owned_remote};
    use shared_types::remote_connect::decode_remote_connect_intent;
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let resources = fixture_resources(&root);
    for name in ["home", "repository", "bundle", "home/.cache"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let home = root.join("home");
    let sentinels = [home.join("unrelated"), home.join(".cache/preserve")];
    for path in &sentinels {
        fs::write(path, ARTIFACT).unwrap();
    }
    let original_inodes: Vec<_> =
        sentinels.iter().map(|path| fs::symlink_metadata(path).unwrap().ino()).collect();
    assert_eq!(original_inodes.len(), 2);
    assert!(!home.join(".gitvane").exists());
    let repository = git2::Repository::init(root.join("repository")).unwrap();
    fs::write(root.join("repository/tracked"), b"automatic native coordinator fixture").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("tracked")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    assert_eq!(tree.len(), 1);
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let sha = repository
        .commit(Some("HEAD"), &signature, &signature, "Native coordinator fixture", &tree, &[])
        .unwrap()
        .to_string();
    let image = fs::read(DAEMON_BINARY).unwrap();
    assert!(!image.is_empty());
    assert!(image.len() as u64 <= MAX_DAEMON_ARTIFACT_BYTES);
    let digest = format!("{:x}", Sha256::digest(&image));
    let bundle = root.join("bundle");
    fs::write(bundle.join("gitvane-daemon"), &image).unwrap();
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
        "binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,
        "target":target(),"byteLength":image.len(),"sha256":digest});
    fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(fs::read_dir(&bundle).unwrap().count(), 2);
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(&bundle, target(), env!("CARGO_PKG_VERSION")).unwrap(),
    );

    let baseline: BTreeSet<_> =
        fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(baseline.len(), 2);
    assert_eq!(
        baseline,
        [".cache", "unrelated"].into_iter().map(std::ffi::OsString::from).collect()
    );
    let hosts = root.join("coordinator-known-hosts");
    fs::write(&hosts, b"populated fixed SSH fixture trust\n").unwrap();
    fs::write(root.join("shim-home"), home.to_str().unwrap()).unwrap();
    fs::write(root.join("shim-executable"), std::env::current_exe().unwrap().to_str().unwrap())
        .unwrap();
    fs::write(root.join("shim-forward-helper"), FORWARD_HELPER).unwrap();
    let intent = decode_remote_connect_intent(
        &serde_json::to_vec(&serde_json::json!({
            "schemaVersion":1,"host":"fixture.example.test","user":"fixture-user","port":2222,
            "repository":{"label":LABEL,"path":root.join("repository")}
        }))
        .unwrap(),
    )
    .unwrap();
    let config = SshConnectConfig {
        ssh_binary: fixture_ssh(&root, &resources),
        known_hosts: hosts,
        artifacts: vec![Arc::clone(&artifact)],
        rejected_artifacts: Vec::new(),
        client_version: ProtocolText::try_from("native-coordinator-test".to_owned()).unwrap(),
        limits: TransportLimits::default(),
        consent: Arc::new(FixtureDeploymentConsent),
    };
    assert!(!home.join(".gitvane").exists());
    let owned = tokio::time::timeout(
        COORDINATOR_LIMIT,
        connect_owned_remote::<RepositoryOperation, RepositoryResult>(config, intent),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(owned.catalog().repositories().len(), 1);
    assert_eq!(owned.catalog().repositories()[0].label().as_str(), LABEL);
    let client = owned.client().unwrap();
    assert_eq!(client.welcome().daemon_version.as_str(), env!("CARGO_PKG_VERSION"));
    assert_eq!(client.repository_grants().repositories.len(), 1);
    assert_eq!(
        owned.catalog().repositories()[0].grant_id(),
        &client.repository_grants().repositories[0].grant_id
    );
    let response = tokio::time::timeout(
        DEADLINE,
        client.request(
            owned.catalog().repositories()[0].grant_id().clone(),
            ReadOperation::CommitGraph { seed_filter: None }.into(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::Read(ReadResult::CommitGraph(nodes)) => {
                assert_eq!(nodes.len(), 1);
                assert_eq!(nodes[0].sha, sha);
            }
            other => panic!("unexpected native coordinator result: {other:?}"),
        },
        other => panic!("unexpected native coordinator response: {other:?}"),
    }
    let socket = PathBuf::from(fs::read_to_string(root.join("forward-remote")).unwrap());
    let runtime = socket.parent().unwrap().to_path_buf();
    let runtime_base = PathBuf::from(format!("/tmp/gv-{}", rustix::process::geteuid().as_raw()));
    assert_eq!(runtime.parent().unwrap(), runtime_base);
    assert_eq!(socket.file_name().unwrap(), "gitvane.sock");
    let local = PathBuf::from(fs::read_to_string(root.join("forward-local")).unwrap());
    assert!(local.exists());
    assert_eq!(fs::read_dir(&runtime).unwrap().count(), 3);
    let resources = [
        (runtime.clone(), 0o700),
        (runtime.join("token"), 0o600),
        (runtime.join("config.json"), 0o600),
        (socket, 0o600),
    ];
    let observed: Vec<_> = resources
        .iter()
        .map(|(path, mode)| {
            let metadata = fs::symlink_metadata(path).unwrap();
            assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
            (metadata.mode() & 0o7777, *mode)
        })
        .collect();
    assert_eq!(observed.len(), 4);
    for (actual, expected) in observed {
        assert_eq!(actual, expected);
    }
    let token = fs::read(runtime.join("token")).unwrap();
    assert_eq!(token.len(), TOKEN.len());
    let token_hex: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    let commands = fs::read_to_string(root.join("commands")).unwrap();
    assert!(commands.lines().count() >= 4);
    assert!(!commands.contains(&token_hex));
    let installed = home.join(".gitvane/bin").join(&digest).join("gitvane-daemon");
    let installed_inode = fs::symlink_metadata(&installed).unwrap().ino();
    assert_eq!(fs::read(&installed).unwrap(), image);
    let expected: BTreeSet<_> =
        [".cache", "unrelated", ".gitvane"].into_iter().map(std::ffi::OsString::from).collect();
    let connected: BTreeSet<_> =
        fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(connected.len(), expected.len());
    assert_eq!(connected, expected);
    tokio::time::timeout(COORDINATOR_LIMIT, owned.shutdown()).await.unwrap().unwrap();
    assert!(!runtime.exists());
    assert!(!local.parent().unwrap().exists());
    assert!(runtime_base.is_dir());
    let state_after_shutdown =
        fs::symlink_metadata(store::durable_engine_path(&runtime_base.join("gitvane-data")))
            .unwrap();
    assert!(state_after_shutdown.is_file());
    assert_ne!(state_after_shutdown.len(), 0);
    assert_eq!(state_after_shutdown.uid(), rustix::process::geteuid().as_raw());
    let data_directory = fs::symlink_metadata(runtime_base.join("gitvane-data")).unwrap();
    assert!(data_directory.is_dir());
    assert_eq!(data_directory.uid(), rustix::process::geteuid().as_raw());
    assert_eq!(data_directory.mode() & 0o777, 0o700);
    let runtimes_after_shutdown: BTreeSet<_> =
        fs::read_dir(&runtime_base).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert!(runtimes_after_shutdown.contains(std::ffi::OsStr::new("gitvane-data")));
    assert!(!runtimes_after_shutdown.contains(runtime.file_name().unwrap()));
    assert_eq!(fs::symlink_metadata(&installed).unwrap().ino(), installed_inode);
    assert_eq!(format!("{:x}", Sha256::digest(fs::read(&installed).unwrap())), digest);
    assert_eq!(fs::read(bundle.join("gitvane-daemon")).unwrap(), image);
    for (path, inode) in sentinels.iter().zip(original_inodes) {
        assert_eq!(fs::read(path).unwrap(), ARTIFACT);
        assert_eq!(fs::symlink_metadata(path).unwrap().ino(), inode);
    }
    let remaining: BTreeSet<_> =
        fs::read_dir(&home).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(remaining, expected);
    let commit = repository.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.id().to_string(), sha);
    assert_eq!(commit.tree().unwrap().len(), 1);
}
