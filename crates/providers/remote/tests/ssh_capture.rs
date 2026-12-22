#![cfg(unix)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

#[path = "../src/ssh_capture.rs"]
mod ssh_capture;

use ssh_capture::SessionFailure;

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const KNOWN_HOSTS: &str = "known_hosts";
const OVERSIZED_BYTES: u64 = ssh_capture::MAX_KNOWN_HOSTS_BYTES + 1;
const CAPTURE_OUTPUT: &str = "abcdef";
const CAPTURE_LIMIT: usize = 3;
const CAPTURE_CHUNK_SIZE: usize = 2;
const EXACT_OUTPUT: &str = "abc";

#[test]
fn trust_anchor_checks_paths_types_and_size() {
    let root = tempfile::tempdir().expect("tempdir");
    let missing = root.path().join("missing");
    let existing = root.path().join(KNOWN_HOSTS);
    std::fs::write(&existing, b"key").expect("known hosts");
    assert_eq!(ssh_capture::trusted_anchor(&missing), Ok(()));
    assert_eq!(ssh_capture::trusted_anchor(&root.path().join(".ssh").join(KNOWN_HOSTS)), Ok(()));
    assert_eq!(ssh_capture::trusted_anchor(&existing), Ok(()));
    assert_eq!(ssh_capture::trusted_anchor(Path::new(ssh_capture::EMPTY_KNOWN_HOSTS)), Ok(()));
    assert_eq!(
        ssh_capture::trusted_anchor(Path::new("relative/known_hosts"))
            .map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_PATH_UNSUPPORTED)
    );
    assert_eq!(
        ssh_capture::trusted_anchor(&root.path().join("white space"))
            .map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_PATH_UNSUPPORTED)
    );
    assert_eq!(
        ssh_capture::trusted_anchor(root.path()).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_NOT_A_FILE)
    );
    std::fs::File::create(&existing).expect("file").set_len(OVERSIZED_BYTES).expect("resize");
    assert_eq!(
        ssh_capture::trusted_anchor(&existing).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_TOO_LARGE)
    );
}

#[test]
fn trust_anchor_refuses_symlinks_and_files_writable_by_other_users() {
    let root = tempfile::tempdir().expect("tempdir");
    let existing = root.path().join(KNOWN_HOSTS);
    let linked = root.path().join("linked_hosts");
    std::fs::write(&existing, b"key").expect("known hosts");
    symlink(&existing, &linked).expect("symlink");
    assert!(ssh_capture::trusted_anchor(&linked).is_err());
    for mode in [0o620, 0o602] {
        std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(mode))
            .expect("known hosts permissions");
        assert!(ssh_capture::trusted_anchor(&existing).is_err());
    }
}

#[test]
fn trust_anchor_refuses_symlinked_and_writable_parent_directories() {
    let root = tempfile::tempdir().expect("tempdir");
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).expect("parent");
    let hosts = parent.join(KNOWN_HOSTS);
    std::fs::write(&hosts, b"key").expect("known hosts");
    let linked = root.path().join("linked");
    symlink(&parent, &linked).expect("parent symlink");
    assert_eq!(
        ssh_capture::trusted_anchor(&linked.join(KNOWN_HOSTS)).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_SYMLINK)
    );
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o722))
        .expect("parent permissions");
    assert_eq!(
        ssh_capture::trusted_anchor(&hosts).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_UNSAFE_PERMISSIONS)
    );
}

#[test]
fn trust_anchor_refuses_missing_file_in_sticky_writable_directory() {
    let root = tempfile::tempdir().expect("tempdir");
    let shared = root.path().join("shared");
    std::fs::create_dir(&shared).expect("shared directory");
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777))
        .expect("sticky permissions");
    let missing = shared.join(KNOWN_HOSTS);
    assert_eq!(
        ssh_capture::trusted_anchor(&missing).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_MISSING)
    );
    assert_eq!(
        ssh_capture::trusted_anchor(&shared.join(".ssh").join(KNOWN_HOSTS))
            .map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_MISSING)
    );
    std::fs::write(&missing, b"key").expect("known hosts");
    assert_eq!(ssh_capture::trusted_anchor(&missing), Ok(()));
}

