use std::ffi::OsString;
use std::io::{self, Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agents::conflict_delivery::guest_stdin_bytes;
use agents::microvm::task_protocol::{
    DEFAULT_PROCESS_CAP, GuestTaskProtocol, MAX_OUTPUT_BYTES, MAX_PROCESS_CAP,
    MIN_GUEST_OUTPUT_UPDATES, encode_cli_request, encode_inbox_doorbell, encode_request,
    supported_executable, supported_preview_command,
};
use agents::{
    GuestCommandSpec, GuestStdinMode, GuestTask, MAX_WORKER_OUTPUT_UPDATES,
    MAX_WORKER_PROFILE_ARGUMENTS, MAX_WORKER_PROFILE_ENVIRONMENT, MIN_WORKER_OUTPUT_UPDATES,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
};
use shared_errors::microvm::{GuestTaskProtocolViolation, GuestTaskReadField};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::agent_tooling::{CliSessionId, MAX_CLI_SESSION_ID_BYTES};
use shared_types::microvm::{GuestExit, SessionEvent};
use shared_types::preview::PreviewCommand;
use shared_types::remote_workers::MAX_WORKER_OUTPUT_CHUNK_BYTES;

const DECLARED_COMMANDS: &str = include_str!("../../../../nix/guest-commands.json");
// see NGG-1793
const DECLARED_COMMAND_COUNT: usize = 22;
const UNAVAILABLE_REPLY: &[u8] = b"\0\0\0\x04UNA1";
const OVERLAY_FAILED_REPLY: &[u8] = b"\0\0\0\x04MNT1";
const DISPATCH_FAILED_REPLY: &[u8] = b"\0\0\0\x04LCH1";
const TASK_BUSY_REPLY: &[u8] = b"\0\0\0\x04BUS1";
const AGENT_OVERLAY_FLAG: u8 = 3;
const AGENT_GIT_FLAG: u8 = 4;

#[test]
fn unavailable_guest_layer_has_typed_refusal() {
    let mut reply = Cursor::new(UNAVAILABLE_REPLY);
    let error = GuestTaskProtocol::new().acknowledge(&mut reply).expect_err("unavailable layer");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        }
    ));
}

#[test]
fn failed_environment_mount_has_typed_refusal() {
    let mut reply = Cursor::new(OVERLAY_FAILED_REPLY);
    let error = GuestTaskProtocol::new().acknowledge(&mut reply).expect_err("overlay mount");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable }
    ));
}

#[test]
fn guest_dispatch_failure_has_typed_refusal() {
    let mut reply = Cursor::new(DISPATCH_FAILED_REPLY);
    let error = GuestTaskProtocol::new().acknowledge(&mut reply).expect_err("dispatch failure");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::GuestTaskLaunchFailed,
        }
    ));
    let mut reply = Cursor::new(DISPATCH_FAILED_REPLY);
    let error = GuestTaskProtocol::new()
        .acknowledge_until(&mut reply, Instant::now() + TEST_WINDOW)
        .expect_err("dispatch failure with deadline");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::GuestTaskLaunchFailed,
        }
    ));
}

#[test]
fn running_guest_task_has_typed_busy_refusal() {
    let mut reply = Cursor::new(TASK_BUSY_REPLY);
    let error = GuestTaskProtocol::new().acknowledge(&mut reply).expect_err("busy task");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::GuestTaskBusy,
        }
    ));
    let mut reply = Cursor::new(TASK_BUSY_REPLY);
    let error = GuestTaskProtocol::new()
        .acknowledge_until(&mut reply, Instant::now() + TEST_WINDOW)
        .expect_err("busy task with deadline");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::GuestTaskBusy,
        }
    ));
}

