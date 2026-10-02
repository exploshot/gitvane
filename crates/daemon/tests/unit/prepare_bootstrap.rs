use super::*;
use shared_types::daemon_bootstrap::decode_bootstrap_request;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::time::Duration;

const FRAME_TEST_IDLE_LIMIT: Duration = Duration::from_secs(30);
const FRAME_TEST_TOTAL_LIMIT: Duration = Duration::from_millis(1500);
const FRAME_TEST_HANG_GUARD: Duration = Duration::from_secs(10);
const FRAME_TEST_WRITE_COUNT: usize = 8;

#[test]
fn progressing_frame_still_expires_at_overall_limit() {
    let (input, mut output) = UnixStream::pair().unwrap();
    let (started_sender, started_receiver) = std::sync::mpsc::channel();
    let (finished_sender, finished_receiver) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut writes = 0;
        for _ in 0..FRAME_TEST_WRITE_COUNT {
            if output.write_all(b"x").is_err() {
                break;
            }
            writes += 1;
        }
        started_sender.send(()).unwrap();
        finished_receiver.recv().unwrap();
        writes
    });
    started_receiver.recv().unwrap();
    let (result_sender, result_receiver) = std::sync::mpsc::channel();
    let started = Instant::now();
    let reader = std::thread::spawn(move || {
        result_sender
            .send(read_frame_from(
                &input,
                &AtomicBool::new(false),
                FRAME_TEST_IDLE_LIMIT,
                FRAME_TEST_TOTAL_LIMIT,
            ))
            .unwrap();
    });
    let error = result_receiver.recv_timeout(FRAME_TEST_HANG_GUARD).unwrap().unwrap_err();
    assert!(matches!(
        error,
        Error::Io { operation: "stream_deadline", source }
            if source.kind() == std::io::ErrorKind::TimedOut
    ));
    assert!(started.elapsed() >= FRAME_TEST_TOTAL_LIMIT);
    reader.join().unwrap();
    finished_sender.send(()).unwrap();
    assert_eq!(writer.join().unwrap(), FRAME_TEST_WRITE_COUNT);
}

struct Fixture {
    _temporary: tempfile::TempDir,
    root: std::path::PathBuf,
    request: DaemonBootstrapRequest,
    image: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(PRIVATE_DIRECTORY)).unwrap();
        for name in ["home", "runtime", "repository"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(PRIVATE_DIRECTORY))
                .unwrap();
        }
        fs::write(root.join("repository/tracked.txt"), b"nonempty fixture").unwrap();
        assert_eq!(fs::read_dir(root.join("repository")).unwrap().count(), 1);
        let image = b"unit fixture executable snapshot".to_vec();
        let artifact = serde_json::json!({
            "schemaVersion": 1, "product": "gitvane-daemon", "binaryVersion": env!("CARGO_PKG_VERSION"),
            "protocolVersion": shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,
            "target": "x86_64-unknown-linux-musl", "byteLength": image.len(),
            "sha256": format!("{:x}", Sha256::digest(&image)),
        });
        let wire = serde_json::json!({
            "schemaVersion": 1, "managedHome": root.join("home"), "runtimeBase": root.join("runtime"),
            "sessionId": "a".repeat(32), "artifactManifestJson": artifact.to_string(),
            "repositories": [{"label": "Populated", "path": root.join("repository")}],
        });
        let request = decode_bootstrap_request(
            &serde_json::to_vec(&wire).unwrap(),
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap();
        Self { _temporary: temporary, root, request, image }
    }
}

