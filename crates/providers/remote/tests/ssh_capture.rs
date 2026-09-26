#![cfg(unix)]

use std::path::Path;

use tokio::io::AsyncWriteExt;

#[path = "../src/ssh_capture.rs"]
mod ssh_capture;

use ssh_capture::SessionFailure;

const KNOWN_HOSTS: &str = "known_hosts";
const OVERSIZED_BYTES: u64 = ssh_capture::MAX_KNOWN_HOSTS_BYTES + 1;
const CAPTURE_LIMIT: usize = 4;
const CAPTURE_CHUNK: usize = 2;
const CAPTURE_INPUT: &[u8] = b"abcdef";
const DRAIN_BYTES: usize = 1024 * 1024;
const DRAIN_CHUNK: usize = 4096;
const DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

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
async fn bounded_capture_keeps_previous_truncation_rule() {
    let (mut writer, reader) = tokio::io::duplex(CAPTURE_INPUT.len());
    writer.write_all(CAPTURE_INPUT).await.expect("write fixture");
    drop(writer);
    let (bytes, truncated) =
        ssh_capture::read_bounded(reader, CAPTURE_LIMIT, CAPTURE_CHUNK).await.expect("capture");
    assert_eq!(bytes.as_slice(), &CAPTURE_INPUT[..CAPTURE_LIMIT]);
    assert!(truncated);

    let (mut writer, reader) = tokio::io::duplex(CAPTURE_LIMIT);
    writer.write_all(&CAPTURE_INPUT[..CAPTURE_LIMIT]).await.expect("write exact bound");
    drop(writer);
    let (bytes, truncated) =
        ssh_capture::read_bounded(reader, CAPTURE_LIMIT, CAPTURE_CHUNK).await.expect("exact bound");
    assert_eq!(bytes.as_slice(), &CAPTURE_INPUT[..CAPTURE_LIMIT]);
    assert!(truncated);

    let (bytes, truncated) =
        ssh_capture::read_bounded(tokio::io::empty(), CAPTURE_LIMIT, CAPTURE_CHUNK)
            .await
            .expect("empty capture");
    assert!(bytes.is_empty());
    assert!(!truncated);
}

#[tokio::test]
async fn bounded_capture_drains_past_its_limit_until_writer_closes() {
    let (mut writer, reader) = tokio::io::duplex(DRAIN_CHUNK);
    let writing = tokio::spawn(async move {
        writer.write_all(&vec![b'x'; DRAIN_BYTES]).await.expect("write beyond bound");
    });
    let captured = tokio::time::timeout(
        DRAIN_TIMEOUT,
        ssh_capture::read_bounded(reader, CAPTURE_LIMIT, DRAIN_CHUNK),
    )
    .await
    .expect("reader must drain the entire pipe")
    .expect("capture");
    writing.await.expect("writer must finish");
    assert_eq!(captured.0, vec![b'x'; CAPTURE_LIMIT]);
    assert!(captured.1);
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
