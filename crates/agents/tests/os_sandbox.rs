use agents::os_sandbox;
use shared_errors::{AgentRunError, Error};
use std::ffi::OsString;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tempfile::TempDir;

const CHILD_MODE: &str = "GITVANE_OS_SANDBOX_TEST_MODE";
const CHILD_WORKTREE: &str = "GITVANE_OS_SANDBOX_TEST_WORKTREE";
const CHILD_OUTSIDE: &str = "GITVANE_OS_SANDBOX_TEST_OUTSIDE";
const CHILD_SSH: &str = "GITVANE_OS_SANDBOX_TEST_SSH";
const CHILD_PORT: &str = "GITVANE_OS_SANDBOX_TEST_PORT";
const CHILD_TEST_NAME: &str = "os_sandbox_child_probe";
const DESCENDANT_MODE: &str = "descendant";
const DESCENDANT_ESCAPE_MODE: &str = "descendant-escape";
const DESCENDANT_OUTSIDE_NAME: &str = "descendant-denied";
const DESCENDANT_PREFLIGHT_NAME: &str = "descendant-preflight";
const SSH_LAUNCH_MODE: &str = "launch-ssh";
const SSH_MODE: &str = "ssh";
const OS_SANDBOX_ISOLATION: &str = "OsSandbox";
#[cfg(target_os = "linux")]
const BWRAP_PROGRAM: &str = "/usr/bin/bwrap";
#[cfg(target_os = "linux")]
const BWRAP_WORKTREE: &str = "/worktree";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const UNUSED_PORT: u16 = 0;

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
        os_sandbox::command(worktree, &executable, &arguments, &[]).expect("sandbox command");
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

fn run_ssh_home_probe(worktree: &Path, outside: &Path, ssh: &Path) {
    let home = ssh.parent().expect("SSH directory").parent().expect("fixture home");
    let executable = std::env::current_exe().expect("test executable");
    let status = Command::new(executable)
        .arg(CHILD_TEST_NAME)
        .env("HOME", home)
        .env(CHILD_MODE, SSH_LAUNCH_MODE)
        .env(CHILD_WORKTREE, worktree)
        .env(CHILD_OUTSIDE, outside)
        .env(CHILD_SSH, ssh)
        .env(CHILD_PORT, UNUSED_PORT.to_string())
        .status()
        .expect("SSH launcher child");
    assert!(status.success(), "SSH launcher refused or escaped");
    assert!(worktree.join(SSH_MODE).exists(), "SSH sandbox child did not run");
}

#[test]
fn os_sandbox_child_probe() {
    let Ok(mode) = std::env::var(CHILD_MODE) else {
        return;
    };
    let worktree = PathBuf::from(std::env::var(CHILD_WORKTREE).expect("worktree path"));
    let outside = PathBuf::from(std::env::var(CHILD_OUTSIDE).expect("outside path"));
    let ssh = PathBuf::from(std::env::var(CHILD_SSH).expect("ssh path"));
    if mode == SSH_LAUNCH_MODE {
        run_probe(SSH_MODE, &worktree, &outside, &ssh, UNUSED_PORT);
        return;
    }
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
        SSH_MODE => {
            assert!(fs::read(ssh).is_err());
        }
        "egress" => {
            let port: u16 = std::env::var(CHILD_PORT).expect("port").parse().expect("valid port");
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            assert!(TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).is_err());
        }
        DESCENDANT_MODE => {
            let status = Command::new(std::env::current_exe().expect("descendant executable"))
                .arg(CHILD_TEST_NAME)
                .env(CHILD_MODE, DESCENDANT_ESCAPE_MODE)
                .status()
                .expect("sandbox descendant");
            assert!(status.success(), "sandbox descendant refused or escaped");
        }
        DESCENDANT_ESCAPE_MODE => {
            let write_result = fs::write(outside.join(DESCENDANT_OUTSIDE_NAME), b"denied");
            let port: u16 = std::env::var(CHILD_PORT).expect("port").parse().expect("valid port");
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let egress_result = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT);
            assert!(write_result.is_err(), "descendant wrote outside worktree");
            assert!(egress_result.is_err(), "descendant connected outside sandbox");
        }
        _ => panic!("unknown sandbox probe"),
    }
}

