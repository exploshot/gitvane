#![cfg(unix)]

use crate::common::script_fixture;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use git2::{ObjectType, Oid};
use git_engine::structural_helper::{
    cleanup_helper, resolve_structurally_with_program_for_tests, StructuralAttemptDecline,
    StructuralBlobs, StructuralResolution,
};
use sha2::{Digest, Sha256};
use shared_errors::Error;

const HELPER: &str = env!("CARGO_BIN_EXE_gitvane-structural-helper");
const PATH: &str = "src/value.json";
const BASE: &[u8] = b"{\"a\":1}\n";
const OURS: &[u8] = b"{\"a\":1,\"b\":2}\n";
const THEIRS: &[u8] = b"{\"a\":1,\"c\":3}\n";
const FRAME_BYTES: usize = 4;
const OID_BYTES: usize = 20;
const MAX_BLOB_BYTES: usize = 1024 * 1024;
const OVERSIZED_RESPONSE_BYTES: usize = 4 * 1024 * 1024 + 5;
const SHORT_TIMEOUT: Duration = Duration::from_millis(50);
const NORMAL_TIMEOUT: Duration = Duration::from_secs(3);
const REPEATED_RUNS: usize = 3;
const MIN_REPEATED_RUNS: usize = 2;
const REQUIRED_DECLINE_CASES: usize = 5;

fn blobs() -> StructuralBlobs<'static> {
    StructuralBlobs { path: PATH, base: BASE, ours: OURS, theirs: THEIRS }
}

fn oid(source: &[u8]) -> [u8; OID_BYTES] {
    let object = Oid::hash_object(ObjectType::Blob, source).expect("hash blob");
    object.as_bytes().try_into().expect("oid length")
}

fn request(blobs: &StructuralBlobs<'_>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"GVSR");
    body.push(1);
    for size in [blobs.path.len(), blobs.base.len(), blobs.ours.len(), blobs.theirs.len()] {
        body.extend_from_slice(&u32::try_from(size).expect("size").to_be_bytes());
    }
    for source in [blobs.base, blobs.ours, blobs.theirs] {
        body.extend_from_slice(&oid(source));
    }
    body.extend_from_slice(blobs.path.as_bytes());
    body.extend_from_slice(blobs.base);
    body.extend_from_slice(blobs.ours);
    body.extend_from_slice(blobs.theirs);
    let mut framed = u32::try_from(body.len()).expect("frame size").to_be_bytes().to_vec();
    framed.extend_from_slice(&body);
    framed
}

fn helper_response(input: &[u8]) -> std::process::Output {
    let mut child = Command::new(HELPER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn helper");
    child.stdin.take().expect("stdin").write_all(input).expect("write request");
    child.wait_with_output().expect("wait helper")
}

fn framed_response(blobs: &StructuralBlobs<'_>, stale: bool) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"GVSP");
    body.extend_from_slice(&[1, 1, 3]);
    for (index, source) in [blobs.base, blobs.ours, blobs.theirs].into_iter().enumerate() {
        let mut value = oid(source);
        if stale && index == 0 {
            value[0] ^= 1;
        }
        body.extend_from_slice(&value);
    }
    body.extend_from_slice(&0_u32.to_be_bytes());
    body.extend_from_slice(&Sha256::digest([]));
    let mut framed = u32::try_from(body.len()).expect("response size").to_be_bytes().to_vec();
    framed.extend_from_slice(&body);
    framed
}

fn script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let path = directory.join(name);
    script_fixture::write_executable(&path, &format!("#!/bin/sh\n{body}\n"))
}

#[test]
fn protocol_round_trip_validates_length_oid_and_hash() {
    let sources = blobs();
    let output = helper_response(&request(&sources));
    assert!(output.status.success());
    let response = output.stdout;
    assert!(response.len() > FRAME_BYTES);
    let length = u32::from_be_bytes(response[..FRAME_BYTES].try_into().expect("length")) as usize;
    assert_eq!(length, response.len() - FRAME_BYTES);
    assert_eq!(&response[4..8], b"GVSP");
    assert_eq!(response[8], 1);
    let mut cursor = 11;
    for source in [sources.base, sources.ours, sources.theirs] {
        assert_eq!(&response[cursor..cursor + OID_BYTES], &oid(source));
        cursor += OID_BYTES;
    }
    let output_size =
        u32::from_be_bytes(response[cursor..cursor + 4].try_into().expect("output size")) as usize;
    cursor += 4;
    let expected_hash = &response[cursor..cursor + 32];
    cursor += 32;
    assert_eq!(response.len() - cursor, output_size);
    assert_eq!(&Sha256::digest(&response[cursor..])[..], expected_hash);
}

