#![cfg(unix)]

use std::io::Write;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use providers_remote::{DaemonProbeState, SshProbeConfig, probe_daemon};
use shared_errors::SshProbeError;
use shared_types::daemon_probe::{
    DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, DaemonProbeIdentity, MAX_DAEMON_PROBE_BYTES,
};
use shared_types::remote_connect::SSH_CONFIG_PORT;

const ROOT_ENV: &str = "GITVANE_FIXTURE_ROOT";
const MODE_ENV: &str = "GITVANE_FIXTURE_MODE";
const HELPER: &str = "ssh_probe_helper";
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");
const FIXTURES_DIRECTORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const DAEMON_PROBE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/daemon-probe.sh");
const NOT_EXECUTABLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/not-executable");
const ABSENT_INTERPRETER: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/absent-interpreter.sh");
const DEADLINE: Duration = Duration::from_secs(15);
const SHORT_DEADLINE: Duration = Duration::from_secs(2);
const STDERR_LIMIT: usize = 16 * 1024;
const MISSING: &str = "GITVANE_DAEMON_ABSENT_V1\n";

fn identity() -> DaemonProbeIdentity {
    DaemonProbeIdentity {
        schema_version: DAEMON_PROBE_SCHEMA_VERSION,
        product: DAEMON_PROBE_PRODUCT.to_owned(),
        binary_version: "1.2.3".into(),
        protocol_version: 1,
        os: "linux".into(),
        arch: "x86_64".into(),
    }
}