#[cfg(target_os = "macos")]
#[test]
fn trust_anchor_accepts_empty_parent_acl() {
    let root = tempfile::tempdir().expect("tempdir");
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).expect("parent");
    let status = std::process::Command::new("chmod")
        .arg("-N")
        .arg(&parent)
        .status()
        .expect("clear parent ACL");
    assert!(status.success(), "chmod must clear the parent ACL");
    let hosts = parent.join(KNOWN_HOSTS);
    std::fs::write(&hosts, b"key").expect("known hosts");
    assert_eq!(ssh_capture::trusted_anchor(&hosts), Ok(()));
}

#[cfg(target_os = "macos")]
#[test]
fn trust_anchor_accepts_read_only_parent_acl_after_last_entry() {
    let root = tempfile::tempdir().expect("tempdir");
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).expect("parent");
    let hosts = parent.join(KNOWN_HOSTS);
    std::fs::write(&hosts, b"key").expect("known hosts");
    let status = std::process::Command::new("chmod")
        .arg("+a")
        .arg("everyone allow read")
        .arg(&parent)
        .status()
        .expect("chmod parent ACL");
    assert!(status.success(), "chmod must install the parent ACL");
    assert_eq!(ssh_capture::trusted_anchor(&hosts), Ok(()));
}

#[cfg(target_os = "macos")]
#[test]
fn trust_anchor_accepts_read_only_acl_after_last_entry() {
    let root = tempfile::tempdir().expect("tempdir");
    let hosts = root.path().join(KNOWN_HOSTS);
    std::fs::write(&hosts, b"key").expect("known hosts");
    let status = std::process::Command::new("chmod")
        .arg("+a")
        .arg("everyone allow read")
        .arg(&hosts)
        .status()
        .expect("chmod ACL");
    assert!(status.success(), "chmod must install the ACL");
    assert_eq!(ssh_capture::trusted_anchor(&hosts), Ok(()));
}

#[cfg(target_os = "macos")]
#[test]
fn trust_anchor_refuses_acl_write_grant_without_mode_write_bits() {
    let root = tempfile::tempdir().expect("tempdir");
    let hosts = root.path().join(KNOWN_HOSTS);
    std::fs::write(&hosts, b"key").expect("known hosts");
    let status = std::process::Command::new("chmod")
        .arg("+a")
        .arg("everyone allow write")
        .arg(&hosts)
        .status()
        .expect("chmod ACL");
    assert!(status.success(), "chmod must install the ACL");
    let mode = std::fs::metadata(&hosts).expect("known hosts metadata").permissions().mode();
    assert_eq!(mode & 0o022, 0, "mode bits must not expose the ACL grant");
    assert_eq!(
        ssh_capture::trusted_anchor(&hosts).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_UNSAFE_PERMISSIONS)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn trust_anchor_refuses_parent_acl_write_grant_without_mode_write_bits() {
    let root = tempfile::tempdir().expect("tempdir");
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).expect("parent");
    let hosts = parent.join(KNOWN_HOSTS);
    std::fs::write(&hosts, b"key").expect("known hosts");
    let status = std::process::Command::new("chmod")
        .arg("+a")
        .arg("everyone allow write")
        .arg(&parent)
        .status()
        .expect("chmod ACL");
    assert!(status.success(), "chmod must install the ACL");
    let mode = std::fs::metadata(&parent).expect("parent metadata").permissions().mode();
    assert_eq!(mode & 0o022, 0, "mode bits must not expose the ACL grant");
    assert_eq!(
        ssh_capture::trusted_anchor(&hosts).map_err(|refusal| refusal.reason),
        Err(ssh_capture::TRUST_UNSAFE_PERMISSIONS)
    );
}

