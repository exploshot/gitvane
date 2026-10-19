#![cfg(unix)]
use providers_remote::{
    DAEMON_READY_NONCE_ENV, DAEMON_READY_NONCE_HEX_BYTES, SshDaemonLauncher, SshLauncherConfig,
};
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_bootstrap::{
    BootstrapInstallDisposition, DaemonBootstrapReceipt, decode_bootstrap_request,
};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const ROOT: &str = "GITVANE_FIXTURE_ROOT";
const MODE: &str = "GITVANE_FIXTURE_MODE";
const HELPER: &str = "ssh_launcher_process_helper";
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");
const NOT_EXECUTABLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/not-executable");
struct Fixture {
    root: tempfile::TempDir,
    executable: PathBuf,
    known_hosts: PathBuf,
    holder_listener: Option<std::os::unix::net::UnixListener>,
}
impl Fixture {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("ssh-shim.sh");
        std::os::unix::fs::symlink(SSH_SHIM, &executable).unwrap();
        let known_hosts = root.path().join("known_hosts");
        fs::write(&known_hosts, b"fixture host-key population\n").unwrap();
        fs::write(
            root.path().join("shim-executable"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        fs::write(root.path().join("shim-helper"), HELPER).unwrap();
        fs::write(root.path().join("shim-mode"), mode).unwrap();
        let holder_listener = if mode == "inherited" {
            let listener =
                std::os::unix::net::UnixListener::bind(root.path().join("release.sock")).unwrap();
            listener.set_nonblocking(true).unwrap();
            Some(listener)
        } else {
            None
        };
        Self { root, executable, known_hosts, holder_listener }
    }
    fn config(&self) -> SshLauncherConfig {
        SshLauncherConfig {
            ssh_binary: self.executable.clone(),
            known_hosts: self.known_hosts.clone(),
            host: "fixture.example.test".to_owned(),
            user: Some("fixture-user".to_owned()),
            port: 2222,
            pinned_host: None,
            pinned_proxy_command: None,
            pinned_proxy_jump: None,
            graceful_timeout: Duration::from_millis(200),
        }
    }
    async fn ready(&self) -> rustix::process::Pid {
        wait_file(&self.root.path().join("ready")).await;
        rustix::process::Pid::from_raw(
            fs::read_to_string(self.root.path().join("pid")).unwrap().parse().unwrap(),
        )
        .unwrap()
    }
    async fn retain_holder(&self) -> std::os::unix::net::UnixStream {
        let listener = self.holder_listener.as_ref().unwrap();
        tokio::time::timeout(DEADLINE, async {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        tokio::time::sleep(POLL).await
                    }
                    Err(error) => panic!("holder connection failed: {error}"),
                }
            }
        })
        .await
        .unwrap()
    }
    fn arguments(&self) -> Vec<String> {
        let bytes = fs::read(self.root.path().join("argv")).unwrap();
        let args: Vec<_> = bytes
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8(arg.to_vec()).unwrap())
            .collect();
        assert!(args.len() > 25);
        args
    }
}
async fn wait_file(path: &Path) {
    tokio::time::timeout(DEADLINE, async {
        while !path.exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
}
async fn reaped(pid: rustix::process::Pid) {
    tokio::time::timeout(DEADLINE, async {
        loop {
            match rustix::process::test_kill_process(pid) {
                Err(error) if error == rustix::io::Errno::SRCH => break,
                Ok(()) => tokio::time::sleep(POLL).await,
                Err(error) => panic!("could not inspect fixture child: {error}"),
            }
        }
    })
    .await
    .unwrap();
}
fn receipt() -> DaemonBootstrapReceipt {
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon","binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,"target":"x86_64-unknown-linux-musl","byteLength":1,"sha256":"a".repeat(64)});
    let wire = serde_json::json!({"schemaVersion":1,"managedHome":"/home/fixture","runtimeBase":"/run/user/1000","sessionId":"1".repeat(32),"artifactManifestJson":manifest.to_string(),"repositories":[{"label":"Fixture repository","path":"/srv/fixture-repo"}]});
    let request =
        decode_bootstrap_request(&serde_json::to_vec(&wire).unwrap(), env!("CARGO_PKG_VERSION"))
            .unwrap();
    assert_eq!(request.repositories().len(), 1);
    DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed)
}
fn shutdown_timeout(error: &Error) -> bool {
    match error {
        Error::Timeout { phase: Phase::Shutdown } => true,
        Error::CleanupFailed { primary, cleanup } => {
            shutdown_timeout(primary) || shutdown_timeout(cleanup)
        }
        _ => false,
    }
}