#[test]
fn agent_environment_request_requires_overlay_mode() {
    let command = cli_command();
    let cli = encode_cli_request(&command, TEST_RUNTIME, TEST_OUTPUT_UPDATES, true)
        .expect("overlay CLI request");
    assert_eq!(cli[REQUEST_PREFIX_BYTES + PREVIEW_FLAG_OFFSET], AGENT_OVERLAY_FLAG);
    let agent = encode_request(
        &task("/bin/true", TEST_RUNTIME, TEST_OUTPUT_UPDATES).for_environment_agent(),
    )
    .expect("overlay agent request");
    assert_eq!(agent[REQUEST_PREFIX_BYTES + PREVIEW_FLAG_OFFSET], AGENT_OVERLAY_FLAG);
    let cli_without_setup = encode_cli_request(&command, TEST_RUNTIME, TEST_OUTPUT_UPDATES, false)
        .expect("git-enabled CLI request");
    assert_eq!(cli_without_setup[REQUEST_PREFIX_BYTES + PREVIEW_FLAG_OFFSET], AGENT_GIT_FLAG);
    let builder =
        encode_request(&task("/bin/true", TEST_RUNTIME, TEST_OUTPUT_UPDATES).for_agent_git())
            .expect("git-enabled builder request");
    assert_eq!(builder[REQUEST_PREFIX_BYTES + PREVIEW_FLAG_OFFSET], AGENT_GIT_FLAG);
}
const DOORBELL_REVISION: u64 = 17;
const TEST_RUNTIME: Duration = Duration::from_millis(2345);
const TEST_WINDOW: Duration = Duration::from_secs(2);
const TEST_OUTPUT_UPDATES: usize = MIN_GUEST_OUTPUT_UPDATES;
const TEST_ARGUMENTS: [&str; 2] = ["-c", "$(touch /tmp/should-not-run); 'literal'"];
const TEST_ENVIRONMENT: [(&str, &str); 2] = [("LANG", "C"), ("TASK_FLAG", "a=b")];
const REQUEST_PREFIX_BYTES: usize = 4;
const REQUEST_HEADER_BYTES: usize = 20;
const PROCESS_CAP_OFFSET: usize = 17;
const PREVIEW_FLAG_OFFSET: usize = 19;
const CLI_REQUEST_HEADER_BYTES: usize = REQUEST_HEADER_BYTES + 2;
const CLI_SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
const CLI_INPUT: &str = "Review the changes";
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

fn cli_command() -> GuestCommandSpec {
    let input =
        AgentRunInput::new(BoundedText::new(CLI_INPUT.to_owned()).expect("input text"), Vec::new())
            .expect("input");
    GuestCommandSpec {
        program: "/bin/codex",
        arguments: vec!["exec".to_owned(), "-".to_owned()],
        environment: vec![("CODEX_HOME".to_owned(), "/run/gitvane/codex".to_owned())],
        stdin: guest_stdin_bytes(&input).expect("guest stdin"),
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input,
        resume_session: Some(CliSessionId::new(CLI_SESSION.to_owned()).expect("session")),
    }
}