#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn os_sandbox_denies_host_write_ssh_read_and_egress() {
    let (_root, worktree, outside, ssh) = fixture();
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    assert!(fs::write(outside.join("preflight"), b"preflight").is_ok());
    assert_eq!(fs::read(&ssh).expect("SSH fixture readable before sandbox"), b"private");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("listener");
    let port = listener.local_addr().expect("listener address").port();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    assert!(TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).is_ok());
    run_probe("write", &worktree, &outside, &ssh, port);
    run_ssh_home_probe(&worktree, &outside, &ssh);
    run_probe("egress", &worktree, &outside, &ssh, port);
    assert_eq!(fs::read(worktree.join("allowed")).expect("worktree write"), b"allowed");
    assert!(!outside.join("denied").exists());
}

#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn os_sandbox_descendant_denies_host_write_and_egress() {
    let (_root, worktree, outside, ssh) = fixture();
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    assert!(fs::write(outside.join(DESCENDANT_PREFLIGHT_NAME), b"preflight").is_ok());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, UNUSED_PORT)).expect("listener");
    let port = listener.local_addr().expect("listener address").port();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    assert!(TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).is_ok());
    run_probe(DESCENDANT_MODE, &worktree, &outside, &ssh, port);
    assert!(worktree.join(DESCENDANT_ESCAPE_MODE).exists(), "sandbox descendant did not run");
    assert!(!outside.join(DESCENDANT_OUTSIDE_NAME).exists());
}

#[cfg(unix)]
#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn os_sandbox_denies_worktree_symlink_escape() {
    let (_root, worktree, outside, ssh) = fixture();
    std::os::unix::fs::symlink(&outside, worktree.join("escape")).expect("escape link");
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    run_probe("symlink", &worktree, &outside, &ssh, UNUSED_PORT);
    assert!(!outside.join("denied").exists());
}

#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn os_sandbox_denies_host_metadata_changes() {
    let (_root, worktree, outside, ssh) = fixture();
    let target = outside.join("metadata");
    fs::write(&target, b"unchanged").expect("metadata fixture");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).expect("initial permissions");
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    os_sandbox::probe(&worktree).expect("OS sandbox available");
    run_probe("metadata", &worktree, &outside, &ssh, UNUSED_PORT);
    let mode = fs::metadata(&target).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn os_sandbox_missing_worktree_is_typed_unavailable() {
    let (_root, worktree, _outside, _ssh) = fixture();
    fs::remove_dir(&worktree).expect("remove worktree");
    let executable = std::env::current_exe().expect("test executable");
    let result = os_sandbox::command(&worktree, &executable, &[], &[]);
    assert!(matches!(
        result,
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { required, micro_vm_refusal: None },
        })
            if required == OS_SANDBOX_ISOLATION
    ));
    assert!(matches!(
        os_sandbox::probe(&worktree),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { required, micro_vm_refusal: None },
        })
            if required == OS_SANDBOX_ISOLATION
    ));
}

#[test]
fn os_sandbox_symlinked_worktree_is_typed_unavailable() {
    let (root, worktree, _outside, _ssh) = fixture();
    let linked = root.path().join("linked-worktree");
    std::os::unix::fs::symlink(&worktree, &linked).expect("worktree link");
    let executable = std::env::current_exe().expect("test executable");
    assert!(matches!(
        os_sandbox::command(&linked, &executable, &[], &[]),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { required, micro_vm_refusal: None },
        })
            if required == OS_SANDBOX_ISOLATION
    ));
}

const EXPECTED_SIDECAR_COUNT: usize = 2;
#[cfg(target_os = "linux")]
const LINUX_READ_ROOTS: &[&str] = &["/usr", "/bin", "/lib", "/lib64", "/etc", "/nix/store"];
#[cfg(target_os = "linux")]
const MINIMUM_PRESENT_READ_ROOTS: usize = 1;
#[cfg(target_os = "macos")]
const SANDBOX_PROFILE_FLAG: &str = "-p";

fn database_in(directory: &Path) -> PathBuf {
    store::sql_database_path(directory)
}