struct Fixture {
    root: tempfile::TempDir,
    binary: PathBuf,
    known_hosts: PathBuf,
    remote_binary: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(holder) = std::fs::read_to_string(self.root.path().join("holder")) {
            let _cleanup = std::process::Command::new("kill")
                .args(["-KILL", holder.trim()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

impl Fixture {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("ssh-shim.sh");
        std::os::unix::fs::symlink(SSH_SHIM, &binary).unwrap();
        let known_hosts = root.path().join("known_hosts");
        let remote_binary = root.path().join("daemon");
        std::fs::write(&known_hosts, "fixture key\n").unwrap();
        std::fs::write(root.path().join("identity"), serde_json::to_vec(&identity()).unwrap())
            .unwrap();
        std::fs::write(
            root.path().join("shim-executable"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        std::fs::write(root.path().join("shim-helper"), HELPER).unwrap();
        std::fs::write(root.path().join("shim-mode"), mode).unwrap();
        std::fs::write(root.path().join("shim-descriptor"), b"armed").unwrap();
        Self { root, binary, known_hosts, remote_binary }
    }

    fn config(&self) -> SshProbeConfig {
        SshProbeConfig {
            ssh_binary: self.binary.clone(),
            known_hosts: self.known_hosts.clone(),
            host: "fixture.example.test".into(),
            user: Some("fixture-user".into()),
            port: 2222,
            remote_binary: self.remote_binary.clone(),
            timeout: DEADLINE,
        }
    }

    fn arguments(&self) -> Vec<String> {
        let bytes = std::fs::read(self.root.path().join("argv")).unwrap();
        let arguments: Vec<_> = bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8(part.to_vec()).unwrap())
            .collect();
        assert!(arguments.len() > 20);
        arguments
    }

    fn daemon_output(&mut self, contents: &str) {
        std::fs::write(self.root.path().join("daemon-output"), contents).unwrap();
        self.remote_binary = PathBuf::from(DAEMON_PROBE);
    }

    fn daemon_exit(&mut self, code: i32) {
        std::fs::write(self.root.path().join("daemon-exit"), code.to_string()).unwrap();
        self.remote_binary = PathBuf::from(DAEMON_PROBE);
    }
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

#[test]
#[ignore = "child process fixture launched only by the executable wrapper"]
fn ssh_probe_helper() {
    let output = unsafe { OwnedFd::from_raw_fd(3) };
    let mut stdout = unsafe { OwnedFd::from_raw_fd(1) };
    rustix::io::dup2(&output, &mut stdout).unwrap();
    let _stdout_owned_by_process = stdout.into_raw_fd();
    drop(output);
    let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
    let mode = std::env::var(MODE_ENV).unwrap();
    std::fs::write(root.join("pid"), std::process::id().to_string()).unwrap();
    match mode.as_str() {
        "shell" => {
            let args = std::fs::read(root.join("argv")).unwrap();
            let args: Vec<_> =
                args.split(|byte| *byte == 0).filter(|part| !part.is_empty()).collect();
            let command = std::str::from_utf8(args.last().unwrap()).unwrap();
            let error = std::process::Command::new("sh").args(["-c", command]).exec();
            panic!("remote shell fixture failed: {error}");
        }
        "stall" => loop {
            std::thread::sleep(Duration::from_secs(1));
        },
        "exit127" => std::process::exit(127),
        "exit255" => {
            print!("{MISSING}");
            std::io::stdout().flush().unwrap();
            std::process::exit(255);
        }
        "overflow" => {
            std::io::stdout().write_all(&vec![b'x'; MAX_DAEMON_PROBE_BYTES + 1]).unwrap();
        }
        "malformed" => {
            print!("not JSON");
        }
        "trailing" => {
            std::io::stdout().write_all(&std::fs::read(root.join("identity")).unwrap()).unwrap();
            print!(" {{}}");
        }
        "flood" => {
            std::io::stderr().write_all(&vec![b'x'; STDERR_LIMIT * 4]).unwrap();
            std::io::stderr().write_all(b"bounded-tail").unwrap();
            std::io::stderr().flush().unwrap();
            std::io::stdout().write_all(&std::fs::read(root.join("identity")).unwrap()).unwrap();
        }
        "inherited" => {
            #[allow(
                clippy::zombie_processes,
                reason = "NGG-241: fixture requires a descendant to outlive the direct SSH child"
            )]
            let holder = std::process::Command::new("sleep")
                .arg("30")
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit())
                .spawn()
                .unwrap();
            std::fs::write(root.join("holder"), holder.id().to_string()).unwrap();
            std::io::stdout().write_all(&std::fs::read(root.join("identity")).unwrap()).unwrap();
        }
        "ready" => {
            std::io::stdout().write_all(&std::fs::read(root.join("identity")).unwrap()).unwrap();
        }
        other => panic!("unknown helper mode: {other}"),
    }
    std::io::stdout().flush().unwrap();
    std::process::exit(0);
}

#[tokio::test]
async fn compatible_probe_uses_fixed_command_and_strict_ssh_options() {
    let mut fixture = Fixture::new("shell");
    let json = serde_json::to_string(&identity()).unwrap();
    fixture.daemon_output(&format!("{json}\n"));
    let result = probe_daemon(fixture.config(), identity()).await.unwrap();
    assert_eq!(result.state, DaemonProbeState::Compatible { identity: identity() });
    let args = fixture.arguments();
    assert_eq!(args[0], "-T");
    assert!(!args.iter().any(|argument| argument == "-F"));
    for option in [
        "StrictHostKeyChecking=yes",
        "BatchMode=yes",
        "UpdateHostKeys=no",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ControlMaster=no",
        "ControlPath=none",
        "PermitLocalCommand=no",
        "RemoteCommand=none",
        "ForkAfterAuthentication=no",
        "ConnectTimeout=10",
        "ServerAliveInterval=5",
        "ServerAliveCountMax=3",
    ] {
        assert!(args.windows(2).any(|pair| pair == ["-o", option]), "{option}");
    }
    assert!(args.windows(2).any(|pair| pair == ["-p", "2222"]));
    assert!(args.windows(2).any(|pair| pair == ["-l", "fixture-user"]));
    assert!(!args.iter().any(|arg| matches!(arg.as_str(), "-N" | "-L" | "-t")));
    assert_eq!(args[args.len() - 3], "--");
    assert_eq!(args[args.len() - 2], "fixture.example.test");
    let remote = args.last().unwrap();
    assert!(remote.starts_with("sh -c '"));
    assert_eq!(fixture.remote_binary, Path::new(DAEMON_PROBE));
    assert!(remote.ends_with(&format!(
        " sh {} {}",
        quote(Path::new(DAEMON_PROBE)),
        quote(Path::new(FIXTURES_DIRECTORY))
    )));
    assert!(!fixture.root.path().join("gitvane.sock").exists());
}

#[tokio::test]
async fn configured_port_and_known_hosts_remain_available_to_ssh() {
    let mut fixture = Fixture::new("shell");
    let json = serde_json::to_string(&identity()).unwrap();
    fixture.daemon_output(&format!("{json}\n"));
    let mut config = fixture.config();
    config.port = SSH_CONFIG_PORT;
    config.known_hosts = fixture.root.path().join("absent_default_known_hosts");
    let result = probe_daemon(config, identity()).await.unwrap();
    assert_eq!(result.state, DaemonProbeState::Compatible { identity: identity() });
    let arguments = fixture.arguments();
    assert!(!arguments.iter().any(|argument| argument == "-p"));
    assert!(!arguments.iter().any(|argument| argument.starts_with("UserKnownHostsFile=")));
    assert!(!arguments.iter().any(|argument| argument == "-F"));
    assert!(arguments.iter().any(|argument| argument == "StrictHostKeyChecking=yes"));
}

#[tokio::test]
async fn explicit_port_does_not_override_configured_known_hosts_file() {
    let mut fixture = Fixture::new("shell");
    let json = serde_json::to_string(&identity()).unwrap();
    fixture.daemon_output(&format!("{json}\n"));
    probe_daemon(fixture.config(), identity()).await.unwrap();
    let arguments = fixture.arguments();
    assert!(arguments.windows(2).any(|pair| pair == ["-p", "2222"]));
    assert!(!arguments.iter().any(|argument| argument.starts_with("UserKnownHostsFile=")));
    assert!(arguments.iter().any(|argument| argument == "StrictHostKeyChecking=yes"));
}

#[tokio::test]
async fn configured_identity_and_proxy_jump_remain_available_to_ssh() {
    let fixture = Fixture::new("ready");
    let mut probe_config = fixture.config();
    probe_config.host = "configured-box".into();
    probe_config.port = SSH_CONFIG_PORT;
    let result = probe_daemon(probe_config, identity()).await.unwrap();
    assert_eq!(result.state, DaemonProbeState::Compatible { identity: identity() });
    let args = fixture.arguments();
    assert!(!args.iter().any(|argument| argument == "-F"));
    let host_index = args.iter().position(|argument| argument == "--").unwrap();
    assert_eq!(args[host_index + 1], "configured-box");

    let config = fixture.root.path().join("ssh_config");
    let identity_file = fixture.root.path().join("required_identity");
    let configured_known_hosts = fixture.root.path().join("configured_known_hosts");
    std::fs::write(
        &config,
        format!(
            "Host *\n  Port 2244\nHost configured-box\n  HostName fixture.example.test\n  IdentityFile {}\n  ProxyJump jump.example.test\n  UserKnownHostsFile {}\n",
            identity_file.display(), configured_known_hosts.display()
        ),
    )
    .unwrap();
    let output = std::process::Command::new("ssh")
        .arg("-G")
        .arg("-F")
        .arg(&config)
        .args(&args[..host_index])
        .arg(&args[host_index + 1])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let effective = String::from_utf8(output.stdout).unwrap();
    assert!(effective.lines().any(|line| line == "hostname fixture.example.test"));
    assert!(
        effective.lines().any(|line| line == format!("identityfile {}", identity_file.display()))
    );
    assert!(effective.lines().any(|line| line == "proxyjump jump.example.test"));
    assert!(effective.lines().any(|line| line == "port 2244"));
    assert!(
        effective
            .lines()
            .any(|line| line == format!("userknownhostsfile {}", configured_known_hosts.display()))
    );
}

#[tokio::test]
async fn fixed_shell_distinguishes_absence_permissions_symlinks_and_exec_errors() {
    let mut fixture = Fixture::new("shell");
    assert_eq!(
        probe_daemon(fixture.config(), identity()).await.unwrap().state,
        DaemonProbeState::Missing
    );
    fixture.remote_binary = PathBuf::from(NOT_EXECUTABLE);
    assert!(matches!(
        probe_daemon(fixture.config(), identity()).await,
        Err(SshProbeError::Exited { code: Some(126), .. })
    ));
    fixture.daemon_exit(127);
    assert!(matches!(
        probe_daemon(fixture.config(), identity()).await,
        Err(SshProbeError::Exited { code: Some(127), .. })
    ));
    let dangling = fixture.root.path().join("daemon-link");
    std::os::unix::fs::symlink(fixture.root.path().join("absent"), &dangling).unwrap();
    fixture.remote_binary = dangling;
    assert!(matches!(
        probe_daemon(fixture.config(), identity()).await,
        Err(SshProbeError::Exited { code: Some(126), .. })
    ));
    let mut config = fixture.config();
    config.remote_binary = fixture.root.path().join("absent-parent/daemon");
    assert!(matches!(
        probe_daemon(config, identity()).await,
        Err(SshProbeError::Exited { code: Some(126), .. })
    ));
}

#[tokio::test]
async fn recognized_identity_mismatches_require_replacement() {
    let fixture = Fixture::new("ready");
    let variants = ["binary_version", "protocol_version", "os", "arch"];
    assert!(!variants.is_empty());
    for field in variants {
        let mut installed = identity();
        match field {
            "binary_version" => installed.binary_version = "9.0.0".into(),
            "protocol_version" => installed.protocol_version += 1,
            "os" => installed.os = "macos".into(),
            "arch" => installed.arch = "aarch64".into(),
            _ => unreachable!(),
        }
        std::fs::write(
            fixture.root.path().join("identity"),
            serde_json::to_vec(&installed).unwrap(),
        )
        .unwrap();
        assert_eq!(
            probe_daemon(fixture.config(), identity()).await.unwrap().state,
            DaemonProbeState::ReplacementRequired { identity: installed }
        );
    }
}

#[tokio::test]
async fn unknown_product_schema_and_invalid_output_do_not_become_absence() {
    let fixture = Fixture::new("ready");
    for field in ["product", "schemaVersion", "binaryVersion"] {
        let mut value = serde_json::to_value(identity()).unwrap();
        value[field] = match field {
            "schemaVersion" => serde_json::json!(99),
            "product" => serde_json::json!("unrelated"),
            _ => serde_json::json!(""),
        };
        std::fs::write(fixture.root.path().join("identity"), serde_json::to_vec(&value).unwrap())
            .unwrap();
        assert!(
            matches!(
                probe_daemon(fixture.config(), identity()).await,
                Err(SshProbeError::InvalidIdentity)
            ),
            "{field}"
        );
    }
    for mode in ["malformed", "trailing", "exit127", "exit255"] {
        let fixture = Fixture::new(mode);
        let error = probe_daemon(fixture.config(), identity()).await.unwrap_err();
        assert!(
            matches!(error, SshProbeError::InvalidIdentity | SshProbeError::Exited { .. }),
            "{mode}: {error:?}"
        );
    }
}

#[tokio::test]
async fn stdout_overflow_fails_and_stderr_flood_is_drained_with_bounded_tail() {
    let fixture = Fixture::new("overflow");
    assert!(matches!(
        probe_daemon(fixture.config(), identity()).await,
        Err(SshProbeError::OutputTooLarge)
    ));
    let fixture = Fixture::new("flood");
    let result = probe_daemon(fixture.config(), identity()).await.unwrap();
    assert!(matches!(result.state, DaemonProbeState::Compatible { .. }));
    assert!(result.stderr_truncated);
    assert_eq!(result.stderr.len(), STDERR_LIMIT);
    assert!(result.stderr.ends_with(b"bounded-tail"));
}

async fn wait_for_pid(fixture: &Fixture) -> i32 {
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(text) = std::fs::read_to_string(fixture.root.path().join("pid"))
                && let Ok(pid) = text.parse()
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

async fn assert_reaped(pid: i32) {
    tokio::time::timeout(DEADLINE, async {
        loop {
            let status = std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            if !status.success() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn timeout_and_caller_cancellation_keep_ssh_cleanup_owned() {
    let fixture = Fixture::new("stall");
    let mut config = fixture.config();
    config.timeout = SHORT_DEADLINE;
    let opening = tokio::spawn(probe_daemon(config, identity()));
    let pid = wait_for_pid(&fixture).await;
    assert!(matches!(opening.await.unwrap(), Err(SshProbeError::Timeout)));
    assert_reaped(pid).await;
    let fixture = Fixture::new("stall");
    let opening = tokio::spawn(probe_daemon(fixture.config(), identity()));
    let pid = wait_for_pid(&fixture).await;
    opening.abort();
    assert!(opening.await.unwrap_err().is_cancelled());
    assert_reaped(pid).await;
}

#[tokio::test]
async fn inherited_pipes_are_bounded_after_the_direct_child_exits() {
    let fixture = Fixture::new("inherited");
    let started = std::time::Instant::now();
    let result = probe_daemon(fixture.config(), identity()).await;
    let holder = std::fs::read_to_string(fixture.root.path().join("holder")).unwrap();
    let cleanup =
        std::process::Command::new("kill").args(["-KILL", holder.trim()]).status().unwrap();
    assert!(cleanup.success());
    std::fs::remove_file(fixture.root.path().join("holder")).unwrap();
    assert!(matches!(result, Err(SshProbeError::CleanupTimeout)));
    assert!(started.elapsed() < DEADLINE);
    assert_reaped(wait_for_pid(&fixture).await).await;
}

#[tokio::test]
async fn unsafe_configuration_and_invalid_expectations_refuse_before_spawn() {
    let fixture = Fixture::new("ready");
    let paths = [
        "/tmp//daemon",
        "/tmp/bad name",
        "/tmp/bad'quote",
        "/tmp/bad;command",
        "/tmp/$(command)",
        "/tmp/`command`",
        "/tmp/bad\nline",
        "/tmp/../daemon",
    ];
    assert!(!paths.is_empty());
    for path in paths {
        let mut config = fixture.config();
        config.remote_binary = path.into();
        assert!(matches!(
            probe_daemon(config, identity()).await,
            Err(SshProbeError::InvalidConfig { field: "remote_binary" })
        ));
    }
    for field in ["host", "user", "known_hosts", "timeout", "expected_identity"] {
        let mut config = fixture.config();
        let mut expected = identity();
        match field {
            "host" => config.host = "-oProxyCommand=bad".into(),
            "user" => config.user = Some("bad user".into()),
            "known_hosts" => config.known_hosts = PathBuf::from("relative/known_hosts"),
            "timeout" => config.timeout = Duration::ZERO,
            "expected_identity" => expected.product = "bad".into(),
            _ => unreachable!(),
        }
        assert!(
            matches!(probe_daemon(config, expected).await, Err(SshProbeError::InvalidConfig { field: actual }) if actual == field)
        );
    }
    assert!(!fixture.root.path().join("argv").exists());
}

#[tokio::test]
async fn executable_with_missing_interpreter_is_a_typed_spawn_failure() {
    let mut fixture = Fixture::new("ready");
    fixture.binary = PathBuf::from(ABSENT_INTERPRETER);
    assert!(matches!(
        probe_daemon(fixture.config(), identity()).await,
        Err(SshProbeError::Io { operation: "spawn_ssh_probe", .. })
    ));
    assert!(!fixture.root.path().join("argv").exists());
}