#[tokio::test]
async fn retained_launcher_uses_fixed_trust_arguments_and_owner_eof_reaps_child() {
    let fixture = Fixture::new("graceful");
    let prepared = receipt();
    let mut launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
    let pid = fixture.ready().await;
    assert!(launcher.is_running());
    assert!(
        tokio::time::timeout(Duration::from_millis(400), launcher.wait_for_exit()).await.is_err()
    );
    assert!(launcher.is_running());
    let args = fixture.arguments();
    let expected = [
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
    ];
    let matched: Vec<_> = expected
        .iter()
        .map(|option| args.iter().filter(|argument| argument.as_str() == *option).count())
        .collect();
    assert_eq!(matched.len(), 10);
    for count in matched {
        assert_eq!(count, 1);
    }
    assert!(!args.iter().any(|argument| argument == "-F"));
    assert!(args.windows(2).any(|pair| pair == ["-p", "2222"]));
    assert!(args.windows(2).any(|pair| pair == ["-l", "fixture-user"]));
    let remote = match args.last() {
        Some(remote) => remote,
        None => panic!("missing remote command"),
    };
    let (assignment, command) = match remote.split_once(' ') {
        Some(parts) => parts,
        None => panic!("missing readiness assignment"),
    };
    let nonce = match assignment
        .strip_prefix(&format!("{DAEMON_READY_NONCE_ENV}='"))
        .and_then(|value| value.strip_suffix('\''))
    {
        Some(nonce) => nonce,
        None => panic!("invalid readiness assignment"),
    };
    assert_eq!(nonce.len(), DAEMON_READY_NONCE_HEX_BYTES);
    assert!(nonce.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    assert_eq!(
        command,
        format!(
            "GITVANE_RESOURCE_DIR='{}' exec '{}' --serve-owned '{}'",
            Path::new(prepared.executable_path()).parent().unwrap().display(),
            prepared.executable_path(),
            prepared.runtime_directory()
        )
    );
    assert!(!args.iter().any(|argument| argument.contains("token")));
    let result = tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap().unwrap();
    assert_eq!(result.code, Some(0));
    assert!(!result.stdout.bytes.is_empty());
    assert_eq!(fs::read(fixture.root.path().join("eof")).unwrap(), b"owner eof");
    reaped(pid).await;
}

#[tokio::test]
async fn output_flood_is_continuously_drained_and_bounded_while_owner_remains_open() {
    let fixture = Fixture::new("flood");
    let launcher = SshDaemonLauncher::start(fixture.config(), &receipt()).unwrap();
    let pid = fixture.ready().await;
    assert!(launcher.is_running());
    let output = launcher.shutdown().await.unwrap();
    let outputs = [output.stdout, output.stderr];
    assert_eq!(outputs.len(), 2);
    for output in outputs {
        assert!(output.truncated);
        assert_eq!(output.bytes.len(), 16 * 1024);
    }
    reaped(pid).await;
}

#[tokio::test]
async fn ignoring_owner_eof_forces_reap_and_reports_remote_cleanup_uncertainty() {
    let fixture = Fixture::new("ignore-eof");
    let launcher = SshDaemonLauncher::start(fixture.config(), &receipt()).unwrap();
    let pid = fixture.ready().await;
    let error = match tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap() {
        Ok(_) => panic!("forced stop was reported clean"),
        Err(error) => error,
    };
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(public.code(), shared_types::remote_connect::RemoteConnectFailureCode::TimedOut);
    assert!(public.cleanup_code().is_some());
    assert!(shutdown_timeout(&error));
    assert!(fixture.root.path().join("eof").exists());
    reaped(pid).await;
}

#[tokio::test]
async fn drop_requests_owner_eof_and_keeps_background_supervision_until_reaped() {
    let fixture = Fixture::new("graceful");
    let launcher = SshDaemonLauncher::start(fixture.config(), &receipt()).unwrap();
    let pid = fixture.ready().await;
    drop(launcher);
    wait_file(&fixture.root.path().join("eof")).await;
    reaped(pid).await;
}

#[tokio::test]
async fn spontaneous_exit_is_observed_and_nonzero_status_is_not_readiness() {
    let mut outcomes = Vec::new();
    for mode in ["exit", "refuse"] {
        let fixture = Fixture::new(mode);
        let mut launcher = SshDaemonLauncher::start(fixture.config(), &receipt()).unwrap();
        let pid = fixture.ready().await;
        let code = tokio::time::timeout(DEADLINE, launcher.wait_for_exit()).await.unwrap().unwrap();
        assert!(!launcher.is_running());
        if mode == "exit" {
            assert_eq!(code, Some(0));
            assert_eq!(launcher.shutdown().await.unwrap().code, Some(0));
        } else {
            assert_eq!(code, Some(255));
            assert!(matches!(
                launcher.shutdown().await,
                Err(Error::Exited { phase: Phase::Launch, code: Some(255) })
            ));
        }
        reaped(pid).await;
        outcomes.push(code);
    }
    assert_eq!(outcomes.len(), 2);
}

#[tokio::test]
async fn cancelled_shutdown_future_still_closes_owner_and_reaps_direct_child() {
    let fixture = Fixture::new("ignore-eof");
    let mut config = fixture.config();
    config.graceful_timeout = Duration::from_secs(5);
    let launcher = SshDaemonLauncher::start(config, &receipt()).unwrap();
    let pid = fixture.ready().await;
    let shutdown = tokio::spawn(launcher.shutdown());
    wait_file(&fixture.root.path().join("eof")).await;
    shutdown.abort();
    match shutdown.await {
        Err(error) => assert!(error.is_cancelled()),
        Ok(_) => panic!("shutdown completed before cancellation"),
    }
    reaped(pid).await;
}

#[tokio::test]
async fn inherited_output_writer_cannot_prevent_bounded_direct_child_cleanup() {
    let fixture = Fixture::new("inherited");
    let launcher = SshDaemonLauncher::start(fixture.config(), &receipt()).unwrap();
    let pid = fixture.ready().await;
    let release = fixture.retain_holder().await;
    let error = match tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap() {
        Ok(_) => panic!("inherited pipe incorrectly reported drained"),
        Err(error) => error,
    };
    assert!(shutdown_timeout(&error));
    reaped(pid).await;
    drop(release);
    wait_file(&fixture.root.path().join("holder-done")).await;
}

#[tokio::test]
async fn invalid_launcher_configuration_never_spawns_the_fixture() {
    let cases = [
        ("host", "host"),
        ("user", "user"),
        ("grace", "graceful_timeout"),
        ("missing-hosts", "known_hosts"),
        ("missing-ssh", "ssh_binary"),
        ("mode", "ssh_binary"),
    ];
    let expected_refusals = cases.len();
    let mut refused_fields = Vec::new();
    for (kind, expected_field) in cases {
        let fixture = Fixture::new("graceful");
        let mut config = fixture.config();
        match kind {
            "host" => config.host = "fixture;id".to_owned(),
            "user" => config.user = Some("-root".to_owned()),
            "grace" => config.graceful_timeout = Duration::ZERO,
            "missing-hosts" => config.known_hosts = PathBuf::from("relative/known_hosts"),
            "missing-ssh" => config.ssh_binary = fixture.root.path().join("missing"),
            "mode" => config.ssh_binary = PathBuf::from(NOT_EXECUTABLE),
            _ => unreachable!(),
        }
        match SshDaemonLauncher::start(config, &receipt()) {
            Err(Error::InvalidIntent { field }) => {
                assert_eq!(field, expected_field, "{kind}");
                refused_fields.push(field);
            }
            _ => panic!("{kind} must be refused as an invalid launcher intent"),
        }
        assert!(!fixture.root.path().join("argv").exists());
    }
    assert_eq!(refused_fields.len(), expected_refusals);
}

#[test]
#[ignore]
fn ssh_launcher_process_helper() {
    let root = PathBuf::from(std::env::var(ROOT).unwrap());
    let mode = std::env::var(MODE).unwrap();
    if mode == "holder" {
        let mut release =
            std::os::unix::net::UnixStream::connect(root.join("release.sock")).unwrap();
        release.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        assert_eq!(release.read(&mut [0; 1]).unwrap(), 0);
        fs::write(root.join("holder-done"), b"holder done").unwrap();
        return;
    }
    fs::write(root.join("pid"), std::process::id().to_string()).unwrap();
    if mode == "inherited" {
        #[expect(
            clippy::zombie_processes,
            reason = "NGG-241: bounded descendant must outlive the direct SSH fixture"
        )]
        let holder = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", HELPER, "--ignored", "--nocapture"])
            .env(ROOT, &root)
            .env(MODE, "holder")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap();
        fs::write(root.join("holder"), holder.id().to_string()).unwrap();
    }
    if mode == "flood" {
        std::io::stdout().write_all(&vec![b'o'; 64 * 1024]).unwrap();
        std::io::stderr().write_all(&vec![b'e'; 64 * 1024]).unwrap();
        std::io::stdout().flush().unwrap();
        std::io::stderr().flush().unwrap();
    }
    fs::write(root.join("ready"), b"ready").unwrap();
    if mode == "exit" {
        return;
    }
    if mode == "refuse" {
        std::process::exit(255);
    }
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    assert!(input.is_empty());
    fs::write(root.join("eof"), b"owner eof").unwrap();
    if mode == "ignore-eof" {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        std::process::exit(77);
    }
    assert!(mode == "graceful" || mode == "flood" || mode == "inherited");
}
