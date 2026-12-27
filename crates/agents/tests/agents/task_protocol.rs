use std::ffi::OsString;
use std::io::{self, Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agents::microvm::task_protocol::{
    GuestTaskProtocol, MAX_OUTPUT_BYTES, MIN_GUEST_OUTPUT_UPDATES, encode_inbox_doorbell,
    encode_request, explain_runtime_setup_failure, supported_executable, supported_preview_command,
};
use agents::{
    GuestTask, MAX_WORKER_OUTPUT_UPDATES, MIN_WORKER_OUTPUT_UPDATES, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile,
};
use shared_errors::microvm::GuestTaskProtocolViolation;
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage};
use shared_types::microvm::SessionEvent;
use shared_types::preview::PreviewCommand;
use shared_types::remote_workers::MAX_WORKER_OUTPUT_CHUNK_BYTES;

const DECLARED_COMMANDS: &str = include_str!("../../../../nix/guest-commands.json");
const DECLARED_COMMAND_COUNT: usize = 23;

const DOORBELL_REVISION: u64 = 17;
const TEST_RUNTIME: Duration = Duration::from_millis(2345);
const TEST_WINDOW: Duration = Duration::from_secs(2);
const TEST_OUTPUT_UPDATES: usize = MIN_GUEST_OUTPUT_UPDATES;
const TEST_ARGUMENTS: [&str; 2] = ["-c", "$(touch /tmp/should-not-run); 'literal'"];
const TEST_ENVIRONMENT: [(&str, &str); 2] = [("LANG", "C"), ("TASK_FLAG", "a=b")];
const REQUEST_PREFIX_BYTES: usize = 4;
const REQUEST_HEADER_BYTES: usize = 20;

const TIMEOUT_FRAME: [u8; 1] = [5];
const COMPLETE_EXIT_FRAME: [u8; 10] = [0, 0, 0, 6, 3, 0, 0, 0, 0, 0];
const PARTIAL_OUTPUT_FRAME: [u8; 5] = [0, 0, 0, 2, 1];

struct DelayedRead {
    bytes: Cursor<Vec<u8>>,
    delay: Duration,
}

impl Read for DelayedRead {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        std::thread::sleep(self.delay);
        self.bytes.read(bytes)
    }
}

fn task(program: &str, runtime: Duration, updates: usize) -> GuestTask {
    let profile = WorkerProcessProfile::new(
        PathBuf::from(program),
        TEST_ARGUMENTS.iter().map(|argument| OsString::from(*argument)).collect(),
        TEST_ENVIRONMENT
            .iter()
            .map(|(name, value)| (OsString::from(*name), OsString::from(*value)))
            .collect(),
    )
    .expect("profile");
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: runtime,
            termination_grace: TEST_WINDOW,
            drain_deadline: TEST_WINDOW,
            output_updates: updates,
        },
    })
    .expect("task")
}

fn field(bytes: &[u8], cursor: &mut usize) -> Vec<u8> {
    let length = u16::from_be_bytes(bytes[*cursor..*cursor + 2].try_into().expect("field length"));
    *cursor += 2;
    let end = *cursor + usize::from(length);
    let value = bytes[*cursor..end].to_vec();
    *cursor = end;
    value
}

#[test]
fn guest_task_start_matches_c_service_golden_bytes() {
    let profile = WorkerProcessProfile::new(PathBuf::from("/bin/true"), Vec::new(), Vec::new())
        .expect("profile");
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: Duration::from_millis(2000),
            termination_grace: TEST_WINDOW,
            drain_deadline: TEST_WINDOW,
            output_updates: TEST_OUTPUT_UPDATES,
        },
    })
    .expect("task");
    let bytes = include_bytes!("../fixtures/guest_task_start.bin");
    assert_eq!(encode_request(&task).expect("request"), bytes);
}

