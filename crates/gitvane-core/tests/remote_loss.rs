use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use gitvane_core::remote_loss::{
    DEFAULT_ROTATION, LOG_FILE_NAME, ProcessEvidence, RemoteLossEvidence, RemoteLossLog,
    RotationPolicy, TAIL_TEXT_BYTES, classify_loss, loss_tail, rotated,
};
use providers_remote::SshStderrTail;
use shared_errors::RemoteConnectError;
use shared_types::remote_connect::{RemoteLossCause, RemoteLossLimit};

const SESSION_ID: &str = "0123456789abcdef";
const SMALL_FILE_BYTES: u64 = 4096;
const SMALL_ROTATED_FILES: usize = 2;
const RECORDS_WRITTEN: usize = 60;
const RECORD_TAIL_BYTES: usize = 500;
const DAEMON_EXIT_CODE: i32 = 3;
const LOOSE_DIRECTORY_MODE: u32 = 0o777;
const LOOSE_FILE_MODE: u32 = 0o666;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;
const MODE_BITS: u32 = 0o777;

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
fn stderr_tail_text_is_bounded_valid_and_free_of_control_characters() {
    let mut bytes = Vec::new();
    for round in 0..(TAIL_TEXT_BYTES / 2) {
        bytes.extend_from_slice("\u{e9}\x1b[31m\r\n".as_bytes());
        bytes.push(0xff);
        bytes.push(u8::try_from(round % 26).unwrap() + b'a');
    }
    assert!(bytes.len() > TAIL_TEXT_BYTES);
    let tail = loss_tail(&SshStderrTail { bytes, truncated: false }).unwrap();
    assert!(!tail.text.is_empty());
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
fn existing_loss_log_permissions_are_enforced_on_each_open() {
    let directory = tempfile::tempdir().unwrap();
    let current = directory.path().join(LOG_FILE_NAME);
    std::fs::write(&current, b"old\n").unwrap();
    let log = RemoteLossLog::at(directory.path().to_path_buf(), DEFAULT_ROTATION);
    for _ in 0..2 {
        std::fs::set_permissions(
            directory.path(),
            std::fs::Permissions::from_mode(LOOSE_DIRECTORY_MODE),
        )
        .unwrap();
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(LOOSE_FILE_MODE))
            .unwrap();
        log.record(SESSION_ID, &cause_with_tail(0)).unwrap();
        let directory_mode = std::fs::metadata(directory.path()).unwrap().permissions().mode();
        let file_mode = std::fs::metadata(&current).unwrap().permissions().mode();
        assert_eq!(directory_mode & MODE_BITS, PRIVATE_DIRECTORY_MODE);
        assert_eq!(file_mode & MODE_BITS, PRIVATE_FILE_MODE);
    }
}

#[test]
fn symlinked_log_directory_is_rejected_without_changing_target_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(LOOSE_DIRECTORY_MODE))
        .unwrap();
    let log_directory = directory.path().join("logs");
    std::os::unix::fs::symlink(&target, &log_directory).unwrap();
    let log = RemoteLossLog::at(log_directory, DEFAULT_ROTATION);

    let error = log.record(SESSION_ID, &cause_with_tail(0)).unwrap_err();

    assert!(matches!(
        error,
        RemoteConnectError::Io { operation: "secure_remote_loss_log_directory", .. }
    ));
    let target_mode = std::fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(target_mode & MODE_BITS, LOOSE_DIRECTORY_MODE);
    assert!(!target.join(LOG_FILE_NAME).exists());
}

#[test]
fn symlinked_current_log_is_rejected_without_changing_target() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target.log");
    std::fs::write(&target, b"outside\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(LOOSE_FILE_MODE)).unwrap();
    let current = directory.path().join(LOG_FILE_NAME);
    std::os::unix::fs::symlink(&target, &current).unwrap();
    let log = RemoteLossLog::at(directory.path().to_path_buf(), DEFAULT_ROTATION);

    let error = log.record(SESSION_ID, &cause_with_tail(0)).unwrap_err();

    assert!(matches!(error, RemoteConnectError::Io { operation: "open_remote_loss_log", .. }));
    assert_eq!(std::fs::read(&target).unwrap(), b"outside\n");
    let target_mode = std::fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(target_mode & MODE_BITS, LOOSE_FILE_MODE);
}