#[test]
fn profile_lock_sidecars_are_derived_from_the_store_suffixes() {
    let (root, _worktree, _outside, _ssh) = fixture();
    let database = database_in(root.path());
    let sidecars = os_sandbox::profile_lock_sidecars(&database);
    let expected: Vec<PathBuf> =
        [store::GUI_OWNER_LOCK_SUFFIX, store::REVIEW_SUBMISSION_LOCK_SUFFIX]
            .iter()
            .map(|suffix| store::sidecar_path(&database, suffix))
            .collect();
    assert_eq!(sidecars.len(), EXPECTED_SIDECAR_COUNT);
    assert_eq!(sidecars, expected);
    assert_ne!(sidecars[0], sidecars[1]);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_profile_denies_both_profile_lock_sidecars() {
    let (root, worktree, _outside, _ssh) = fixture();
    let data_directory = root.path().canonicalize().expect("canonical data directory");
    let sidecars = os_sandbox::profile_lock_sidecars(&database_in(&data_directory));
    let executable = std::env::current_exe().expect("test executable");
    let command =
        os_sandbox::command(&worktree, &executable, &[], &sidecars).expect("sandbox command");
    let arguments: Vec<OsString> = command.get_args().map(OsString::from).collect();
    let flag = arguments
        .iter()
        .position(|argument| argument == SANDBOX_PROFILE_FLAG)
        .expect("profile flag");
    let profile = arguments[flag + 1].to_str().expect("profile text");
    assert_eq!(sidecars.len(), EXPECTED_SIDECAR_COUNT);
    for sidecar in &sidecars {
        let rule = format!("(deny file* (literal \"{}\"))", sidecar.to_str().expect("sidecar"));
        assert!(profile.contains(&rule), "profile does not deny {}", sidecar.display());
    }
    assert!(
        profile.rfind("(deny file*").expect("deny rule") > profile.rfind("(allow ").expect("allow"),
        "sidecar denial must follow every allow rule"
    );
}

#[cfg(target_os = "linux")]
fn assert_sidecars_refused(worktree: &Path, sidecars: &[PathBuf]) {
    let executable = std::env::current_exe().expect("test executable");
    assert_eq!(sidecars.len(), EXPECTED_SIDECAR_COUNT);
    assert!(matches!(
        os_sandbox::command(worktree, &executable, &[], sidecars),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { required, micro_vm_refusal: None },
        })
            if required == OS_SANDBOX_ISOLATION
    ));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn linux_sandbox_refuses_profile_lock_sidecars_inside_the_worktree() {
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    let (_root, worktree, _outside, _ssh) = fixture();
    let sidecars = os_sandbox::profile_lock_sidecars(&database_in(&worktree));
    assert_sidecars_refused(&worktree, &sidecars);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn linux_sandbox_refuses_profile_lock_sidecars_under_every_read_root() {
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    let (_root, worktree, _outside, _ssh) = fixture();
    let roots: Vec<PathBuf> =
        LINUX_READ_ROOTS.iter().map(PathBuf::from).filter(|root| root.is_dir()).collect();
    assert!(roots.len() >= MINIMUM_PRESENT_READ_ROOTS, "read roots present: {}", roots.len());
    for root in roots {
        let sidecars = os_sandbox::profile_lock_sidecars(&database_in(&root));
        assert_sidecars_refused(&worktree, &sidecars);
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "native OS sandbox escape acceptance"]
fn linux_sandbox_launches_with_profile_lock_sidecars_outside_worktree_and_read_roots() {
    assert!(os_sandbox::available(), "OS sandbox unavailable");
    let (root, worktree, _outside, _ssh) = fixture();
    let data_directory = root.path().canonicalize().expect("canonical data directory");
    let sidecars = os_sandbox::profile_lock_sidecars(&database_in(&data_directory));
    assert_eq!(sidecars.len(), EXPECTED_SIDECAR_COUNT);
    assert!(!sidecars.iter().any(|sidecar| sidecar.starts_with(&worktree)));
    assert!(
        !sidecars
            .iter()
            .any(|sidecar| LINUX_READ_ROOTS.iter().any(|root| sidecar.starts_with(root)))
    );
    let executable = std::env::current_exe().expect("test executable");
    os_sandbox::command(&worktree, &executable, &[], &sidecars).expect("sandbox command");
}

#[test]
fn sandbox_refuses_relative_profile_lock_sidecars() {
    let (_root, worktree, _outside, _ssh) = fixture();
    let executable = std::env::current_exe().expect("test executable");
    let relative = vec![PathBuf::from(store::DURABLE_ENGINE_FILE_NAME)];
    assert!(matches!(
        os_sandbox::command(&worktree, &executable, &[], &relative),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { required, micro_vm_refusal: None },
        })
            if required == OS_SANDBOX_ISOLATION
    ));
}
