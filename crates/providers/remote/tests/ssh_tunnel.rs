#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::time::Duration;

use providers_remote::{SshTunnel, SshTunnelConfig};
use shared_errors::SshTunnelError;
use shared_types::remote_connect::SSH_CONFIG_PORT;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DEADLINE: Duration = Duration::from_secs(5);
const FIXTURE_ROOT: &str = "GITVANE_FIXTURE_ROOT";
const FIXTURE_MODE: &str = "GITVANE_FIXTURE_MODE";
const HELPER: &str = "ssh_process_helper";
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");

#[test]
fn shutdown_reap_has_a_deadline_and_preserves_kill_and_cleanup_errors() {
    let source = include_str!("../src/ssh_tunnel.rs");
    assert!(source.contains("tokio::time::timeout(REAP_LIMIT, child.wait()).await"));
    assert!(source.contains("(Err(_), Some(kill)) => Err(SshTunnelError::KillAndCleanupFailed"));
    assert!(source.contains("cleanup: Box::new(SshTunnelError::CleanupTimeout)"));
    let error = SshTunnelError::KillAndCleanupFailed {
        kill: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        cleanup: Box::new(SshTunnelError::CleanupTimeout),
    };
    assert!(error.to_string().contains("permission denied"));
    assert!(error.to_string().contains("cleanup did not finish"));
}

struct Fixture {
    root: tempfile::TempDir,
    binary: PathBuf,
    known_hosts: PathBuf,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("ssh-shim.sh");
        std::os::unix::fs::symlink(SSH_SHIM, &binary).unwrap();
        let known_hosts = root.path().join("known_hosts");
        std::fs::write(&known_hosts, "fixture-host-key\n").unwrap();
        std::fs::write(
            root.path().join("shim-executable"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        std::fs::write(root.path().join("shim-helper"), HELPER).unwrap();
        std::fs::write(root.path().join("shim-mode"), mode).unwrap();
        Self { root, binary, known_hosts }
    }

    fn config(&self) -> SshTunnelConfig {
        SshTunnelConfig {
            ssh_binary: self.binary.clone(),
            known_hosts: self.known_hosts.clone(),
            host: "fixture.example.test".into(),
            user: Some("fixture-user".into()),
            port: 2222,
            pinned_host: None,
            pinned_proxy_command: None,
            pinned_proxy_jump: None,
            remote_socket: "/run/user/1000/gitvane/daemon.sock".into(),
            startup_timeout: DEADLINE,
        }
    }

    fn arguments(&self) -> Vec<String> {
        let bytes = std::fs::read(self.root.path().join("argv")).unwrap();
        let args: Vec<_> = bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8(part.to_vec()).unwrap())
            .collect();
        assert!(args.len() > 20);
        args
    }

    fn local_socket(&self) -> PathBuf {
        let args = self.arguments();
        let forwarding = args.windows(2).find(|pair| pair[0] == "-L").unwrap();
        PathBuf::from(forwarding[1].split_once(':').unwrap().0)
    }
}

#[test]
#[ignore = "child process fixture, launched only by the executable wrapper"]
fn ssh_process_helper() {
    let root = PathBuf::from(std::env::var(FIXTURE_ROOT).unwrap());
    let mode = std::env::var(FIXTURE_MODE).unwrap();
    std::fs::write(root.join("pid"), std::process::id().to_string()).unwrap();
    if mode == "exit" {
        std::process::exit(23);
    }
    let bytes = std::fs::read(root.join("argv")).unwrap();
    let args: Vec<_> = bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8(part.to_vec()).unwrap())
        .collect();
    assert!(args.len() > 20);
    let forwarding = args.windows(2).find(|pair| pair[0] == "-L").unwrap();
    let socket = PathBuf::from(forwarding[1].split_once(':').unwrap().0);
    if mode == "stall" {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    if mode == "flood" {
        std::io::stderr().write_all(&vec![b'x'; 64 * 1024]).unwrap();
        std::io::stderr().write_all(b"bounded-tail").unwrap();
        std::io::stderr().flush().unwrap();
    }
    let pending_socket = socket.with_file_name("p");
    let listener = std::os::unix::net::UnixListener::bind(&pending_socket).unwrap();
    let permissions = if mode == "insecure" { 0o666 } else { 0o600 };
    std::fs::set_permissions(&pending_socket, std::fs::Permissions::from_mode(permissions))
        .unwrap();
    std::fs::rename(&pending_socket, &socket).unwrap();
    for incoming in listener.incoming() {
        let mut stream = incoming.unwrap();
        let mut byte = [0; 1];
        if stream.read_exact(&mut byte).is_err() {
            continue;
        }
        if mode == "exit-after-ready" {
            std::process::exit(17);
        }
        stream.write_all(&byte).unwrap();
    }
}