#[test]
fn cli_launch_frame_round_trips_selected_program_arguments_and_resume_session() {
    let command = cli_command();
    let request = encode_cli_request(&command, TEST_RUNTIME, TEST_OUTPUT_UPDATES, false)
        .expect("CLI request");
    let body = &request[REQUEST_PREFIX_BYTES..];
    assert_eq!(
        usize::try_from(u32::from_be_bytes(
            request[..REQUEST_PREFIX_BYTES].try_into().expect("length")
        ))
        .expect("size"),
        body.len()
    );
    assert_eq!(&body[..4], b"GVT2");
    assert_eq!(
        body[4],
        supported_executable(PathBuf::from(command.program).as_path()).expect("program")
    );
    assert_eq!(usize::from(body[5]), command.arguments.len());
    assert_eq!(usize::from(body[6]), command.environment.len());
    assert_eq!(
        u16::from_be_bytes(body[PROCESS_CAP_OFFSET..PREVIEW_FLAG_OFFSET].try_into().expect("cap")),
        DEFAULT_PROCESS_CAP
    );
    assert_eq!(body[PREVIEW_FLAG_OFFSET], AGENT_GIT_FLAG);
    assert_eq!(
        usize::from(u16::from_be_bytes(
            body[REQUEST_HEADER_BYTES..CLI_REQUEST_HEADER_BYTES].try_into().expect("resume length")
        )),
        CLI_SESSION.len()
    );
    let mut cursor = CLI_REQUEST_HEADER_BYTES;
    let arguments =
        (0..command.arguments.len()).map(|_| field(body, &mut cursor)).collect::<Vec<_>>();
    assert_eq!(arguments.len(), 2);
    assert_eq!(
        arguments,
        command.arguments.iter().map(|value| value.as_bytes().to_vec()).collect::<Vec<_>>()
    );
    let environment =
        (0..command.environment.len()).map(|_| field(body, &mut cursor)).collect::<Vec<_>>();
    assert_eq!(environment.len(), 1);
    assert_eq!(environment[0], b"CODEX_HOME=/run/gitvane/codex");
    assert_eq!(&body[cursor..cursor + CLI_SESSION.len()], CLI_SESSION.as_bytes());
    cursor += CLI_SESSION.len();
    assert_eq!(&body[cursor..], command.stdin.as_slice());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body[cursor..]).expect("guest stdin JSON")["instructions"],
        CLI_INPUT
    );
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
fn cli_launch_frame_refuses_oversized_arguments_and_invalid_session_id() {
    let mut command = cli_command();
    command.arguments = vec!["arg".to_owned(); MAX_WORKER_PROFILE_ARGUMENTS + 1];
    assert_eq!(command.arguments.len(), MAX_WORKER_PROFILE_ARGUMENTS + 1);
    assert!(matches!(
        encode_cli_request(&command, TEST_RUNTIME, TEST_OUTPUT_UPDATES, false),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol
        })
    ));
    let long_session = "a".repeat(MAX_CLI_SESSION_ID_BYTES + 1);
    let invalid_sessions = ["bad/session", "", long_session.as_str()];
    assert_eq!(invalid_sessions.len(), 3);
    assert!(
        invalid_sessions.iter().all(|session| CliSessionId::new((*session).to_owned()).is_err())
    );
    let mut command = cli_command();
    command.stdin = vec![0xff];
    assert!(matches!(
        encode_cli_request(&command, TEST_RUNTIME, TEST_OUTPUT_UPDATES, false),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol
        })
    ));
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
    assert_eq!(
        u16::from_be_bytes(body[PROCESS_CAP_OFFSET..PREVIEW_FLAG_OFFSET].try_into().expect("cap")),
        DEFAULT_PROCESS_CAP
    );
    assert_eq!(body[PREVIEW_FLAG_OFFSET], 0);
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
    let bounded = task("/bin/cat", TEST_RUNTIME, TEST_OUTPUT_UPDATES)
        .with_process_cap(MAX_PROCESS_CAP)
        .expect("bounded cap");
    let request = encode_request(&bounded).expect("bounded request");
    let body = &request[REQUEST_PREFIX_BYTES..];
    assert_eq!(
        u16::from_be_bytes(body[PROCESS_CAP_OFFSET..PREVIEW_FLAG_OFFSET].try_into().expect("cap")),
        MAX_PROCESS_CAP
    );
    let preview = bounded.for_preview();
    let preview_request = encode_request(&preview).expect("preview request");
    assert_eq!(preview_request[REQUEST_PREFIX_BYTES + PREVIEW_FLAG_OFFSET], 1);
    assert!(matches!(
        task("/bin/cat", TEST_RUNTIME, TEST_OUTPUT_UPDATES).with_process_cap(0),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    assert!(matches!(
        task("/bin/cat", TEST_RUNTIME, TEST_OUTPUT_UPDATES).with_process_cap(MAX_PROCESS_CAP + 1),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

#[test]
fn preflight_rejects_submillisecond_runtime_and_invalid_output_bound() {
    let rejected = [
        encode_request(&task("/bin/cat", Duration::from_micros(1), TEST_OUTPUT_UPDATES)),
        GuestTaskProtocol::with_output_updates(0).map(|_| Vec::new()),
        GuestTaskProtocol::with_output_updates(MIN_GUEST_OUTPUT_UPDATES - 1).map(|_| Vec::new()),
        encode_request(&task("/bin/cat", TEST_RUNTIME, MIN_GUEST_OUTPUT_UPDATES - 1)),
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
    let remaining = TEST_OUTPUT_UPDATES - (MIN_WORKER_OUTPUT_UPDATES - 1) - 1;
    for _ in 0..remaining {
        assert!(matches!(
            protocol.decode_event(&[1, b'a']),
            Ok((SessionEvent::Stdout { .. }, false))
        ));
    }
    assert!(matches!(
        protocol.decode_event(&[2, b'b']),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::OutputFrames {
                kind: GUEST_STDERR_KIND,
                ..
            }),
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
fn cancel_request_uses_framed_guest_protocol() {
    let mut bytes = Vec::new();
    agents::microvm::task_protocol::write_cancel(&mut bytes).expect("cancel request");
    assert_eq!(bytes.as_slice(), b"\0\0\0\x04CAN1");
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
const UNKNOWN_EVENT_KIND: u8 = u8::MAX;
const INVALID_EXIT_RESIDUE: u8 = 2;
const EXIT_RESIDUE_OFFSET: usize = GUEST_EXIT_FRAME.len() - 1;

#[test]
fn reaped_ready_frame_is_bounded_and_requires_close() {
    use agents::microvm::task_protocol::await_close;
    let deadline = Instant::now() + TEST_WINDOW;
    await_close(&mut Cursor::new(b"RDY1"), deadline).expect("reaped and ready");
    assert!(await_close(&mut Cursor::new(b"RDY"), deadline).is_err());
    assert!(await_close(&mut Cursor::new(b"RDY2"), deadline).is_err());
    assert!(await_close(&mut Cursor::new(b"RDY1RDY1"), deadline).is_err());
    assert!(await_close(&mut Cursor::new(b"RDY1x"), deadline).is_err());
}

#[test]
fn silent_task_ack_exit_and_eof_complete_without_output() -> shared_errors::Result<()> {
    let mut stream = Cursor::new(length_prefixed(&[b"ACK1".to_vec(), GUEST_EXIT_FRAME.to_vec()]));
    let mut protocol = GuestTaskProtocol::new();
    protocol.acknowledge(&mut stream)?;
    let deadline = Instant::now() + TEST_WINDOW;
    assert!(matches!(
        protocol.next(&mut stream, deadline)?,
        (SessionEvent::Exited { sequence: 1, outcome: GuestExit::Code { code: 0 } }, false)
    ));
    agents::microvm::task_protocol::await_close(&mut stream, deadline)?;
    Ok(())
}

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

#[test]
fn unknown_trailing_byte_retains_its_value() {
    let mut stream = Cursor::new([UNKNOWN_EVENT_KIND]);
    assert!(matches!(
        agents::microvm::task_protocol::await_close(&mut stream, Instant::now() + TEST_WINDOW),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::TrailingByte {
                observed: UNKNOWN_EVENT_KIND
            }),
        })
    ));
}

#[test]
fn unknown_task_event_retains_rejected_kind() {
    assert!(matches!(
        GuestTaskProtocol::new().decode_event(&[UNKNOWN_EVENT_KIND]),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::UnknownKind {
                kind: UNKNOWN_EVENT_KIND
            }),
        })
    ));
}

#[test]
fn empty_stdout_frame_names_kind_and_length() {
    assert!(matches!(
        GuestTaskProtocol::new().decode_event(&[GUEST_STDOUT_KIND]),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::EventLength {
                kind: Some(GUEST_STDOUT_KIND),
                observed: 1,
            }),
        })
    ));
}

