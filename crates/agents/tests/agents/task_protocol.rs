use std::ffi::OsString;
use std::io::{self, Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agents::microvm::task_protocol::{
    GuestTaskProtocol, encode_inbox_doorbell, encode_request, supported_executable,
};
use agents::{
    GuestTask, MAX_WORKER_PROFILE_ENVIRONMENT, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::microvm::{GuestExit, SessionEvent};

const DECLARED_COMMANDS: &str = include_str!("../../../../nix/guest-commands.json");
const DECLARED_COMMAND_COUNT: usize = 9;
const DOORBELL_REVISION: u64 = 17;
const TEST_RUNTIME: Duration = Duration::from_millis(2345);
const TEST_WINDOW: Duration = Duration::from_secs(2);
const TEST_OUTPUT_UPDATES: usize = 3;
const TEST_ARGUMENTS: [&str; 2] = ["-c", "$(touch /tmp/should-not-run); 'literal'"];
const TEST_ENVIRONMENT: [(&str, &str); 2] = [("LANG", "C"), ("TASK_FLAG", "a=b")];
const REQUEST_PREFIX_BYTES: usize = 4;
const REQUEST_HEADER_BYTES: usize = 17;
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
fn declared_guest_commands_accept_and_other_programs_refuse() {
    let declared: Vec<serde_json::Value> =
        serde_json::from_str(DECLARED_COMMANDS).expect("commands");
    assert_eq!(declared.len(), DECLARED_COMMAND_COUNT);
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
fn environment_beyond_profile_bound_refuses_before_guest_request() {
    let environment = (0..=MAX_WORKER_PROFILE_ENVIRONMENT)
        .map(|index| (OsString::from(format!("TASK_{index}")), OsString::from("value")))
        .collect::<Vec<_>>();
    assert_eq!(environment.len(), MAX_WORKER_PROFILE_ENVIRONMENT + 1);
    let profile = WorkerProcessProfile::new(PathBuf::from("/bin/cat"), Vec::new(), environment);
    assert!(profile.is_err());
}

#[test]
fn guest_request_preserves_argument_vector_environment_and_limits() {
    let request =
        encode_request(&task("/bin/cat", TEST_RUNTIME, TEST_OUTPUT_UPDATES)).expect("request");
    let declared: Vec<serde_json::Value> =
        serde_json::from_str(DECLARED_COMMANDS).expect("commands");
    let index = declared.iter().position(|entry| entry["path"] == "/bin/cat").expect("cat command");
    let length = u32::from_be_bytes(request[..REQUEST_PREFIX_BYTES].try_into().expect("length"));
    let body = &request[REQUEST_PREFIX_BYTES..];
    assert_eq!(usize::try_from(length).expect("length fits"), body.len());
    assert_eq!(&body[..4], b"GVT1");
    assert_eq!(usize::from(body[4]), index + 1);
    assert_eq!(usize::from(body[5]), TEST_ARGUMENTS.len());
    assert_eq!(usize::from(body[6]), TEST_ENVIRONMENT.len());
    assert_eq!(&body[7..11], &[0; 4]);
    assert_eq!(
        u128::from(u32::from_be_bytes(body[11..15].try_into().expect("runtime"))),
        TEST_RUNTIME.as_millis()
    );
    assert_eq!(
        usize::from(u16::from_be_bytes(body[15..17].try_into().expect("updates"))),
        TEST_OUTPUT_UPDATES
    );
    let mut cursor = REQUEST_HEADER_BYTES;
    let arguments = (0..TEST_ARGUMENTS.len()).map(|_| field(body, &mut cursor)).collect::<Vec<_>>();
    assert_eq!(
        arguments,
        TEST_ARGUMENTS.iter().map(|value| value.as_bytes().to_vec()).collect::<Vec<_>>()
    );
    let environment =
        (0..TEST_ENVIRONMENT.len()).map(|_| field(body, &mut cursor)).collect::<Vec<_>>();
    assert_eq!(environment, vec![b"LANG=C".to_vec(), b"TASK_FLAG=a=b".to_vec()]);
    assert_eq!(cursor, body.len());
}

#[test]
fn preflight_rejects_submillisecond_runtime_and_invalid_output_bound() {
    let rejected = [
        encode_request(&task("/bin/cat", Duration::from_micros(1), TEST_OUTPUT_UPDATES)),
        GuestTaskProtocol::with_output_updates(0).map(|_| Vec::new()),
    ];
    assert!(!rejected.is_empty());
    assert!(rejected.iter().all(|result| matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    )));
}

#[test]
fn completion_decoder_enforces_output_updates_and_keeps_terminal() {
    let mut protocol = GuestTaskProtocol::with_output_updates(TEST_OUTPUT_UPDATES).expect("limit");
    assert!(matches!(protocol.decode_event(&[1, b'a']), Ok((SessionEvent::Stdout { .. }, false))));
    assert!(matches!(
        protocol.decode_event(&[2, b'b']),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    let mut terminal = GuestTaskProtocol::with_output_updates(TEST_OUTPUT_UPDATES).expect("limit");
    assert!(matches!(terminal.decode_event(&[1, b'a']), Ok((SessionEvent::Stdout { .. }, false))));
    let mut truncated = vec![4];
    truncated.extend_from_slice(&1_u64.to_be_bytes());
    assert!(matches!(
        terminal.decode_event(&truncated),
        Ok((SessionEvent::OutputTruncated { dropped_bytes: 1, .. }, false))
    ));
    assert!(matches!(
        terminal.decode_event(&[3, 0, 0, 0, 12, 0]),
        Ok((SessionEvent::Exited { outcome: GuestExit::Code { code: 12 }, .. }, false))
    ));
}

#[test]
fn timeout_terminal_decodes_as_typed_timeout() {
    let mut protocol = GuestTaskProtocol::new();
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
            reason: MicroVmRefusal::InvalidGuestProtocol,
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
            reason: MicroVmRefusal::GuestTaskTimedOut,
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
