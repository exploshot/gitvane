#![cfg(unix)]

use shared_types::daemon_probe::{
    DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, DaemonProbeIdentity, MAX_DAEMON_PROBE_BYTES,
};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn invoke(root: &Path, arguments: &[&str]) -> Output {
    let mut child = Running(
        Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"))
            .args(arguments)
            .env_clear()
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(started.elapsed() < DEADLINE, "daemon did not exit: {arguments:?}");
        std::thread::sleep(POLL_INTERVAL);
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child.0.stdout.take().unwrap().read_to_end(&mut stdout).unwrap();
    child.0.stderr.take().unwrap().read_to_end(&mut stderr).unwrap();
    Output { status, stdout, stderr }
}

#[test]
fn probe_is_config_free_exits_and_prints_only_one_bounded_identity_line() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.json");
    std::fs::write(&config, b"invalid configuration must not be read").unwrap();
    let before = std::fs::read_dir(root.path()).unwrap().count();
    assert_eq!(before, 1);
    let output = invoke(root.path(), &["--probe"]);
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stderr.is_empty());
    assert!(!output.stdout.is_empty());
    assert!(output.stdout.len() <= MAX_DAEMON_PROBE_BYTES);
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    assert_eq!(output.stdout.iter().filter(|byte| **byte == b'\n').count(), 1);
    let identity: DaemonProbeIdentity = serde_json::from_slice(&output.stdout).unwrap();
    assert!(identity.is_valid());
    assert_eq!(identity.schema_version, DAEMON_PROBE_SCHEMA_VERSION);
    assert_eq!(identity.product, DAEMON_PROBE_PRODUCT);
    assert_eq!(identity.binary_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(identity.protocol_version, REMOTE_PROTOCOL_VERSION);
    assert_eq!(identity.os, std::env::consts::OS);
    assert_eq!(identity.arch, std::env::consts::ARCH);
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), before);
    assert_eq!(std::fs::read(&config).unwrap(), b"invalid configuration must not be read");
}

#[test]
fn probe_requires_exactly_one_argument_and_invalid_config_still_refuses_startup() {
    let root = tempfile::tempdir().unwrap();
    let cases: &[&[&str]] = &[
        &[],
        &["--probe", "extra"],
        &["--probe", "--probe"],
        &["--probe=true"],
        &["missing-config"],
        &["missing-config", "--probe"],
    ];
    assert_eq!(cases.len(), 6);
    for arguments in cases {
        let output = invoke(root.path(), arguments);
        assert!(!output.status.success(), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
        assert!(!output.stderr.is_empty(), "{arguments:?}");
    }
}

#[test]
fn version_is_config_free_and_matches_the_build_identity() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    let output = invoke(root.path(), &["--version"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert!(!output.stdout.is_empty());
    assert_eq!(
        output.stdout,
        format!(
            "{}\n",
            gitvane_core::build_identity::version_label(option_env!("GITVANE_BUILD_COMMIT"))
        )
        .as_bytes()
    );
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);

    let config = root.path().join("config.json");
    let invalid_config = b"invalid configuration must not be read";
    std::fs::write(&config, invalid_config).unwrap();
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    let output = invoke(root.path(), &["--version"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert_eq!(
        output.stdout,
        format!(
            "{}\n",
            gitvane_core::build_identity::version_label(option_env!("GITVANE_BUILD_COMMIT"))
        )
        .as_bytes()
    );
    assert_eq!(std::fs::read(&config).unwrap(), invalid_config);
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn version_rejects_extra_arguments_and_mixed_discovery_flags() {
    let root = tempfile::tempdir().unwrap();
    let cases: &[&[&str]] = &[
        &["--version", "extra"],
        &["--version", "--version"],
        &["--version", "--probe"],
        &["--probe", "--version"],
        &["--version=true"],
        &["missing-config", "--version"],
        &["--version", "missing-config"],
    ];
    assert_eq!(cases.len(), 7);
    for arguments in cases {
        let output = invoke(root.path(), arguments);
        assert!(!output.status.success(), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
        assert!(!output.stderr.is_empty(), "{arguments:?}");
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}
