#![cfg(unix)]

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(15);
const REAP_DEADLINE: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: u64 = 4097;
const POLL: Duration = Duration::from_millis(10);
const DAEMON_BINARY: &str = env!("CARGO_BIN_EXE_gitvane-daemon");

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
fn invoke(binary: &Path, arguments: &[&str], frame: &[u8]) -> Output {
    let mut child = spawn(binary, arguments);
    let mut input = child.0.stdin.take().unwrap();
    if !frame.is_empty() {
        let _ = input.write_all(frame);
    }
    drop(input);
    finish(child)
}

#[test]
fn preparation_flag_is_exclusive_with_probe_and_configuration_paths() {
    let cases = [
        ["--prepare-bootstrap", "--probe"],
        ["--probe", "--prepare-bootstrap"],
        ["--prepare-bootstrap", "--prepare-bootstrap"],
        ["--prepare-bootstrap", "missing-config"],
        ["missing-config", "--prepare-bootstrap"],
    ];
    let outcomes: Vec<_> =
        cases.iter().map(|arguments| invoke(Path::new(DAEMON_BINARY), arguments, &[])).collect();
    assert_eq!(outcomes.len(), 5);
    for output in outcomes {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

#[cfg(not(any(
    all(
        target_os = "linux",
        target_env = "musl",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ),
    all(target_os = "macos", target_arch = "aarch64")
)))]
#[test]
fn unsupported_build_refuses_preparation_without_reading_a_frame() {
    let mut child = spawn(Path::new(DAEMON_BINARY), &["--prepare-bootstrap"]);
    let held_input = child.0.stdin.take().unwrap();
    let output = finish(child);
    drop(held_input);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[cfg(any(
    all(
        target_os = "linux",
        target_env = "musl",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ),
    all(target_os = "macos", target_arch = "aarch64")
))]
mod supported {
    use super::*;
    use sha2::{Digest, Sha256};
    use shared_types::daemon_artifact::{DaemonArtifactTarget, MAX_DAEMON_ARTIFACT_BYTES};
    use shared_types::daemon_bootstrap::{
        BootstrapInstallDisposition, BootstrapToken, DaemonBootstrapReceipt,
        DaemonBootstrapRequest, decode_bootstrap_receipt, decode_bootstrap_request,
        encode_bootstrap_frame,
    };
    use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
    use std::fs::{self, File};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::path::PathBuf;

    const MANAGED_INSTALL_ROOT: &str = "home/.gitvane";
    const BOOTSTRAP_LOCK_FILE: &str = ".bootstrap.lock";
    const STALE_LOCK_GARBAGE: &[u8] = b"pid=999999 host=gone \xff\x00 not-an-owner-record";

    const EXECUTABLE_MODE: u32 = 0o700;

    fn stage_executable(destination: &Path, image: &[u8]) {
        fs::copy(DAEMON_BINARY, destination).unwrap();
        assert_eq!(fs::metadata(destination).unwrap().len(), image.len() as u64);
        assert_eq!(fs::symlink_metadata(destination).unwrap().nlink(), 1);
        fs::set_permissions(destination, fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    }

    struct Fixture {
        _root: tempfile::TempDir,
        root: PathBuf,
        executable: PathBuf,
        image: Vec<u8>,
        wire: serde_json::Value,
    }
    impl Fixture {
        fn new() -> Self {
            #[cfg(target_os = "macos")]
            let temporary = tempfile::tempdir_in("/private/tmp").unwrap();
            #[cfg(not(target_os = "macos"))]
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            for name in ["home", "runtime", "repository"] {
                fs::create_dir(root.join(name)).unwrap();
                fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
            }
            let repo = git2::Repository::init(root.join("repository")).unwrap();
            fs::write(root.join("repository/source.txt"), b"populated preparation fixture\n")
                .unwrap();
            let mut index = repo.index().unwrap();
            index.add_path(Path::new("source.txt")).unwrap();
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
            repo.commit(Some("HEAD"), &signature, &signature, "prepared repository", &tree, &[])
                .unwrap();
            assert_eq!(tree.len(), 1);
            let image = fs::read(DAEMON_BINARY).unwrap();
            assert!(!image.is_empty());
            assert!(image.len() as u64 <= MAX_DAEMON_ARTIFACT_BYTES);
            let executable = root.join("staging-daemon");
            stage_executable(&executable, &image);
            let artifact = serde_json::json!({
                "schemaVersion": 1, "product": "gitvane-daemon", "binaryVersion": env!("CARGO_PKG_VERSION"),
                "protocolVersion": REMOTE_PROTOCOL_VERSION, "target": target(),
                "byteLength": image.len(), "sha256": format!("{:x}", Sha256::digest(&image)),
            });
            let wire = serde_json::json!({
                "schemaVersion": 1, "managedHome": root.join("home"), "runtimeBase": root.join("runtime"),
                "sessionId": "1".repeat(32), "artifactManifestJson": artifact.to_string(),
                "repositories": [{"label": "Prepared repository", "path": root.join("repository")}],
            });
            Self { _root: temporary, root, executable, image, wire }
        }
        fn request(&self) -> DaemonBootstrapRequest {
            decode_bootstrap_request(
                &serde_json::to_vec(&self.wire).unwrap(),
                env!("CARGO_PKG_VERSION"),
            )
            .unwrap()
        }
        fn frame(&self) -> Vec<u8> {
            encode_bootstrap_frame(&self.request(), &BootstrapToken::from_bytes([71; 32]))
                .unwrap()
                .as_bytes()
                .to_vec()
        }
        fn run(&self) -> Output {
            invoke(&self.executable, &["--prepare-bootstrap"], &self.frame())
        }
        fn success(&self) -> DaemonBootstrapReceipt {
            let output = self.run();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            assert!(output.stderr.is_empty());
            assert!(!output.stdout.is_empty());
            decode_bootstrap_receipt(&output.stdout, &self.request()).unwrap()
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_bootstrap_accepts_real_private_tmp_without_following_tmp_symlink() {
        let fixture = Fixture::new();
        assert!(fixture.root.starts_with("/private/tmp"));
        let receipt = fixture.success();
        assert!(receipt.runtime_directory().starts_with("/private/tmp"));
        assert!(Path::new(receipt.executable_path()).is_file());
    }
    fn target() -> DaemonArtifactTarget {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            DaemonArtifactTarget::Aarch64AppleDarwin
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            DaemonArtifactTarget::Aarch64UnknownLinuxMusl
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            DaemonArtifactTarget::X86_64UnknownLinuxMusl
        }
    }
    fn private(path: &Path, mode: u32, regular: bool) {
        let metadata = fs::symlink_metadata(path).unwrap();
        assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
        assert_eq!(metadata.mode() & 0o7777, mode);
        if regular {
            assert!(metadata.is_file());
            assert_eq!(metadata.nlink(), 1);
        } else {
            assert!(metadata.is_dir());
        }
    }

    #[test]
    fn actual_preparation_installs_exact_binary_and_reuses_only_artifact_for_new_runtime() {
        let mut fixture = Fixture::new();
        assert_eq!(fs::read_dir(fixture.root.join("home")).unwrap().count(), 0);
        let first = fixture.success();
        assert_eq!(first.install(), BootstrapInstallDisposition::Installed);
        let installed = Path::new(first.executable_path());
        assert_eq!(fs::read(installed).unwrap(), fixture.image);
        private(installed, 0o700, true);
        private(installed.parent().unwrap(), 0o700, false);
        private(Path::new(first.runtime_directory()), 0o700, false);
        let token = Path::new(first.runtime_directory()).join("token");
        let config = Path::new(first.runtime_directory()).join("config.json");
        private(&token, 0o600, true);
        private(&config, 0o600, true);
        assert_eq!(fs::read(&token).unwrap(), [71; 32]);
        let config_bytes = fs::read(&config).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&config_bytes).unwrap();
        assert_eq!(json["repositories"].as_array().unwrap().len(), 1);
        assert_eq!(json["repositories"][0]["path"], fixture.wire["repositories"][0]["path"]);
        assert!(!Path::new(first.socket_path()).exists());
        let inode = fs::metadata(installed).unwrap().ino();
        fixture.wire["sessionId"] = serde_json::json!("2".repeat(32));
        let second = fixture.success();
        assert_eq!(second.install(), BootstrapInstallDisposition::Reused);
        assert_eq!(fs::metadata(second.executable_path()).unwrap().ino(), inode);
        assert_ne!(first.runtime_directory(), second.runtime_directory());
        assert_eq!(fs::read(config).unwrap(), config_bytes);
        assert_eq!(fs::read(token).unwrap(), [71; 32]);
        assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 2);
        assert_eq!(fs::read_dir(fixture.root.join("home/.gitvane/bin")).unwrap().count(), 1);
    }

    #[test]
    fn closed_receipt_pipe_rolls_back_runtime_but_keeps_published_artifact() {
        let fixture = Fixture::new();
        let mut child = spawn(&fixture.executable, &["--prepare-bootstrap"]);
        drop(child.0.stdout.take().unwrap());
        let mut input = child.0.stdin.take().unwrap();
        input.write_all(&fixture.frame()).unwrap();
        drop(input);
        let end = Instant::now() + DEADLINE;
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(POLL);
        };
        let mut diagnostics = Vec::new();
        child.0.stderr.take().unwrap().take(OUTPUT_LIMIT).read_to_end(&mut diagnostics).unwrap();
        assert!(!status.success());
        assert!(!diagnostics.is_empty());
        assert!(diagnostics.len() < OUTPUT_LIMIT as usize);
        assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 0);
        assert_eq!(fs::read(fixture.request().executable_path()).unwrap(), fixture.image);
        assert_eq!(fs::read_dir(fixture.root.join("home/.gitvane/bin")).unwrap().count(), 1);
    }

    #[test]
    fn blocked_receipt_signals_and_deadline_rollback_real_preparation() {
        use rustix::process::{Pid, Signal, kill_process};
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;
        let mut outcomes = Vec::new();
        for signal in [Some(Signal::TERM), Some(Signal::INT), Some(Signal::HUP), None] {
            let mut fixture = Fixture::new();
            let (mut output, mut held_output) = UnixStream::pair().unwrap();
            output.set_nonblocking(true).unwrap();
            let mut filled = 0;
            loop {
                match output.write(&[0; 4096]) {
                    Ok(count) => {
                        assert!(count > 0);
                        filled += count;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => panic!("could not prefill output: {error}"),
                }
                assert!(filled < 8 * 1024 * 1024);
            }
            loop {
                match output.write(&[0]) {
                    Ok(count) => {
                        assert_eq!(count, 1);
                        filled += count;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => panic!("could not fill output remainder: {error}"),
                }
                assert!(filled < 8 * 1024 * 1024);
            }
            assert!(filled > 0);
            let mut child = Running(
                Command::new(&fixture.executable)
                    .arg("--prepare-bootstrap")
                    .env_clear()
                    .stdin(Stdio::piped())
                    .stdout(Stdio::from(OwnedFd::from(output)))
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut input = child.0.stdin.take().unwrap();
            input.write_all(&fixture.frame()).unwrap();
            drop(input);
            let request = fixture.request();
            let token_path = Path::new(&request.runtime_directory()).join("token");
            let end = Instant::now() + DEADLINE;
            loop {
                if let Ok(token) = fs::read(&token_path)
                    && token == [71; 32]
                {
                    break;
                }
                assert!(
                    child.0.try_wait().unwrap().is_none(),
                    "preparation exited before runtime handshake"
                );
                assert!(Instant::now() < end, "runtime handshake timed out");
                std::thread::sleep(POLL);
            }
            assert_eq!(fs::read_dir(request.runtime_directory()).unwrap().count(), 2);
            assert_eq!(fs::read(request.executable_path()).unwrap(), fixture.image);
            let started = Instant::now();
            if let Some(signal) = signal {
                kill_process(Pid::from_raw(i32::try_from(child.0.id()).unwrap()).unwrap(), signal)
                    .unwrap();
            }
            let status = loop {
                if let Some(status) = child.0.try_wait().unwrap() {
                    break status;
                }
                assert!(Instant::now() < end, "blocked preparation was not reaped");
                std::thread::sleep(POLL);
            };
            assert!(started.elapsed() < Duration::from_secs(10));
            let mut diagnostics = Vec::new();
            child
                .0
                .stderr
                .take()
                .unwrap()
                .take(OUTPUT_LIMIT)
                .read_to_end(&mut diagnostics)
                .unwrap();
            assert!(!diagnostics.is_empty());
            assert!(diagnostics.len() < OUTPUT_LIMIT as usize);
            let expected_operation = match signal {
                Some(_) => "bootstrap operation cancelled failed",
                None => "bootstrap operation stream_deadline failed",
            };
            assert!(
                String::from_utf8_lossy(&diagnostics).contains(expected_operation),
                "unexpected preparation failure: {}",
                String::from_utf8_lossy(&diagnostics)
            );
            held_output.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut captured = Vec::new();
            held_output.read_to_end(&mut captured).unwrap();
            assert_eq!(
                captured.len(),
                filled,
                "unexpected receipt bytes escaped full output channel"
            );
            assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 0);
            assert_eq!(fs::read(request.executable_path()).unwrap(), fixture.image);
            fixture.wire["sessionId"] = serde_json::json!("b".repeat(32));
            assert_eq!(fixture.success().install(), BootstrapInstallDisposition::Reused);
            outcomes.push(status);
        }
        assert_eq!(outcomes.len(), 4);
        for status in outcomes {
            assert!(!status.success());
        }
    }

    #[test]
    fn preparation_uses_running_inode_when_staging_path_is_replaced() {
        let fixture = Fixture::new();
        let mut child = spawn(&fixture.executable, &["--prepare-bootstrap"]);
        fs::rename(&fixture.executable, fixture.root.join("original-executable")).unwrap();
        fs::write(&fixture.executable, b"untrusted replacement").unwrap();
        fs::set_permissions(&fixture.executable, fs::Permissions::from_mode(0o700)).unwrap();
        let mut input = child.0.stdin.take().unwrap();
        input.write_all(&fixture.frame()).unwrap();
        drop(input);
        let output = finish(child);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let receipt = decode_bootstrap_receipt(&output.stdout, &fixture.request()).unwrap();
        assert_eq!(fs::read(receipt.executable_path()).unwrap(), fixture.image);
        assert_eq!(fs::read(&fixture.executable).unwrap(), b"untrusted replacement");
    }

    #[test]
    fn preparation_refuses_existing_runtime_and_busy_permanent_lock() {
        let mut fixture = Fixture::new();
        let first = fixture.success();
        let config = fs::read(Path::new(first.runtime_directory()).join("config.json")).unwrap();
        let collision = fixture.run();
        assert!(!collision.status.success());
        assert!(collision.stdout.is_empty());
        assert_eq!(
            fs::read(Path::new(first.runtime_directory()).join("config.json")).unwrap(),
            config
        );
        fixture.wire["sessionId"] = serde_json::json!("2".repeat(32));
        let lock = File::open(fixture.root.join("home/.gitvane/.bootstrap.lock")).unwrap();
        let inode = lock.metadata().unwrap().ino();
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
        let refused = fixture.run();
        assert!(!refused.status.success());
        assert!(refused.stdout.is_empty());
        assert!(!Path::new(&fixture.request().runtime_directory()).exists());
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock).unwrap();
        drop(lock);
        fixture.success();
        assert_eq!(
            fs::metadata(fixture.root.join("home/.gitvane/.bootstrap.lock")).unwrap().ino(),
            inode
        );
    }

    #[test]
    fn stale_bootstrap_lock_with_garbage_and_no_live_holder_does_not_block_preparation() {
        let fixture = Fixture::new();
        let managed = fixture.root.join(MANAGED_INSTALL_ROOT);
        fs::create_dir(&managed).unwrap();
        fs::set_permissions(&managed, fs::Permissions::from_mode(0o700)).unwrap();
        let path = managed.join(BOOTSTRAP_LOCK_FILE);
        fs::write(&path, STALE_LOCK_GARBAGE).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let holder = File::open(&path).unwrap();
        rustix::fs::flock(&holder, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
        let refused = fixture.run();
        assert!(!refused.status.success());
        assert!(refused.stdout.is_empty());
        assert!(!Path::new(&fixture.request().runtime_directory()).exists());
        drop(holder);
        let receipt = fixture.success();
        assert!(Path::new(receipt.runtime_directory()).is_dir());
        assert_eq!(fs::read(&path).unwrap(), STALE_LOCK_GARBAGE);
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    }

    #[test]
    fn preparation_refuses_unsafe_cached_binary_objects_without_repair() {
        let mut outcomes = Vec::new();
        for kind in ["symlink", "hardlink", "directory", "fifo", "mode", "corrupt"] {
            let mut fixture = Fixture::new();
            let first = fixture.success();
            let executable = Path::new(first.executable_path());
            let backup = fixture.root.join("preserved");
            fs::rename(executable, &backup).unwrap();
            match kind {
                "symlink" => symlink(&backup, executable).unwrap(),
                "hardlink" => fs::hard_link(&backup, executable).unwrap(),
                "directory" => fs::create_dir(executable).unwrap(),
                "fifo" => make_fifo(executable),
                "mode" => {
                    fs::copy(&backup, executable).unwrap();
                    fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
                }
                "corrupt" => {
                    fs::write(executable, vec![0; fixture.image.len()]).unwrap();
                    fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
                }
                _ => panic!("uncovered fixture"),
            }
            fixture.wire["sessionId"] = serde_json::json!("2".repeat(32));
            let before = fs::symlink_metadata(executable).unwrap();
            let output = fixture.run();
            assert_eq!(fs::symlink_metadata(executable).unwrap().ino(), before.ino());
            assert_eq!(fs::read(&backup).unwrap(), fixture.image);
            assert!(!Path::new(&fixture.request().runtime_directory()).exists());
            outcomes.push(output);
        }
        assert_eq!(outcomes.len(), 6);
        for output in outcomes {
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
        }
    }

    #[test]
    fn preparation_refuses_unsafe_parents_and_wrong_manifest_before_runtime_creation() {
        let mut outcomes = Vec::new();
        for kind in [
            "home-mode",
            "runtime-mode",
            "home-symlink",
            "managed-symlink",
            "bin-symlink",
            "digest",
            "target",
            "version",
        ] {
            let mut fixture = Fixture::new();
            match kind {
                "home-mode" => fs::set_permissions(
                    fixture.root.join("home"),
                    fs::Permissions::from_mode(0o777),
                )
                .unwrap(),
                "runtime-mode" => fs::set_permissions(
                    fixture.root.join("runtime"),
                    fs::Permissions::from_mode(0o755),
                )
                .unwrap(),
                "home-symlink" => {
                    fs::rename(fixture.root.join("home"), fixture.root.join("old-home")).unwrap();
                    symlink(fixture.root.join("old-home"), fixture.root.join("home")).unwrap();
                }
                "managed-symlink" => {
                    symlink(fixture.root.join("runtime"), fixture.root.join("home/.gitvane"))
                        .unwrap()
                }
                "bin-symlink" => {
                    fs::create_dir(fixture.root.join("home/.gitvane")).unwrap();
                    fs::set_permissions(
                        fixture.root.join("home/.gitvane"),
                        fs::Permissions::from_mode(0o700),
                    )
                    .unwrap();
                    symlink(fixture.root.join("runtime"), fixture.root.join("home/.gitvane/bin"))
                        .unwrap();
                }
                "digest" | "target" | "version" => {
                    let mut artifact: serde_json::Value = serde_json::from_str(
                        fixture.wire["artifactManifestJson"].as_str().unwrap(),
                    )
                    .unwrap();
                    match kind {
                        "digest" => artifact["sha256"] = serde_json::json!("a".repeat(64)),
                        "target" => {
                            artifact["target"] = serde_json::json!(if target()
                                == DaemonArtifactTarget::Aarch64UnknownLinuxMusl
                            {
                                DaemonArtifactTarget::X86_64UnknownLinuxMusl
                            } else {
                                DaemonArtifactTarget::Aarch64UnknownLinuxMusl
                            })
                        }
                        "version" => artifact["binaryVersion"] = serde_json::json!("99.0.0"),
                        _ => unreachable!(),
                    }
                    fixture.wire["artifactManifestJson"] = serde_json::json!(artifact.to_string());
                }
                _ => panic!("uncovered fixture"),
            }
            let json = serde_json::to_vec(&fixture.wire).unwrap();
            let mut frame = (json.len() as u32).to_be_bytes().to_vec();
            frame.extend_from_slice(&json);
            frame.extend_from_slice(&[71; 32]);
            let output = invoke(&fixture.executable, &["--prepare-bootstrap"], &frame);
            assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 0);
            outcomes.push(output);
        }
        assert_eq!(outcomes.len(), 8);
        for output in outcomes {
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
        }
    }

    #[test]
    fn preparation_bounds_secret_input_and_withheld_eof_without_creating_state() {
        let fixture = Fixture::new();
        let frame = fixture.frame();
        let truncated =
            invoke(&fixture.executable, &["--prepare-bootstrap"], &frame[..frame.len() - 1]);
        assert!(!truncated.status.success());
        let oversized =
            invoke(&fixture.executable, &["--prepare-bootstrap"], &u32::MAX.to_be_bytes());
        assert!(!oversized.status.success());
        let mut child = spawn(&fixture.executable, &["--prepare-bootstrap"]);
        let mut held_input = child.0.stdin.take().unwrap();
        held_input.write_all(&frame).unwrap();
        let started = Instant::now();
        let output = finish(child);
        drop(held_input);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(fs::read_dir(fixture.root.join("home")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 0);
    }

    #[test]
    fn progressing_bootstrap_frame_completes_after_initial_deadline() {
        const DELIVERY_INTERVAL: Duration = Duration::from_secs(3);
        let fixture = Fixture::new();
        let frame = fixture.frame();
        let first = frame.len() / 3;
        let second = first * 2;
        let mut child = spawn(&fixture.executable, &["--prepare-bootstrap"]);
        let mut input = child.0.stdin.take().unwrap();
        let started = Instant::now();
        input.write_all(&frame[..first]).unwrap();
        std::thread::sleep(DELIVERY_INTERVAL);
        input.write_all(&frame[first..second]).unwrap();
        std::thread::sleep(DELIVERY_INTERVAL);
        input.write_all(&frame[second..]).unwrap();
        drop(input);
        assert!(started.elapsed() > Duration::from_secs(5));
        let output = finish(child);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.stderr.is_empty());
        let receipt = decode_bootstrap_receipt(&output.stdout, &fixture.request()).unwrap();
        assert_eq!(fs::read(receipt.executable_path()).unwrap(), fixture.image);
    }

    const FIFO_PERMISSIONS: libc::mode_t = 0o700;

    fn make_fifo(path: &std::path::Path) {
        let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))
            .expect("fifo path");
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
    }
}