#[test]
fn declared_guest_commands_accept_and_other_programs_refuse() {
    let declared: Vec<serde_json::Value> =
        serde_json::from_str(DECLARED_COMMANDS).expect("commands");
    assert_eq!(declared.len(), DECLARED_COMMAND_COUNT);
    assert!(declared.iter().any(|entry| entry["path"] == "/bin/true"));
    let accepted = declared
        .iter()
        .map(|entry| {
            let path = entry["path"].as_str().expect("path");
            encode_request(&task(path, TEST_RUNTIME, TEST_OUTPUT_UPDATES))
        })
        .collect::<Vec<_>>();
    assert!(!accepted.is_empty());
    assert!(accepted.iter().all(Result::is_ok));
    let refused = ["/usr/bin/git", "/tmp/host-program"]
        .iter()
        .map(|path| encode_request(&task(path, TEST_RUNTIME, TEST_OUTPUT_UPDATES)))
        .collect::<Vec<_>>();
    assert!(!refused.is_empty());
    assert!(refused.iter().all(|result| matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::UnsupportedGuestCommand,
        })
    )));
    let aliases = ["git", "/bin//git", "/bin/git/", "/bin/./git"];
    assert!(aliases.iter().all(|path| matches!(
        supported_executable(std::path::Path::new(path)),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::UnsupportedGuestCommand,
        })
    )));
    let install = PreviewCommand {
        executable: "unlisted-install".to_owned(),
        args: vec!["install".to_owned()],
    };
    assert!(matches!(
        supported_preview_command(&install),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::UnsupportedGuestCommand,
        })
    ));
    let known = PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] };
    assert_eq!(supported_preview_command(&known).expect("npm"), "/bin/npm");
}

#[test]
fn inbox_doorbell_guest_command_is_allowlisted_and_has_no_message_body() {
    let declared: Vec<serde_json::Value> =
        serde_json::from_str(DECLARED_COMMANDS).expect("commands");
    assert_eq!(declared.len(), DECLARED_COMMAND_COUNT);
    let doorbells: Vec<_> = declared
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.get("doorbell_prefix").is_some())
        .collect();
    assert_eq!(doorbells.len(), 1);
    let (index, command) = doorbells[0];
    let path = command["path"].as_str().expect("doorbell path");
    let prefix = command["doorbell_prefix"].as_str().expect("doorbell prefix");
    assert_eq!(
        supported_executable(PathBuf::from(path).as_path()).expect("allowlisted"),
        (index + 1) as u8
    );
    let request = encode_inbox_doorbell(DOORBELL_REVISION).expect("doorbell request");
    let body = &request[REQUEST_PREFIX_BYTES..];
    assert_eq!(usize::from(body[4]), index + 1);
    assert_eq!(body[5], 1);
    assert_eq!(body[6], 0);
    assert_eq!(&body[7..11], &[0; 4]);
    let mut cursor = REQUEST_HEADER_BYTES;
    assert_eq!(field(body, &mut cursor), format!("{prefix}{DOORBELL_REVISION}").as_bytes());
    assert_eq!(cursor, body.len());
}

#[test]
fn timeout_terminal_decodes_as_typed_timeout() {
    let mut protocol = GuestTaskProtocol::new();
    assert!(agents::microvm::task_protocol::is_timeout_frame(&TIMEOUT_FRAME));
    assert!(!agents::microvm::task_protocol::is_timeout_frame(&[3, 0, 0, 0, 0, 0]));
    assert!(matches!(
        protocol.decode_event(&TIMEOUT_FRAME),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        })
    ));
}

#[test]
fn terminal_eof_after_deadline_maps_to_timeout() {
    let mut before = GuestTaskProtocol::new();
    let mut early_eof = std::io::Cursor::new(Vec::<u8>::new());
    assert!(matches!(
        before.next(&mut early_eof, Instant::now() + TEST_WINDOW),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestStreamClosed,
        })
    ));
    let mut near = GuestTaskProtocol::new();
    let mut near_eof = Cursor::new(Vec::<u8>::new());
    assert!(matches!(
        near.next(
            &mut near_eof,
            Instant::now() + agents::microvm::task_protocol::TERMINAL_FRAME_DRAIN,
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestStreamClosed,
        })
    ));
    let mut after = GuestTaskProtocol::new();
    let mut late_eof = std::io::Cursor::new(Vec::<u8>::new());
    assert!(matches!(
        after.next(&mut late_eof, Instant::now() - TEST_WINDOW),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        })
    ));
    let mut partial = GuestTaskProtocol::new();
    let mut partial_frame = std::io::Cursor::new(PARTIAL_OUTPUT_FRAME);
    assert!(matches!(
        partial.next(&mut partial_frame, Instant::now() - TEST_WINDOW),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        })
    ));
}

