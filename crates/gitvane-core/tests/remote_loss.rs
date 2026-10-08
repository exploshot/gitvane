use std::collections::BTreeSet;
use std::path::Path;

use gitvane_core::remote_loss::{
    DEFAULT_ROTATION, LOG_FILE_NAME, ProcessEvidence, RemoteLossEvidence, RemoteLossLog,
    RotationPolicy, SSH_FAILURE_EXIT_CODE, TAIL_TEXT_BYTES, classify_loss, loss_tail, rotated,
};
use providers_remote::SshStderrTail;
use shared_errors::RemoteConnectError;
use shared_types::remote_connect::{RemoteLossCause, RemoteLossLimit, RemoteLossSide};

const SHARED_TYPES_SOURCE: &str = include_str!("../../shared-types/src/remote_connect.rs");
const SESSION_ID: &str = "0123456789abcdef";
const SMALL_FILE_BYTES: u64 = 4096;
const SMALL_ROTATED_FILES: usize = 2;
const RECORDS_WRITTEN: usize = 60;
const RECORD_TAIL_BYTES: usize = 500;
const DAEMON_EXIT_CODE: i32 = 3;
const TUNNEL_EXIT_CODE: i32 = 1;
const MINIMUM_VARIANTS: usize = 4;

fn variants(name: &str) -> Vec<String> {
    let syntax = syn::parse_file(SHARED_TYPES_SOURCE).unwrap();
    syntax
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => {
                Some(item.variants.into_iter().map(|variant| variant.ident.to_string()).collect())
            }
            _ => None,
        })
        .unwrap()
}

fn limit_named(name: &str) -> RemoteLossLimit {
    match name {
        "PongTimeout" => RemoteLossLimit::PongTimeout,
        "InvalidationSize" => RemoteLossLimit::InvalidationSize,
        "FrameSize" => RemoteLossLimit::FrameSize,
        "QueueOverflow" => RemoteLossLimit::QueueOverflow,
        "PeerClosed" => RemoteLossLimit::PeerClosed,
        unmapped => panic!("RemoteLossLimit::{unmapped} has no classification scenario"),
    }
}

fn running(text: &str) -> ProcessEvidence {
    ProcessEvidence {
        exited: false,
        exit_code: None,
        stderr: SshStderrTail { bytes: text.as_bytes().to_vec(), truncated: false },
    }
}

fn exited(code: Option<i32>, text: &str) -> ProcessEvidence {
    ProcessEvidence { exited: true, exit_code: code, ..running(text) }
}

fn evidence(
    tunnel: ProcessEvidence,
    launcher: ProcessEvidence,
    limit: Option<RemoteLossLimit>,
) -> RemoteLossEvidence {
    RemoteLossEvidence { tunnel, launcher, client_limit: limit }
}

fn side_name(side: RemoteLossSide) -> String {
    format!("{side:?}")
}

fn cause_with_tail(bytes: usize) -> RemoteLossCause {
    classify_loss(&evidence(
        running(""),
        exited(Some(DAEMON_EXIT_CODE), &"x".repeat(bytes)),
        Some(RemoteLossLimit::PeerClosed),
    ))
}

fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

#[test]
fn every_limit_variant_classifies_on_every_side_with_exit_codes() {
    let limit_names = variants("RemoteLossLimit");
    assert!(limit_names.len() >= MINIMUM_VARIANTS, "limit population {}", limit_names.len());
    let mut produced_sides = BTreeSet::new();
    let mut classified = 0;
    for name in &limit_names {
        let limit = limit_named(name);
        let tunnel = classify_loss(&evidence(
            exited(Some(TUNNEL_EXIT_CODE), "tunnel"),
            running("launcher"),
            Some(limit),
        ));
        assert_eq!(tunnel.side, RemoteLossSide::TunnelSsh);
        assert_eq!(tunnel.exit_code, Some(TUNNEL_EXIT_CODE));
        let launcher = classify_loss(&evidence(
            running(""),
            exited(Some(SSH_FAILURE_EXIT_CODE), "launcher"),
            Some(limit),
        ));
        assert_eq!(launcher.side, RemoteLossSide::LauncherSsh);
        assert_eq!(launcher.exit_code, Some(SSH_FAILURE_EXIT_CODE));
        let daemon = classify_loss(&evidence(
            running(""),
            exited(Some(DAEMON_EXIT_CODE), "daemon"),
            Some(limit),
        ));
        assert_eq!(daemon.side, RemoteLossSide::Daemon);
        assert_eq!(daemon.exit_code, Some(DAEMON_EXIT_CODE));
        let signalled = classify_loss(&evidence(running(""), exited(None, "signal"), Some(limit)));
        assert_eq!(signalled.side, RemoteLossSide::Daemon);
        assert_eq!(signalled.exit_code, None);
        let socket = classify_loss(&evidence(running(""), running("launcher"), Some(limit)));
        assert_eq!(socket.side, RemoteLossSide::WebSocket);
        assert_eq!(socket.exit_code, None);
        for cause in [&tunnel, &launcher, &daemon, &signalled, &socket] {
            assert_eq!(cause.limit, Some(limit));
            classified += 1;
            produced_sides.insert(side_name(cause.side));
        }
    }
    assert_eq!(classified, limit_names.len() * 5);
    let declared_sides: BTreeSet<String> = variants("RemoteLossSide").into_iter().collect();
    assert!(declared_sides.len() >= MINIMUM_VARIANTS, "side population {}", declared_sides.len());
    assert_eq!(produced_sides, declared_sides);
}

