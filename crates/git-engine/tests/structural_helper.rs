#![cfg(unix)]

use crate::common::script_fixture;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use git_engine::structural_helper::{
    StructuralAttemptDecline, StructuralBlobs, StructuralResolution, configure_helper_executable,
    resolve_structurally,
};
use git2::{ObjectType, Oid};
use sha2::{Digest, Sha256};

const HELPER: &str = env!("CARGO_BIN_EXE_gitvane-structural-helper");
const PATH: &str = "src/value.json";
const BASE: &[u8] = b"{\"a\":1}\n";
const OURS: &[u8] = b"{\"a\":1,\"b\":2}\n";
const THEIRS: &[u8] = b"{\"a\":1,\"c\":3}\n";
const FRAME_BYTES: usize = 4;
const OID_BYTES: usize = 20;
const MAX_BLOB_BYTES: usize = 1024 * 1024;
const OVERSIZED_RESPONSE_BYTES: usize = 4 * 1024 * 1024 + 5;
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
fn unsupported_and_oversized_input_decline() {
    if !isolated_case("unsupported_and_oversized_input_decline") {
        return;
    }
    configure_helper_executable(PathBuf::from(HELPER)).unwrap();
    let unsupported =
        StructuralBlobs { path: "../outside.json", base: BASE, ours: OURS, theirs: THEIRS };
    assert_eq!(
        resolve_structurally(&unsupported).unwrap(),
        StructuralResolution::Declined(StructuralAttemptDecline::Unsupported)
    );
    let huge = vec![b'a'; MAX_BLOB_BYTES + 1];
    let oversized = StructuralBlobs { path: PATH, base: &huge, ours: OURS, theirs: THEIRS };
    assert_eq!(
        resolve_structurally(&oversized).unwrap(),
        StructuralResolution::Declined(StructuralAttemptDecline::Budget)
    );
}

#[test]
fn timeout_crash_malformed_oversized_and_stale_response_decline() {
    const PROGRAM_ENV: &str = "GITVANE_STRUCTURAL_HELPER_PROGRAM";
    const EXPECTED_ENV: &str = "GITVANE_STRUCTURAL_HELPER_EXPECTED";
    if let Some(program) = std::env::var_os(PROGRAM_ENV) {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("gitvane");
        fs::write(&executable, b"executable location").unwrap();
        let helper = directory.path().join("gitvane-structural-helper");
        fs::copy(&program, &helper).unwrap();
        fs::copy(
            script_fixture::body_path(Path::new(&program)),
            script_fixture::body_path(&helper),
        )
        .unwrap();
        configure_helper_executable(executable).unwrap();
        let actual = resolve_structurally(&blobs()).unwrap();
        assert_eq!(format!("{actual:?}"), std::env::var(EXPECTED_ENV).unwrap());
        return;
    }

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
        (blocked, StructuralAttemptDecline::Timeout),
        (crashed, StructuralAttemptDecline::HelperFailed),
        (malformed, StructuralAttemptDecline::HelperFailed),
        (oversized, StructuralAttemptDecline::Budget),
        (stale, StructuralAttemptDecline::Stale),
    ];
    let available = cases.iter().filter(|(program, _)| program.is_file()).count();
    assert!(available >= REQUIRED_DECLINE_CASES);
    assert_eq!(available, cases.len());
    for (program, expected) in cases {
        let name =
            "structural_helper::timeout_crash_malformed_oversized_and_stale_response_decline";
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1"])
            .env(PROGRAM_ENV, program)
            .env(EXPECTED_ENV, format!("{:?}", StructuralResolution::Declined(expected)))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("test {name} ... ok")));
    }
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

const ISOLATED_CASE_ENV: &str = "GITVANE_STRUCTURAL_HELPER_CASE";

fn isolated_case(name: &str) -> bool {
    if std::env::var(ISOLATED_CASE_ENV).as_deref() == Ok(name) {
        return true;
    }
    let full_name = format!("structural_helper::{name}");
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &full_name, "--test-threads=1"])
        .env(ISOLATED_CASE_ENV, name)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("test {full_name} ... ok")));
    false
}