#[tokio::test]
async fn explicit_arguments_private_socket_and_owned_shutdown() {
    let fixture = Fixture::new("ready");
    let (tunnel, mut stream) = SshTunnel::open(fixture.config()).await.unwrap();
    let socket = tunnel.local_socket().to_path_buf();
    let directory = socket.parent().unwrap().to_path_buf();
    assert_eq!(std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
    let args = fixture.arguments();
    assert_eq!(&args[..2], ["-N", "-T"]);
    assert!(!args.iter().any(|argument| argument == "-F"));
    for option in [
        "StrictHostKeyChecking=yes",
        "BatchMode=yes",
        "ExitOnForwardFailure=yes",
        "UpdateHostKeys=no",
        "ForwardAgent=no",
        "ControlPath=none",
        "PermitLocalCommand=no",
        "StreamLocalBindUnlink=no",
        "ConnectTimeout=10",
        "ServerAliveInterval=5",
        "ServerAliveCountMax=3",
    ] {
        assert!(args.windows(2).any(|pair| pair == ["-o", option]));
    }
    assert!(args.windows(2).any(|pair| pair == ["-p", "2222"]));
    assert!(args.windows(2).any(|pair| pair == ["-l", "fixture-user"]));
    assert_eq!(&args[args.len() - 2..], ["--", "fixture.example.test"]);
    assert_eq!(std::fs::read_to_string(&fixture.known_hosts).unwrap(), "fixture-host-key\n");
    stream.write_all(b"Q").await.unwrap();
    let mut reply = [0; 1];
    tokio::time::timeout(DEADLINE, stream.read_exact(&mut reply)).await.unwrap().unwrap();
    assert_eq!(&reply, b"Q");
    let _exit = tunnel.shutdown().await.unwrap();
    assert!(!directory.exists());
    assert_eq!(tokio::time::timeout(DEADLINE, stream.read(&mut reply)).await.unwrap().unwrap(), 0);
}

#[tokio::test]
async fn tunnel_keeps_configured_port_and_known_hosts_available() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.port = SSH_CONFIG_PORT;
    config.known_hosts = fixture.root.path().join("absent_default_known_hosts");
    let (tunnel, _stream) = SshTunnel::open(config).await.unwrap();
    let arguments = fixture.arguments();
    assert!(!arguments.iter().any(|argument| argument == "-p"));
    assert!(!arguments.iter().any(|argument| argument.starts_with("UserKnownHostsFile=")));
    assert!(!arguments.iter().any(|argument| argument == "-F"));
    assert!(arguments.iter().any(|argument| argument == "StrictHostKeyChecking=yes"));
    tunnel.shutdown().await.unwrap();
}

#[tokio::test]
async fn startup_refusal_and_timeout_reap_before_returning() {
    for (mode, expected_exit) in [("exit", Some(23)), ("stall", None)] {
        let fixture = Fixture::new(mode);
        let mut config = fixture.config();
        config.startup_timeout = Duration::from_millis(500);
        let result = SshTunnel::open(config).await;
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("fixture unexpectedly became ready"),
        };
        if let Some(code) = expected_exit {
            assert!(
                matches!(error, SshTunnelError::Exited { code: Some(actual) } if actual == code)
            );
        } else {
            assert!(matches!(error, SshTunnelError::StartTimeout));
        }
        assert!(fixture.root.path().join("pid").exists());
        assert!(!fixture.local_socket().parent().unwrap().exists());
    }
}

#[tokio::test]
async fn refuses_insecure_forwarding_socket_and_cleans_up() {
    let fixture = Fixture::new("insecure");
    let result = SshTunnel::open(fixture.config()).await;
    assert!(matches!(result, Err(SshTunnelError::InvalidConfig { field: "forwarding_socket" })));
    assert!(!fixture.local_socket().parent().unwrap().exists());
}