#[test]
fn completed_read_after_deadline_is_runtime_timeout() {
    let mut protocol = GuestTaskProtocol::new();
    let mut stream =
        DelayedRead { bytes: Cursor::new(COMPLETE_EXIT_FRAME.to_vec()), delay: TEST_WINDOW };
    assert!(matches!(
        protocol.next(
            &mut stream,
            Instant::now() + agents::microvm::task_protocol::TERMINAL_FRAME_DRAIN,
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        })
    ));
}

const GUEST_TASK_SERVICE: &str = include_str!("../../../../nix/guest-task-service.c");
const GUEST_STDOUT_KIND: u8 = 1;
const GUEST_STDERR_KIND: u8 = 2;
const GUEST_TRUNCATED_KIND: u8 = 4;
const GUEST_EXIT_FRAME: [u8; 6] = [3, 0, 0, 0, 0, 0];
const SMALL_FRAME_BYTES: usize = 1;
const OVERFLOW_BYTES: u64 = 1;

#[test]
fn guest_cleanup_marker_names_failure_after_valid_exit() -> Result<(), Box<dyn std::error::Error>> {
    let marker = u8::try_from(guest_define("TASK_CLEANUP_FAILURE_MARKER"))?;
    let mut bytes = length_prefixed(&[GUEST_EXIT_FRAME.to_vec()]);
    bytes.push(marker);
    let mut stream = Cursor::new(bytes);
    let deadline = Instant::now() + TEST_WINDOW;
    let mut protocol = GuestTaskProtocol::new();
    assert!(matches!(protocol.next(&mut stream, deadline)?, (SessionEvent::Exited { .. }, false)));
    assert!(matches!(
        agents::microvm::task_protocol::await_close(&mut stream, deadline),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(
                GuestTaskProtocolViolation::CleanupFailed { marker: observed }
            ),
        }) if observed == marker
    ));
    Ok(())
}

fn guest_define(name: &str) -> usize {
    let prefix = format!("#define {name} ");
    let matches: Vec<&str> =
        GUEST_TASK_SERVICE.lines().filter_map(|line| line.strip_prefix(prefix.as_str())).collect();
    assert_eq!(matches.len(), 1, "#define {name} must appear exactly once");
    matches[0].trim().parse().expect("numeric guest define")
}

fn guest_frame_limit() -> usize {
    MAX_WORKER_OUTPUT_UPDATES - (MIN_WORKER_OUTPUT_UPDATES - 1)
}

fn output_frame(kind: u8, length: usize) -> Vec<u8> {
    let mut frame = vec![kind];
    frame.resize(length + 1, b'x');
    frame
}

fn coalesced_worst_case_frames() -> Vec<Vec<u8>> {
    let chunks = MAX_OUTPUT_BYTES / MAX_WORKER_OUTPUT_CHUNK_BYTES;
    let streams = guest_define("OUTPUT_STREAM_COUNT");
    let small = guest_frame_limit() - (chunks - 1) - streams;
    let tail = MAX_WORKER_OUTPUT_CHUNK_BYTES - small * SMALL_FRAME_BYTES - SMALL_FRAME_BYTES;
    let mut frames = Vec::new();
    frames.extend((0..small).map(|_| output_frame(GUEST_STDOUT_KIND, SMALL_FRAME_BYTES)));
    frames.extend(
        (1..chunks).map(|_| output_frame(GUEST_STDOUT_KIND, MAX_WORKER_OUTPUT_CHUNK_BYTES)),
    );
    frames.push(output_frame(GUEST_STDOUT_KIND, tail));
    frames.push(output_frame(GUEST_STDERR_KIND, SMALL_FRAME_BYTES));
    frames
}

fn length_prefixed(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        bytes.extend_from_slice(&u32::try_from(frame.len()).expect("frame length").to_be_bytes());
        bytes.extend_from_slice(frame);
    }
    bytes
}