#[test]
fn session_failure_classification_preserves_priority() {
    let cases = [
        (b"Host key verification failed.".as_slice(), SessionFailure::HostKeyUnverified),
        (
            b"Unable to negotiate with fixture.example.test port 22: no matching host key type found. Their offer: ssh-rsa"
                .as_slice(),
            SessionFailure::HostKeyUnverified,
        ),
        (b"Permission denied".as_slice(), SessionFailure::AuthenticationFailed),
        (
            b"fixture-user@fixture.example.test: Permission denied (publickey).".as_slice(),
            SessionFailure::AuthenticationFailed,
        ),
        (b"Connection refused".as_slice(), SessionFailure::HostUnreachable),
        (
            b"ssh: connect to host fixture.example.test port 22: Connection refused".as_slice(),
            SessionFailure::HostUnreachable,
        ),
        (b"Connection closed by 49.12.32.17 port 22".as_slice(), SessionFailure::HostUnreachable),
        (
            b"ssh: connect to host fixture.example.test port 22: Operation timed out".as_slice(),
            SessionFailure::HostUnreachable,
        ),
        (
            b"ssh: connect to host fixture.example.test port 22: Connection timed out".as_slice(),
            SessionFailure::HostUnreachable,
        ),
        (b"Connection timed out during banner exchange".as_slice(), SessionFailure::HostUnreachable),
        (b"Connection to 49.12.32.17 port 22 timed out".as_slice(), SessionFailure::HostUnreachable),
        (b"unrecognized ssh failure".as_slice(), SessionFailure::SessionFailed),
    ];
    let population = cases.len();
    assert!(population > 0);
    for (stderr, expected) in cases {
        assert_eq!(ssh_capture::classify_session_failure(stderr), expected);
    }
    assert_eq!(
        ssh_capture::classify_session_failure(b"Permission denied\nHost key verification failed."),
        SessionFailure::HostKeyUnverified
    );
}

#[test]
fn linux_resolver_failure_is_host_unreachable() {
    assert_eq!(
        ssh_capture::classify_session_failure(
            b"ssh: Could not resolve hostname fixture.example.test: Name or service not known"
        ),
        SessionFailure::HostUnreachable
    );
}

#[test]
fn macos_resolver_failure_is_host_unreachable() {
    assert_eq!(
        ssh_capture::classify_session_failure(
            b"ssh: Could not resolve hostname fixture.example.test: nodename nor servname provided, or not known\r\n"
        ),
        SessionFailure::HostUnreachable
    );
}

#[test]
fn session_failure_classification_rejects_embedded_remote_text() {
    let cases = [
        b"remote says host key verification failed.".as_slice(),
        b"remote says permission denied".as_slice(),
        b"remote says connection refused".as_slice(),
        b"remote says: Permission denied (publickey).".as_slice(),
        b"ssh: connect to host remote text port 22: Connection refused".as_slice(),
        b"fake: @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @".as_slice(),
        b"remote says no matching host key type found".as_slice(),
        b"Connection closed by arbitrary remote text port 22".as_slice(),
    ];
    let population = cases.len();
    assert!(population > 0);
    for stderr in cases {
        assert_eq!(ssh_capture::classify_session_failure(stderr), SessionFailure::SessionFailed);
    }
}

#[test]
fn changed_host_key_is_a_typed_failure_even_inside_cleanup_wrappers() {
    use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
    use shared_types::remote_connect::{RemoteConnectFailure, RemoteConnectFailureCode as Code};
    let stderr = b"@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nPermission denied";
    let error = Error::CleanupFailed {
        primary: Box::new(Error::Exited {
            phase: Phase::Upload,
            code: Some(ssh_capture::SSH_FAILURE_EXIT),
        }),
        cleanup: Box::new(Error::Timeout { phase: Phase::Shutdown, budget: TIMEOUT_BUDGET }),
    };
    let classified = ssh_capture::classify_connect_error(error, stderr);
    let failure = RemoteConnectFailure::from_error(&classified);
    assert_eq!(failure.code(), Code::HostKeyChanged);
    assert_eq!(failure.cleanup_code(), Some(Code::TimedOut));
    assert_eq!(
        failure.phase(),
        Some(shared_types::remote_connect::RemoteConnectFailurePhase::Upload)
    );
    assert!(!format!("{classified:?}").contains("Permission denied"));
    let interrupted_upload = Error::Io {
        phase: Phase::Upload,
        operation: ssh_capture::SSH_STDIN_OPERATION,
        source: std::io::ErrorKind::BrokenPipe.into(),
    };
    let classified = ssh_capture::classify_connect_error(interrupted_upload, stderr);
    assert_eq!(RemoteConnectFailure::from_error(&classified).code(), Code::HostKeyChanged);
    let interrupted_upload = Error::Io {
        phase: Phase::Upload,
        operation: ssh_capture::SSH_STDIN_OPERATION,
        source: std::io::ErrorKind::BrokenPipe.into(),
    };
    let classified = ssh_capture::classify_connect_error(interrupted_upload, b"Permission denied");
    assert_eq!(RemoteConnectFailure::from_error(&classified).code(), Code::AuthenticationRefused);
    let interrupted_upload = Error::Io {
        phase: Phase::Upload,
        operation: ssh_capture::SSH_STDIN_OPERATION,
        source: std::io::ErrorKind::BrokenPipe.into(),
    };
    let classified = ssh_capture::classify_connect_error(
        interrupted_upload,
        b"Connection closed by 49.12.32.17 port 22",
    );
    assert_eq!(RemoteConnectFailure::from_error(&classified).code(), Code::HostUnreachable);
}