#[test]
fn failed_receipt_removes_attempt_config_and_token_but_preserves_published_image() {
    let fixture = Fixture::new();
    let cancelled = AtomicBool::new(false);
    let error = prepare(
        &fixture.request,
        &BootstrapToken::from_bytes([53; 32]),
        &fixture.image,
        &cancelled,
        |receipt| {
            assert!(!receipt.is_empty());
            let config =
                crate::config::load(Path::new(&fixture.request.runtime_directory())).unwrap();
            assert_eq!(config.repositories.len(), 1);
            assert_eq!(
                Path::new(&fixture.request.socket_path()),
                config.path.join(crate::config::SOCKET_NAME)
            );
            assert_eq!(config.token, [53; 32]);
            assert_eq!(fs::read_dir(&config.path).unwrap().count(), 2);
            Err(io_kind("injected_receipt", std::io::ErrorKind::BrokenPipe))
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::Io { operation: "injected_receipt", .. }));
    assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 0);
    assert_eq!(fs::read(fixture.request.executable_path()).unwrap(), fixture.image);
    assert_eq!(fs::read_dir(fixture.root.join("home/.gitvane/bin")).unwrap().count(), 1);
}

#[test]
fn journal_cleans_only_recorded_inodes_and_preserves_both_errors_for_replacement() {
    let fixture = Fixture::new();
    let parent = base_directory(&fixture.root.join("runtime"), true).unwrap();
    let mut journal = Journal::default();
    let directory = journal.directory(&parent, "attempt").unwrap();
    journal.file(&directory, "token", b"recorded token", PRIVATE_FILE).unwrap();
    assert_eq!(journal.entries.len(), 2);
    let token = fixture.root.join("runtime/attempt/token");
    fs::rename(&token, token.with_file_name("retained")).unwrap();
    fs::write(&token, b"replacement survives").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(PRIVATE_FILE)).unwrap();
    let error = journal.failure(Error::Conflict);
    match error {
        Error::CleanupFailed { primary, cleanup } => {
            assert!(matches!(*primary, Error::Conflict));
            assert!(matches!(*cleanup, Error::UnsafeResource));
        }
        other => panic!("unexpected error: {other}"),
    }
    assert_eq!(fs::read(&token).unwrap(), b"replacement survives");
    assert_eq!(fs::read(token.with_file_name("retained")).unwrap(), b"recorded token");
    assert_eq!(fs::read_dir(token.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn journal_partial_attempt_cleanup_preserves_unrecorded_sibling() {
    let fixture = Fixture::new();
    let parent = base_directory(&fixture.root.join("runtime"), true).unwrap();
    fs::write(fixture.root.join("runtime/unrelated"), b"must survive").unwrap();
    let mut journal = Journal::default();
    let directory = journal.directory(&parent, "attempt").unwrap();
    journal.file(&directory, CONFIG_FILE, b"created config", PRIVATE_FILE).unwrap();
    assert_eq!(journal.entries.len(), 2);
    assert!(matches!(journal.failure(Error::InvalidFrame), Error::InvalidFrame));
    assert!(journal.entries.is_empty());
    assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 1);
    assert_eq!(fs::read(fixture.root.join("runtime/unrelated")).unwrap(), b"must survive");
}

#[test]
fn journal_removes_created_directory_when_open_fails() {
    let fixture = Fixture::new();
    let parent = base_directory(&fixture.root.join("runtime"), true).unwrap();
    let path = fixture.root.join("runtime/attempt");
    let mut journal = Journal::default();
    let error = journal
        .directory_with(&parent, "attempt", |_, _| {
            Err(io_kind("injected_open", std::io::ErrorKind::Other))
        })
        .unwrap_err();
    assert!(matches!(&error, Error::Io { operation: "injected_open", .. }));
    assert!(path.is_dir());
    assert!(matches!(journal.failure(error), Error::Io { operation: "injected_open", .. }));
    assert!(!path.exists());
}

#[test]
fn cancellation_before_install_creates_no_attempt_or_managed_state() {
    let fixture = Fixture::new();
    let error = prepare(
        &fixture.request,
        &BootstrapToken::from_bytes([53; 32]),
        &fixture.image,
        &AtomicBool::new(true),
        |_| panic!("cancelled preparation emitted a receipt"),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Io { operation: "cancelled", .. }));
    assert_eq!(fs::read_dir(fixture.root.join("home")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(fixture.root.join("runtime")).unwrap().count(), 0);
}