#[tokio::test]
async fn stderr_flood_is_drained_but_retained_diagnostic_is_bounded() {
    let fixture = Fixture::new("flood");
    let (tunnel, _stream) = SshTunnel::open(fixture.config()).await.unwrap();
    let exit = tunnel.shutdown().await.unwrap();
    assert!(exit.stderr_truncated);
    assert_eq!(exit.stderr.len(), 16 * 1024);
    assert!(exit.stderr.ends_with(b"bounded-tail"));
}

#[tokio::test]
async fn drop_requests_cleanup_and_unexpected_exit_is_observable() {
    let fixture = Fixture::new("ready");
    let (tunnel, _stream) = SshTunnel::open(fixture.config()).await.unwrap();
    let directory = tunnel.local_socket().parent().unwrap().to_path_buf();
    drop(tunnel);
    tokio::time::timeout(DEADLINE, async {
        while directory.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let fixture = Fixture::new("exit-after-ready");
    let (tunnel, mut stream) = SshTunnel::open(fixture.config()).await.unwrap();
    stream.write_all(b"X").await.unwrap();
    tokio::time::timeout(DEADLINE, async {
        while tunnel.is_running() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let exit = tunnel.shutdown().await.unwrap();
    assert_eq!(exit.code, Some(17));
}

#[tokio::test]
async fn malformed_configuration_is_rejected_before_spawn() {
    let fixture = Fixture::new("ready");
    for field in ["host", "user", "remote_socket", "known_hosts", "startup_timeout"] {
        let mut config = fixture.config();
        match field {
            "host" => config.host = "-oProxyCommand=bad".into(),
            "user" => config.user = Some("user name".into()),
            "remote_socket" => config.remote_socket = "/tmp/../daemon.sock".into(),
            "known_hosts" => config.known_hosts = PathBuf::from("relative/known_hosts"),
            "startup_timeout" => config.startup_timeout = Duration::ZERO,
            _ => unreachable!(),
        }
        assert!(
            matches!(SshTunnel::open(config).await, Err(SshTunnelError::InvalidConfig { field: actual }) if actual == field)
        );
        assert!(!fixture.root.path().join("argv").exists());
    }
}

#[tokio::test]
async fn unsafe_known_hosts_files_are_rejected_before_spawn() {
    for mode in [0o620, 0o602] {
        let fixture = Fixture::new("ready");
        std::fs::set_permissions(&fixture.known_hosts, std::fs::Permissions::from_mode(mode))
            .unwrap();
        assert!(matches!(
            SshTunnel::open(fixture.config()).await,
            Err(SshTunnelError::InvalidConfig { field: "known_hosts" })
        ));
        assert!(!fixture.root.path().join("argv").exists());
    }
    let fixture = Fixture::new("ready");
    let linked = fixture.root.path().join("linked_hosts");
    symlink(&fixture.known_hosts, &linked).unwrap();
    let mut config = fixture.config();
    config.known_hosts = linked;
    assert!(matches!(
        SshTunnel::open(config).await,
        Err(SshTunnelError::InvalidConfig { field: "known_hosts" })
    ));
    assert!(!fixture.root.path().join("argv").exists());
}

#[tokio::test]
async fn repeated_remote_socket_separators_are_rejected_before_spawn() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.remote_socket = "/run//user/1000/gitvane/daemon.sock".into();
    assert!(matches!(
        SshTunnel::open(config).await,
        Err(SshTunnelError::InvalidConfig { field: "remote_socket" })
    ));
    assert!(!fixture.root.path().join("argv").exists());
}

#[tokio::test]
async fn cancelling_startup_keeps_cleanup_owned_until_child_completion() {
    let fixture = Fixture::new("stall");
    let config = fixture.config();
    let opening = tokio::spawn(SshTunnel::open(config));
    tokio::time::timeout(DEADLINE, async {
        while !fixture.root.path().join("pid").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let directory = fixture.local_socket().parent().unwrap().to_path_buf();
    assert!(directory.exists());
    opening.abort();
    assert!(matches!(opening.await, Err(error) if error.is_cancelled()));
    tokio::time::timeout(DEADLINE, async {
        while directory.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
