#![cfg(unix)]

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

#[path = "../src/ssh_capture.rs"]
mod ssh_capture;

use ssh_capture::SessionFailure;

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
fn session_failure_classification_preserves_priority() {
    let cases = [
        (b"Host key verification failed".as_slice(), SessionFailure::HostKeyUnverified),
        (b"Permission denied".as_slice(), SessionFailure::AuthenticationFailed),
        (b"Connection refused".as_slice(), SessionFailure::HostUnreachable),
        (b"unrecognized ssh failure".as_slice(), SessionFailure::SessionFailed),
    ];
    let population = cases.len();
    assert!(population > 0);
    for (stderr, expected) in cases {
        assert_eq!(ssh_capture::classify_session_failure(stderr), expected);
    }
    assert_eq!(
        ssh_capture::classify_session_failure(b"Permission denied; host key verification failed"),
        SessionFailure::HostKeyUnverified
    );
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
