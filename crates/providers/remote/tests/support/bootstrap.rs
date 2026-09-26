use super::*;
use sha2::{Digest, Sha256};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::daemon_bootstrap::{
    decode_bootstrap_frame, decode_bootstrap_request, encode_bootstrap_receipt,
    BootstrapInstallDisposition, DaemonBootstrapReceipt, BOOTSTRAP_TOKEN_BYTES,
};
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_consent::RemoteDeploymentTarget;
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
pub const WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");
pub const PIPE_CAPACITY_BYTES: i32 = 4096;
const F_GETPIPE_SZ: i32 = 1032;
const FIONREAD: usize = 0x541b;
const LONG_REPOSITORY_SEGMENTS: usize = 38;
const REPOSITORY_SEGMENT_BYTES: usize = 100;
const LONG_REPOSITORY_LABEL_BYTES: usize = 256;
const REQUEST_REPOSITORIES_KEY: &[u8] = b",\"repositories\":";
unsafe extern "C" {
    fn fcntl(fd: i32, operation: i32, ...) -> i32;
    fn ioctl(fd: i32, operation: usize, ...) -> i32;
}
pub struct Fixture {
    pub root: tempfile::TempDir,
    pub config: SshStagingConfig,
    artifact: Arc<VerifiedDaemonArtifact>,
}
fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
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
impl Fixture {
    pub fn new(mode: &str, helper: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        fs::create_dir(&home).unwrap();
        for directory in [root.path(), home.as_path()] {
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let repo = root.path().join("repository");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("tracked"), b"populated repository intent").unwrap();
        let target = match std::env::consts::ARCH {
            "aarch64" => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
            "x86_64" => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
            other => panic!("unsupported fixture architecture {other}"),
        };
        let probe = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon","binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,"os":"linux","arch":target.arch()});
        let image = format!("#!/bin/sh\ncase \"$1\" in\n--probe) printf '%s\\n' '{probe}';;\n--prepare-bootstrap|--serve-owned) FIXTURE_ACTION=\"$1\" FIXTURE_RUNTIME=\"${{2-}}\" FIXTURE_MODE='{mode}' FIXTURE_ROOT={} exec {} --exact '{helper}' --ignored --nocapture 3>&1 >/dev/null;;\n*) exit 99;;\nesac\n", quote(root.path()), quote(&std::env::current_exe().unwrap()));
        let bundle = root.path().join("bundle");
        fs::create_dir(&bundle).unwrap();
        fs::write(bundle.join("gitvane-daemon"), &image).unwrap();
        let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon","binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":REMOTE_PROTOCOL_VERSION,"target":target,"byteLength":image.len(),"sha256":format!("{:x}",Sha256::digest(image.as_bytes()))});
        fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        let artifact = Arc::new(
            verify_daemon_artifact_bundle(&bundle, target, env!("CARGO_PKG_VERSION")).unwrap(),
        );
        let ssh_binary = PathBuf::from(SSH_SHIM);
        let known_hosts = root.path().join("known_hosts");
        fs::write(&known_hosts, b"populated fixture host\n").unwrap();
        let intent = decode_remote_connect_intent(&serde_json::to_vec(&serde_json::json!({"schemaVersion":1,"host":"fixture.example.test","user":"fixture","port":2222,"repository":{"label":"Fixture","path":repo}})).unwrap()).unwrap();
        Self {
            root,
            config: SshStagingConfig {
                ssh_binary,
                known_hosts,
                intent,
                bootstrap_pipe_capacity_bytes: None,
            },
            artifact,
        }
    }
    fn token(&self) -> DeploymentConsentToken {
        let target = RemoteDeploymentTarget::new(
            "fixture.example.test".to_owned(),
            Some("fixture".to_owned()),
            2222,
        )
        .unwrap();
        let request =
            daemon_deployment_consent_request(target, std::slice::from_ref(&self.artifact))
                .unwrap();
        Grant.authorize(&request).unwrap()
    }
    pub async fn staged(&self) -> StagedDaemon {
        let capabilities = discover_ssh_host(&self.config, &self.token()).await.unwrap();
        let staged = stage_daemon(
            self.config.clone(),
            capabilities,
            Arc::clone(&self.artifact),
            &self.token(),
        )
        .await
        .unwrap();
        assert_eq!(self.stages().len(), 1);
        staged
    }
    pub fn long_repository(&mut self) {
        let mut repository = self.root.path().join("repository");
        for _ in 0..LONG_REPOSITORY_SEGMENTS {
            repository.push("r".repeat(REPOSITORY_SEGMENT_BYTES));
        }
        fs::create_dir_all(&repository).unwrap();
        fs::write(repository.join("tracked"), b"populated repository intent").unwrap();
        self.config.intent = decode_remote_connect_intent(
            &serde_json::to_vec(&serde_json::json!({"schemaVersion":1,"host":"fixture.example.test","user":"fixture","port":2222,"repository":{"label":"L".repeat(LONG_REPOSITORY_LABEL_BYTES),"path":repository}})).unwrap(),
        )
        .unwrap();
    }
    pub fn stages(&self) -> Vec<PathBuf> {
        fs::read_dir(self.root.path().join("home"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name().unwrap().to_str().unwrap().starts_with(".gitvane-stage-")
            })
            .collect()
    }
    pub async fn marker(&self, name: &str) {
        tokio::time::timeout(WAIT, async {
            while !self.root.path().join(name).exists() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
    }
    pub async fn no_stage(&self) {
        tokio::time::timeout(WAIT, async {
            while !self.stages().is_empty() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
    }
    pub fn runtime(&self) -> PathBuf {
        PathBuf::from(fs::read_to_string(self.root.path().join("runtime-path")).unwrap())
    }
}
pub fn default_pipe_capacity() -> i32 {
    let mut child =
        Command::new("/bin/cat").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let input = child.stdin.take().unwrap();
    let capacity = unsafe { fcntl(input.as_raw_fd(), F_GETPIPE_SZ) };
    assert!(capacity > 0);
    drop(input);
    assert!(child.wait().unwrap().success());
    capacity
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _release = fs::write(self.root.path().join("release"), b"release");
        let _holder_release = fs::write(self.root.path().join("holder-release"), b"release");
        if let Ok(path) = fs::read_to_string(self.root.path().join("runtime-path")) {
            let _cleanup = fs::remove_dir_all(path);
        }
    }
}
pub fn helper() {
    let root = PathBuf::from(std::env::var("FIXTURE_ROOT").unwrap());
    let action = std::env::var("FIXTURE_ACTION").unwrap();
    if action == "--serve-owned" {
        let runtime = PathBuf::from(std::env::var("FIXTURE_RUNTIME").unwrap());
        assert_eq!(fs::read_dir(&runtime).unwrap().count(), 2);
        fs::write(root.join("serving"), b"started").unwrap();
        fs::write(
            root.join(format!("serving-{}", runtime.file_name().unwrap().to_str().unwrap())),
            b"started",
        )
        .unwrap();
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty());
        if root.join("serve-cleanup-gate").exists() {
            fs::write(root.join("cleanup-ready"), b"waiting").unwrap();
            let deadline = Instant::now() + WAIT;
            while !root.join("release").exists() && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            assert!(root.join("release").exists());
        }
        fs::remove_file(runtime.join("token")).unwrap();
        fs::remove_file(runtime.join("config.json")).unwrap();
        fs::remove_dir(runtime).unwrap();
        fs::write(root.join("stopped"), b"observed eof").unwrap();
        return;
    }
    assert_eq!(action, "--prepare-bootstrap");
    let mode = std::env::var("FIXTURE_MODE").unwrap();
    let mut frame = Vec::new();
    if mode == "pipe-default" {
        let capacity = unsafe { fcntl(std::io::stdin().as_raw_fd(), F_GETPIPE_SZ) };
        assert!(capacity > 0);
        fs::write(root.join("bootstrap-pipe-capacity"), capacity.to_string()).unwrap();
    }
    if mode == "early-blocked" {
        let stdin = std::io::stdin();
        let fd = stdin.as_raw_fd();
        assert_eq!(unsafe { fcntl(fd, F_GETPIPE_SZ) }, PIPE_CAPACITY_BYTES);
        let mut header = [0; 4];
        std::io::stdin().read_exact(&mut header).unwrap();
        let length = u32::from_be_bytes(header) as usize;
        let mut request_bytes = Vec::new();
        let mut byte = [0];
        while !request_bytes.ends_with(REQUEST_REPOSITORIES_KEY) {
            std::io::stdin().read_exact(&mut byte).unwrap();
            request_bytes.push(byte[0]);
            assert!(request_bytes.len() < length);
        }
        let mut receipt_request = request_bytes.clone();
        receipt_request.extend_from_slice(
            serde_json::to_string(
                &serde_json::json!([{"label":"Fixture","path":root.join("repository")}]),
            )
            .unwrap()
            .as_bytes(),
        );
        receipt_request.push(b'}');
        let request =
            decode_bootstrap_request(&receipt_request, env!("CARGO_PKG_VERSION")).unwrap();
        let deadline = Instant::now() + WAIT;
        loop {
            let mut available = 0;
            assert_eq!(unsafe { ioctl(fd, FIONREAD, &mut available) }, 0);
            if available == PIPE_CAPACITY_BYTES {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(POLL);
        }
        let remaining = length - request_bytes.len() + BOOTSTRAP_TOKEN_BYTES;
        assert!(remaining > PIPE_CAPACITY_BYTES as usize);
        fs::write(root.join("writer-blocked"), remaining.to_string()).unwrap();
        let deadline = Instant::now() + WAIT;
        while !root.join("send-receipt").exists() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        assert!(root.join("send-receipt").exists());
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "exec 3>&-; while [ ! -f \"$1\" ]; do sleep {}; done; printf done > \"$2\"",
                POLL.as_secs_f64()
            ))
            .arg("sh")
            .arg(root.join("holder-release"))
            .arg(root.join("holder-done"))
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let receipt =
            DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed);
        let mut output = unsafe { fs::File::from_raw_fd(3) };
        output.write_all(&encode_bootstrap_receipt(&receipt).unwrap()).unwrap();
        output.flush().unwrap();
        fs::write(root.join("receipt-while-writer-blocked"), remaining.to_string()).unwrap();
        let deadline = Instant::now() + WAIT;
        while !root.join("release").exists() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        assert!(root.join("release").exists());
        return;
    } else {
        std::io::stdin().read_to_end(&mut frame).unwrap();
    }
    let (request, token) =
        decode_bootstrap_frame(&frame, env!("CARGO_PKG_VERSION")).unwrap().into_parts();
    fs::write(root.join("session-id"), request.session_id()).unwrap();
    assert_eq!(request.repositories().len(), 1);
    assert_eq!(fs::read_dir(request.repositories()[0].path()).unwrap().count(), 1);
    let runtime = PathBuf::from(request.runtime_directory());
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(runtime.join("token"), token.as_bytes()).unwrap();
    fs::write(runtime.join("config.json"), request.runtime_config_json()).unwrap();
    for name in ["token", "config.json"] {
        fs::set_permissions(runtime.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(root.join("runtime-path"), runtime.to_str().unwrap()).unwrap();
    let executable = PathBuf::from(request.executable_path());
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::copy(root.join("bundle/gitvane-daemon"), &executable).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.join("prepared"), b"created").unwrap();
    if mode == "held" {
        let deadline = Instant::now() + WAIT;
        while !root.join("release").exists() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        assert!(root.join("release").exists());
    }
    let receipt =
        DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed);
    let mut bytes = encode_bootstrap_receipt(&receipt).unwrap();
    match mode.as_str() {
        "lost" => bytes.clear(),
        "wrong" => {
            let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            value["sessionId"] = serde_json::json!("f".repeat(32));
            bytes = serde_json::to_vec(&value).unwrap();
        }
        "normal" | "nonzero" | "held" | "early-blocked" | "pipe-default" => (),
        _ => panic!("unknown fixture mode"),
    }
    if mode != "early-blocked" {
        let mut output = unsafe { fs::File::from_raw_fd(3) };
        output.write_all(&bytes).unwrap();
        output.flush().unwrap();
    }
    if mode == "nonzero" {
        std::process::exit(42);
    }
}