#[tokio::test]
async fn reap_kills_a_running_child() {
    let mut child = tokio::process::Command::new("sleep")
        .arg(ssh_capture::CONNECT_TIMEOUT_SECONDS.to_string())
        .spawn()
        .expect("child");
    match ssh_capture::reap(&mut child).await {
        ssh_capture::ReapOutcome::Killed => {}
        ssh_capture::ReapOutcome::KillFailed(error) => panic!("kill failed: {error}"),
        ssh_capture::ReapOutcome::TimedOut => panic!("kill timed out"),
    }
}

#[tokio::test]
async fn capture_child_retains_bounded_output_after_exit() {
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", "printf abcdef; printf abcdef >&2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("child");
    let stdout = child.stdout.take().expect("stdout pipe");
    let stderr = child.stderr.take().expect("stderr pipe");
    let captured = match ssh_capture::capture_child(
        &mut child,
        stdout,
        stderr,
        CAPTURE_LIMIT,
        CAPTURE_LIMIT,
        CAPTURE_CHUNK_SIZE,
        Duration::from_secs(ssh_capture::CONNECT_TIMEOUT_SECONDS),
    )
    .await
    {
        Ok(captured) => captured,
        Err(ssh_capture::CaptureFailure::Wait(error))
        | Err(ssh_capture::CaptureFailure::Stdout(error))
        | Err(ssh_capture::CaptureFailure::Stderr(error)) => panic!("capture failed: {error}"),
        Err(ssh_capture::CaptureFailure::Timeout) => panic!("capture timed out"),
        Err(ssh_capture::CaptureFailure::Incomplete) => panic!("capture incomplete"),
    };
    assert!(captured.status.success());
    assert_eq!(captured.stdout.as_slice(), &CAPTURE_OUTPUT.as_bytes()[..CAPTURE_LIMIT]);
    assert_eq!(captured.stderr.as_slice(), &CAPTURE_OUTPUT.as_bytes()[..CAPTURE_LIMIT]);
    assert!(captured.stdout_truncated);
    assert!(captured.stderr_truncated);
}

#[tokio::test]
async fn capture_child_marks_only_bytes_beyond_the_limit_as_truncated() {
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", "printf abc; printf abcd >&2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("child");
    let stdout = child.stdout.take().expect("stdout pipe");
    let stderr = child.stderr.take().expect("stderr pipe");
    let captured = match ssh_capture::capture_child(
        &mut child,
        stdout,
        stderr,
        CAPTURE_LIMIT,
        CAPTURE_LIMIT,
        CAPTURE_CHUNK_SIZE,
        Duration::from_secs(ssh_capture::CONNECT_TIMEOUT_SECONDS),
    )
    .await
    {
        Ok(captured) => captured,
        Err(ssh_capture::CaptureFailure::Wait(error))
        | Err(ssh_capture::CaptureFailure::Stdout(error))
        | Err(ssh_capture::CaptureFailure::Stderr(error)) => panic!("capture failed: {error}"),
        Err(ssh_capture::CaptureFailure::Timeout) => panic!("capture timed out"),
        Err(ssh_capture::CaptureFailure::Incomplete) => panic!("capture incomplete"),
    };
    assert!(captured.status.success());
    assert_eq!(captured.stdout.as_slice(), EXACT_OUTPUT.as_bytes());
    assert_eq!(captured.stderr.as_slice(), EXACT_OUTPUT.as_bytes());
    assert!(!captured.stdout_truncated);
    assert!(captured.stderr_truncated);
}
