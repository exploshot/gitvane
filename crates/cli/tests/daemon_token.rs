use crate::common;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const TOKEN_BYTES: usize = 32;
const TOKEN_NAME: &str = "token";
const SOCKET_NAME: &str = "gitvane.sock";
const REPO_CODE: &str = "repo";
const UNAVAILABLE_CODE: &str = "remote_session_unavailable";
const DENIED_DIRECTORY_MODE: u32 = 0o000;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const GRANT: &str = "main";
const TOKEN_REJECTION_DEADLINE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const DISCOVERY_ARGS: [&str; 7] =
    ["agent", "conflict", "dispatch", "missing-operation", "feature/conflict", "account", "model"];

fn remote_status(runtime: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.args(["--remote", runtime.to_str().unwrap(), "--grant", GRANT, "--json", "status"]);
    command
}

#[test]
fn daemon_token_requires_exact_length() {
    let runtime = tempfile::tempdir().unwrap();
    for (length, expected_code, expected_error) in [
        (TOKEN_BYTES - 1, 2, "validation"),
        (TOKEN_BYTES, 9, "remote_session_unavailable"),
        (TOKEN_BYTES + 1, 2, "validation"),
    ] {
        std::fs::write(runtime.path().join(TOKEN_NAME), vec![71; length]).unwrap();
        let output = remote_status(runtime.path()).output().unwrap();
        assert_eq!(output.status.code(), Some(expected_code), "length {length}");
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["code"], expected_error, "length {length}");
    }
}

fn remote_status_code(runtime: &std::path::Path) -> String {
    let output = remote_status(runtime).output().unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    reply["code"].as_str().unwrap().to_owned()
}

#[test]
fn daemon_target_distinguishes_absent_runtime_from_metadata_failure() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(remote_status_code(&root.path().join("missing")), UNAVAILABLE_CODE);
    let file = root.path().join("file");
    std::fs::write(&file, b"not a directory").unwrap();
    assert_eq!(remote_status_code(&file.join("child")), REPO_CODE);
    if unsafe { libc::geteuid() } != 0 {
        let blocked = root.path().join("blocked");
        let nested = blocked.join("runtime");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(DENIED_DIRECTORY_MODE))
            .unwrap();
        let result = remote_status_code(&nested);
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
            .unwrap();
        assert_eq!(result, REPO_CODE);
    }
}

#[test]
fn daemon_target_distinguishes_absent_socket_from_connect_failures() {
    let runtime = tempfile::tempdir().unwrap();
    std::fs::write(runtime.path().join(TOKEN_NAME), vec![71; TOKEN_BYTES]).unwrap();
    let socket = runtime.path().join(SOCKET_NAME);
    assert_eq!(remote_status_code(runtime.path()), UNAVAILABLE_CODE);
    let listener = UnixListener::bind(&socket).unwrap();
    drop(listener);
    assert!(std::fs::symlink_metadata(&socket).is_ok());
    assert_eq!(remote_status_code(runtime.path()), UNAVAILABLE_CODE);
    std::fs::remove_file(&socket).unwrap();
    std::os::unix::fs::symlink("missing", &socket).unwrap();
    assert_eq!(remote_status_code(runtime.path()), REPO_CODE);
    std::fs::remove_file(&socket).unwrap();
    std::fs::create_dir(&socket).unwrap();
    assert_eq!(remote_status_code(runtime.path()), REPO_CODE);
}

fn discovery_status_code(repository: &std::path::Path, base: &std::path::Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .args(DISCOVERY_ARGS)
        .env("GITVANE_DAEMON_RUNTIME_BASE", base)
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .env("GITVANE_DATA_DIR", base.parent().unwrap().join("app-data"))
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    reply["code"].as_str().unwrap().to_owned()
}

#[test]
fn daemon_discovery_preserves_runtime_io_failures() {
    let fixture = common::repository();
    let missing = fixture.temp.path().join("missing-runtime-base");
    assert_eq!(discovery_status_code(&fixture.path, &missing), "remote_transport");

    let base = fixture.temp.path().join("runtime-base");
    std::fs::write(&base, b"not a directory").unwrap();
    assert_eq!(discovery_status_code(&fixture.path, &base), REPO_CODE);

    std::fs::remove_file(&base).unwrap();
    std::fs::create_dir(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    let runtime = base.join("gv-unreadable-token");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    std::fs::create_dir(runtime.join(TOKEN_NAME)).unwrap();
    let listener = UnixListener::bind(runtime.join(SOCKET_NAME)).unwrap();
    assert_eq!(discovery_status_code(&fixture.path, &base), "credential_file");
    drop(listener);
}

#[test]
fn daemon_target_keeps_socket_permission_denial_as_io_failure() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let runtime = root.path().join("runtime");
    let blocked = root.path().join("blocked");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(runtime.join(TOKEN_NAME), vec![71; TOKEN_BYTES]).unwrap();
    let listener = UnixListener::bind(blocked.join("listener.sock")).unwrap();
    std::os::unix::fs::symlink(blocked.join("listener.sock"), runtime.join(SOCKET_NAME)).unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(DENIED_DIRECTORY_MODE))
        .unwrap();
    let result = remote_status_code(&runtime);
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    drop(listener);
    assert_eq!(result, REPO_CODE);
}

#[cfg(unix)]
#[test]
fn oversized_daemon_token_is_rejected_without_waiting_for_eof() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let runtime = tempfile::tempdir().unwrap();
    let token = runtime.path().join(TOKEN_NAME);
    let path = CString::new(token.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let mut writer = OpenOptions::new().read(true).write(true).open(&token).unwrap();
    writer.write_all(&[71; TOKEN_BYTES + 1]).unwrap();

    let mut child = remote_status(runtime.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + TOKEN_REJECTION_DEADLINE;
    let finished_before_eof = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        thread::sleep(POLL_INTERVAL);
    };
    drop(writer);
    let output = child.wait_with_output().unwrap();
    assert!(finished_before_eof, "daemon token read waited for EOF");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
}

#[test]
fn forwarded_refused_socket_is_retried_with_a_bound() {
    let runtime = tempfile::tempdir().unwrap();
    std::fs::write(runtime.path().join(TOKEN_NAME), vec![71; TOKEN_BYTES]).unwrap();
    drop(UnixListener::bind(runtime.path().join(SOCKET_NAME)).unwrap());
    let started = Instant::now();
    assert_eq!(remote_status_code(runtime.path()), UNAVAILABLE_CODE);
    assert!(started.elapsed() >= Duration::from_secs(3));
    assert!(started.elapsed() < Duration::from_secs(8));
}
