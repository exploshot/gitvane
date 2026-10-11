use agents::os_sandbox;
use shared_errors::{AgentRunError, Error};
use std::ffi::OsString;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

const CHILD_MODE: &str = "GITVANE_OS_SANDBOX_TEST_MODE";
const CHILD_WORKTREE: &str = "GITVANE_OS_SANDBOX_TEST_WORKTREE";
const CHILD_OUTSIDE: &str = "GITVANE_OS_SANDBOX_TEST_OUTSIDE";
const CHILD_SSH: &str = "GITVANE_OS_SANDBOX_TEST_SSH";
const CHILD_PORT: &str = "GITVANE_OS_SANDBOX_TEST_PORT";
const CHILD_TEST_NAME: &str = "os_sandbox_child_probe";
#[cfg(target_os = "linux")]
const BWRAP_PROGRAM: &str = "/usr/bin/bwrap";
#[cfg(target_os = "linux")]
const BWRAP_WORKTREE: &str = "/worktree";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

fn fixture() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().expect("fixture");
    let worktree = root.path().join("worktree");
    let outside = root.path().join("outside");
    let ssh = root.path().join("home/.ssh/private");
    fs::create_dir(&worktree).expect("worktree");
    let worktree = worktree.canonicalize().expect("canonical worktree");
    fs::create_dir(&outside).expect("outside");
    fs::create_dir_all(ssh.parent().expect("ssh parent")).expect("ssh directory");
    fs::write(&ssh, b"private").expect("ssh fixture");
    (root, worktree, outside, ssh)
}

fn run_probe(mode: &str, worktree: &Path, outside: &Path, ssh: &Path, port: u16) {
    let executable = std::env::current_exe().expect("test executable");
    let arguments = [OsString::from(CHILD_TEST_NAME)];
    let mut command =
        os_sandbox::command(worktree, &executable, &arguments).expect("sandbox command");
    #[cfg(target_os = "linux")]
    let child_worktree = if command.get_program() == std::ffi::OsStr::new(BWRAP_PROGRAM) {
        Path::new(BWRAP_WORKTREE)
    } else {
        worktree
    };
    #[cfg(not(target_os = "linux"))]
    let child_worktree = worktree;
    let status = command
        .env(CHILD_MODE, mode)
        .env(CHILD_WORKTREE, child_worktree)
        .env(CHILD_OUTSIDE, outside)
        .env(CHILD_SSH, ssh)
        .env(CHILD_PORT, port.to_string())
        .status()
        .expect("sandbox child");
    assert!(status.success(), "sandbox child refused or escaped: {mode}");
    assert!(worktree.join(mode).exists(), "sandbox child did not run: {mode}");
}

#[test]
fn os_sandbox_child_probe() {
    let Ok(mode) = std::env::var(CHILD_MODE) else {
        return;
    };
    let worktree = PathBuf::from(std::env::var(CHILD_WORKTREE).expect("worktree path"));
    let outside = PathBuf::from(std::env::var(CHILD_OUTSIDE).expect("outside path"));
    let ssh = PathBuf::from(std::env::var(CHILD_SSH).expect("ssh path"));
    fs::write(worktree.join(&mode), b"probe").expect("sandbox probe marker");
    match mode.as_str() {
        "write" => {
            assert!(fs::write(worktree.join("allowed"), b"allowed").is_ok());
            assert!(fs::write(outside.join("denied"), b"denied").is_err());
        }
        "symlink" => {
            assert!(fs::write(worktree.join("escape/denied"), b"denied").is_err());
        }
        "metadata" => {
            let target = outside.join("metadata");
            assert!(fs::set_permissions(target, fs::Permissions::from_mode(0o777)).is_err());
        }
        "ssh" => {
            assert!(fs::read(ssh).is_err());
        }
        "egress" => {
            let port: u16 = std::env::var(CHILD_PORT).expect("port").parse().expect("valid port");
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            assert!(TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).is_err());
        }
        _ => panic!("unknown sandbox probe"),
    }
}

#[test]
fn os_sandbox_denies_host_write_ssh_read_and_egress() {
    let (_root, worktree, outside, ssh) = fixture();
    if !os_sandbox::available() {
        let executable = std::env::current_exe().expect("test executable");
        assert!(os_sandbox::command(&worktree, &executable, &[]).is_err());
        return;
    }
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("listener");
    let port = listener.local_addr().expect("listener address").port();
    run_probe("write", &worktree, &outside, &ssh, port);
    run_probe("ssh", &worktree, &outside, &ssh, port);
    run_probe("egress", &worktree, &outside, &ssh, port);
    assert_eq!(fs::read(worktree.join("allowed")).expect("worktree write"), b"allowed");
    assert!(!outside.join("denied").exists());
}

#[cfg(unix)]
#[test]
fn os_sandbox_denies_worktree_symlink_escape() {
    let (_root, worktree, outside, ssh) = fixture();
    std::os::unix::fs::symlink(&outside, worktree.join("escape")).expect("escape link");
    if !os_sandbox::available() {
        let executable = std::env::current_exe().expect("test executable");
        assert!(os_sandbox::command(&worktree, &executable, &[]).is_err());
        return;
    }
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    run_probe("symlink", &worktree, &outside, &ssh, 0);
    assert!(!outside.join("denied").exists());
}

#[test]
fn os_sandbox_denies_host_metadata_changes() {
    let (_root, worktree, outside, ssh) = fixture();
    let target = outside.join("metadata");
    fs::write(&target, b"unchanged").expect("metadata fixture");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).expect("initial permissions");
    if !os_sandbox::available() {
        let executable = std::env::current_exe().expect("test executable");
        assert!(os_sandbox::command(&worktree, &executable, &[]).is_err());
        return;
    }
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    run_probe("metadata", &worktree, &outside, &ssh, 0);
    let mode = fs::metadata(&target).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn os_sandbox_missing_worktree_is_typed_unavailable() {
    let (_root, worktree, _outside, _ssh) = fixture();
    fs::remove_dir(&worktree).expect("remove worktree");
    let executable = std::env::current_exe().expect("test executable");
    let result = os_sandbox::command(&worktree, &executable, &[]);
    assert!(matches!(
        result,
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
}