#[test]
fn invalid_exit_residue_names_rejected_field() {
    let mut frame = GUEST_EXIT_FRAME;
    frame[EXIT_RESIDUE_OFFSET] = INVALID_EXIT_RESIDUE;
    assert!(matches!(
        GuestTaskProtocol::new().decode_event(&frame),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::ExitResidue {
                observed: INVALID_EXIT_RESIDUE
            }),
        })
    ));
}

#[test]
fn zero_task_frame_length_names_rejected_prefix() {
    let mut stream = Cursor::new(0_u32.to_be_bytes());
    assert!(matches!(
        GuestTaskProtocol::new().next(&mut stream, Instant::now() + TEST_WINDOW),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::FrameLength {
                observed: 0,
                ..
            }),
        })
    ));
}

#[test]
fn task_read_failure_names_prefix_and_after_exit_fields() {
    struct FailedRead;
    impl Read for FailedRead {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(libc::ECONNRESET))
        }
    }
    let deadline = Instant::now() + TEST_WINDOW;
    assert!(matches!(
        GuestTaskProtocol::new().next(&mut FailedRead, deadline),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::Read {
                field: GuestTaskReadField::FrameLength,
                os_error: Some(libc::ECONNRESET),
            }),
        })
    ));
    assert!(matches!(
        agents::microvm::task_protocol::await_close(&mut FailedRead, deadline),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::Read {
                field: GuestTaskReadField::AfterExit,
                os_error: Some(libc::ECONNRESET),
            }),
        })
    ));
}

#[test]
fn genuine_invalid_argument_read_after_exit_stays_a_typed_refusal() {
    struct InvalidRead;
    impl Read for InvalidRead {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(libc::EINVAL))
        }
    }
    assert!(matches!(
        agents::microvm::task_protocol::await_close(&mut InvalidRead, Instant::now() + TEST_WINDOW),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::Read {
                field: GuestTaskReadField::AfterExit,
                os_error: Some(libc::EINVAL),
            }),
        })
    ));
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
fn coalesced_output_up_to_the_byte_cap_decodes_without_truncation() {
    let frames = coalesced_worst_case_frames();
    assert_eq!(frames.len(), guest_frame_limit());
    assert!(frames.iter().all(|frame| frame.len() <= MAX_WORKER_OUTPUT_CHUNK_BYTES + 1));
    let mut stream = Cursor::new(length_prefixed(&frames));
    let mut protocol =
        GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES).expect("output updates");
    let deadline = Instant::now() + TEST_WINDOW;
    let mut delivered = 0;
    for _ in &frames {
        match protocol.next(&mut stream, deadline) {
            Ok((
                SessionEvent::Stdout { bytes, .. } | SessionEvent::Stderr { bytes, .. },
                false,
            )) => {
                delivered += bytes.as_slice().len();
            }
            other => panic!("unexpected guest event {other:?}"),
        }
    }
    assert_eq!(delivered, MAX_OUTPUT_BYTES);
    assert!(matches!(
        protocol.decode_event(&GUEST_EXIT_FRAME),
        Ok((SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. }, false))
    ));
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