#[test]
fn guest_and_host_output_bounds_agree() {
    assert_eq!(guest_define("MAX_OUTPUT_BYTES"), MAX_OUTPUT_BYTES);
    assert_eq!(guest_define("OUTPUT_CHUNK_BYTES"), MAX_WORKER_OUTPUT_CHUNK_BYTES);
    assert_eq!(guest_define("MAX_OUTPUT_UPDATES"), MAX_WORKER_OUTPUT_UPDATES);
    assert_eq!(guest_define("RESERVED_OUTPUT_UPDATES"), MIN_WORKER_OUTPUT_UPDATES - 1);
    assert_eq!(guest_define("MIN_OUTPUT_UPDATES"), MIN_GUEST_OUTPUT_UPDATES);
    assert_eq!(
        MIN_GUEST_OUTPUT_UPDATES,
        MAX_OUTPUT_BYTES.div_ceil(MAX_WORKER_OUTPUT_CHUNK_BYTES)
            + guest_define("OUTPUT_STREAM_COUNT")
            + guest_define("RESERVED_OUTPUT_UPDATES")
    );
    assert_eq!(guest_define("STDOUT_FRAME_KIND"), usize::from(GUEST_STDOUT_KIND));
    assert_eq!(guest_define("STDERR_FRAME_KIND"), usize::from(GUEST_STDERR_KIND));
    let full_chunks = MAX_OUTPUT_BYTES.div_ceil(MAX_WORKER_OUTPUT_CHUNK_BYTES);
    assert!(guest_frame_limit() >= full_chunks + guest_define("OUTPUT_STREAM_COUNT"));
}

#[test]
fn output_over_the_byte_cap_is_truncated_and_refused() {
    let frames = coalesced_worst_case_frames();
    let mut truncated =
        GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES).expect("output updates");
    for frame in &frames {
        assert!(truncated.decode_event(frame).is_ok());
    }
    let mut truncation = vec![GUEST_TRUNCATED_KIND];
    truncation.extend_from_slice(&OVERFLOW_BYTES.to_be_bytes());
    assert!(matches!(
        truncated.decode_event(&truncation),
        Ok((SessionEvent::OutputTruncated { dropped_bytes: OVERFLOW_BYTES, .. }, false))
    ));
    let mut over_bytes =
        GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES).expect("output updates");
    let chunks = MAX_OUTPUT_BYTES / MAX_WORKER_OUTPUT_CHUNK_BYTES;
    for _ in 0..chunks {
        assert!(
            over_bytes
                .decode_event(&output_frame(GUEST_STDOUT_KIND, MAX_WORKER_OUTPUT_CHUNK_BYTES))
                .is_ok()
        );
    }
    assert!(matches!(
        over_bytes.decode_event(&output_frame(GUEST_STDERR_KIND, SMALL_FRAME_BYTES)),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::OutputBytes {
                kind: GUEST_STDERR_KIND,
                limit: MAX_OUTPUT_BYTES
            }),
        })
    ));
    let mut over_frames =
        GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES).expect("output updates");
    for _ in 0..guest_frame_limit() {
        assert!(
            over_frames.decode_event(&output_frame(GUEST_STDOUT_KIND, SMALL_FRAME_BYTES)).is_ok()
        );
    }
    assert!(matches!(
        over_frames.decode_event(&output_frame(GUEST_STDOUT_KIND, SMALL_FRAME_BYTES)),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::OutputFrames {
                kind: GUEST_STDOUT_KIND,
                ..
            }),
        })
    ));
}

#[test]
fn a_failed_guest_setup_names_the_step_and_the_mount() {
    let refused = || Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable };
    let console = b"gitvane-runtime: optional-layers\r\nmount: mounting /a on /b failed: Not a directory\r\ngitvane-runtime: failed at optional-layers (exit 255)\r\ngitvane-service: task runtime mount failed\r\n";

    assert_eq!(
        explain_runtime_setup_failure(refused(), Some(console)).to_string(),
        "the agent machine could not set up its runtime: step optional-layers ended with status 255, mount: mounting /a on /b failed: Not a directory"
    );
    for unrelated in [None, Some(&b"gitvane-runtime: ready\n"[..])] {
        assert!(matches!(
            explain_runtime_setup_failure(refused(), unrelated),
            Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable }
        ));
    }
}