#[test]
fn identical_inputs_repeat_the_same_outcome_hash() {
    let sources = StructuralBlobs { path: PATH, base: BASE, ours: BASE, theirs: BASE };
    let outcomes: Vec<_> = (0..REPEATED_RUNS)
        .map(|_| {
            resolve_structurally_with_program_for_tests(&sources, Path::new(HELPER), NORMAL_TIMEOUT)
        })
        .collect();
    assert!(outcomes.len() >= MIN_REPEATED_RUNS);
    assert_eq!(outcomes.len(), REPEATED_RUNS);
    let Ok(StructuralResolution::Resolved(first)) = &outcomes[0] else {
        panic!("identical sources should resolve: {:?}", outcomes[0]);
    };
    for outcome in outcomes.iter().skip(1) {
        let Ok(StructuralResolution::Resolved(next)) = outcome else {
            panic!("repeat declined: {outcome:?}");
        };
        assert_eq!(Sha256::digest(first), Sha256::digest(next));
    }
}

#[test]
fn unsupported_and_oversized_input_decline() {
    let unsupported =
        StructuralBlobs { path: "../outside.json", base: BASE, ours: OURS, theirs: THEIRS };
    assert_eq!(
        resolve_structurally_with_program_for_tests(
            &unsupported,
            Path::new(HELPER),
            NORMAL_TIMEOUT
        )
        .unwrap(),
        StructuralResolution::Declined(StructuralAttemptDecline::Unsupported)
    );
    let huge = vec![b'a'; MAX_BLOB_BYTES + 1];
    let oversized = StructuralBlobs { path: PATH, base: &huge, ours: OURS, theirs: THEIRS };
    assert_eq!(
        resolve_structurally_with_program_for_tests(&oversized, Path::new(HELPER), NORMAL_TIMEOUT)
            .unwrap(),
        StructuralResolution::Declined(StructuralAttemptDecline::Budget)
    );
}

#[test]
fn timeout_crash_malformed_oversized_and_stale_response_decline() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let sources = blobs();
    let blocked_input = directory.path().join("blocked-input");
    let fifo_path = std::ffi::CString::new(blocked_input.as_os_str().as_encoded_bytes()).unwrap();
    const FIFO_PERMISSIONS: libc::mode_t = 0o600;
    assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), FIFO_PERMISSIONS) }, 0);
    let blocked = script(
        directory.path(),
        "blocked",
        &format!("exec /bin/cat < '{}'", blocked_input.display()),
    );
    let crashed = script(directory.path(), "crashed", "exit 23");
    let malformed =
        script(directory.path(), "malformed", "/bin/cat > /dev/null || exit 1\nprintf malformed");
    let response_path = directory.path().join("stale.response");
    fs::write(&response_path, framed_response(&sources, true)).expect("stale response");
    let stale = script(
        directory.path(),
        "stale",
        &format!("/bin/cat > /dev/null || exit 1\nexec /bin/cat '{}'", response_path.display()),
    );
    let oversized_path = directory.path().join("oversized.response");
    fs::write(&oversized_path, vec![b'X'; OVERSIZED_RESPONSE_BYTES]).expect("oversized response");
    let oversized = script(
        directory.path(),
        "oversized",
        &format!("/bin/cat > /dev/null || exit 1\nexec /bin/cat '{}'", oversized_path.display()),
    );
    let cases = [
        (blocked, SHORT_TIMEOUT, StructuralAttemptDecline::Timeout),
        (crashed, NORMAL_TIMEOUT, StructuralAttemptDecline::HelperFailed),
        (malformed, NORMAL_TIMEOUT, StructuralAttemptDecline::HelperFailed),
        (oversized, NORMAL_TIMEOUT, StructuralAttemptDecline::Budget),
        (stale, NORMAL_TIMEOUT, StructuralAttemptDecline::Stale),
    ];
    let available = cases.iter().filter(|(program, _, _)| program.is_file()).count();
    assert!(available >= REQUIRED_DECLINE_CASES);
    assert_eq!(available, cases.len());
    for (program, timeout, expected) in cases {
        assert_eq!(
            resolve_structurally_with_program_for_tests(&sources, &program, timeout).unwrap(),
            StructuralResolution::Declined(expected),
            "{}",
            program.display()
        );
    }
}

#[test]
fn helper_cleanup_reports_worker_join_failure() {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn helper fixture");
    let writer = std::thread::spawn(|| panic!("writer fixture failed"));
    let reader = std::thread::spawn(|| {});

    assert!(matches!(
        cleanup_helper(&mut child, writer, reader),
        Err(Error::StructuralHelperCleanup { operation: "join writer", .. })
    ));
    assert!(child.try_wait().expect("inspect helper").is_some());
}

#[test]
fn malformed_and_stale_requests_are_rejected_before_parsing() {
    let mut malformed = request(&blobs());
    malformed[FRAME_BYTES] ^= 1;
    assert!(!helper_response(&malformed).status.success());
    let mut stale = request(&blobs());
    let oid_offset = FRAME_BYTES + 4 + 1 + 4 * 4;
    stale[oid_offset] ^= 1;
    let response = helper_response(&stale);
    assert!(response.status.success());
    assert_eq!(response.stdout[10], 9);
}