#[test]
fn loss_without_a_transport_limit_keeps_the_limit_unset() {
    let cause = classify_loss(&evidence(running(""), running(""), None));
    assert_eq!(cause.side, RemoteLossSide::WebSocket);
    assert_eq!(cause.limit, None);
    assert!(cause.tunnel_stderr.is_none() && cause.launcher_stderr.is_none());
}

#[test]
fn both_stderr_tails_are_carried_independently() {
    let cause = classify_loss(&evidence(
        exited(Some(TUNNEL_EXIT_CODE), "tunnel said no"),
        running("launcher said no"),
        None,
    ));
    assert_eq!(cause.tunnel_stderr.as_ref().map(|tail| tail.text.as_str()), Some("tunnel said no"));
    assert_eq!(
        cause.launcher_stderr.as_ref().map(|tail| tail.text.as_str()),
        Some("launcher said no")
    );
}

#[test]
fn stderr_tail_text_is_bounded_valid_and_free_of_control_characters() {
    let mut bytes = Vec::new();
    for round in 0..(TAIL_TEXT_BYTES / 2) {
        bytes.extend_from_slice("\u{e9}\x1b[31m\r\n".as_bytes());
        bytes.push(0xff);
        bytes.push(u8::try_from(round % 26).unwrap() + b'a');
    }
    assert!(bytes.len() > TAIL_TEXT_BYTES);
    let tail = loss_tail(&SshStderrTail { bytes, truncated: false }).unwrap();
    assert!(tail.text.len() <= TAIL_TEXT_BYTES);
    assert!(tail.truncated);
    assert!(
        tail.text
            .chars()
            .all(|character| !character.is_control() || character == '\n' || character == '\t')
    );
    assert!(tail.text.contains('\n'));
}

#[test]
fn stderr_tail_below_the_bound_is_untouched_and_empty_tail_is_absent() {
    let tail = loss_tail(&SshStderrTail { bytes: b"short".to_vec(), truncated: false }).unwrap();
    assert_eq!((tail.text.as_str(), tail.truncated), ("short", false));
    let inherited =
        loss_tail(&SshStderrTail { bytes: b"short".to_vec(), truncated: true }).unwrap();
    assert!(inherited.truncated);
    assert!(loss_tail(&SshStderrTail::default()).is_none());
}

#[test]
fn rotation_keeps_every_file_within_the_limit_and_the_file_count_bounded() {
    let directory = tempfile::tempdir().unwrap();
    let policy =
        RotationPolicy { max_file_bytes: SMALL_FILE_BYTES, rotated_files: SMALL_ROTATED_FILES };
    let log = RemoteLossLog::at(directory.path().to_path_buf(), policy);
    let cause = cause_with_tail(RECORD_TAIL_BYTES);
    for _ in 0..RECORDS_WRITTEN {
        log.record(SESSION_ID, &cause).unwrap();
        let mut sizes = vec![file_bytes(&directory.path().join(LOG_FILE_NAME))];
        for index in 1..=SMALL_ROTATED_FILES {
            if rotated(directory.path(), index).exists() {
                sizes.push(file_bytes(&rotated(directory.path(), index)));
            }
        }
        assert!(sizes.iter().all(|size| *size <= SMALL_FILE_BYTES), "{sizes:?}");
    }
    let names: BTreeSet<String> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 1 + SMALL_ROTATED_FILES, "{names:?}");
    assert!(rotated(directory.path(), 1).exists());
    assert!(!rotated(directory.path(), SMALL_ROTATED_FILES + 1).exists());
}

#[test]
fn newest_record_lands_in_the_current_file_with_session_and_cause() {
    let directory = tempfile::tempdir().unwrap();
    let log = RemoteLossLog::at(directory.path().to_path_buf(), DEFAULT_ROTATION);
    log.record(SESSION_ID, &cause_with_tail(RECORD_TAIL_BYTES)).unwrap();
    let written = std::fs::read_to_string(directory.path().join(LOG_FILE_NAME)).unwrap();
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 1);
    let record: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(record["sessionId"], SESSION_ID);
    assert_eq!(record["cause"]["side"], "daemon");
    assert_eq!(record["cause"]["exitCode"], DAEMON_EXIT_CODE);
    assert_eq!(record["cause"]["limit"], "peerClosed");
    assert!(record["recordedAtUnixMs"].as_u64().unwrap() > 0);
}

#[test]
fn record_larger_than_the_file_limit_is_a_typed_error_and_writes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let log = RemoteLossLog::at(
        directory.path().to_path_buf(),
        RotationPolicy { max_file_bytes: 64, rotated_files: 1 },
    );
    let error = log.record(SESSION_ID, &cause_with_tail(RECORD_TAIL_BYTES)).unwrap_err();
    assert!(matches!(error, RemoteConnectError::Io { operation: "write_remote_loss_log", .. }));
    assert!(!directory.path().join(LOG_FILE_NAME).exists());
}

#[test]
fn unwritable_log_directory_is_a_typed_error() {
    let directory = tempfile::tempdir().unwrap();
    let blocker = directory.path().join("blocker");
    std::fs::write(&blocker, b"file").unwrap();
    let log = RemoteLossLog::at(blocker.join("logs"), DEFAULT_ROTATION);
    let error = log.record(SESSION_ID, &cause_with_tail(RECORD_TAIL_BYTES)).unwrap_err();
    assert!(matches!(
        error,
        RemoteConnectError::Io { operation: "create_remote_loss_log_directory", .. }
    ));
}
