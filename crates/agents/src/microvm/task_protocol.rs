use std::borrow::Cow;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use shared_errors::microvm::{GuestTaskProtocolViolation, GuestTaskReadField};
use shared_errors::{
    AgentRunError, ConflictAgentRefusal, Error, MicroVmRefusal, MicroVmStage, Result,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::microvm::{EventBytes, GuestExit, SessionEvent};
use shared_types::preview::PreviewCommand;
use shared_types::remote_workers::MAX_WORKER_OUTPUT_CHUNK_BYTES;

use crate::cli_driver::{ANTIGRAVITY_PROGRAM, antigravity_prompt};
use crate::conflict_delivery::{self, ConflictBundleFile};
use crate::{
    GuestCommandSpec, GuestTask, MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROCESS_RUNTIME,
    MAX_WORKER_PROFILE_ARGUMENTS, MAX_WORKER_PROFILE_ENVIRONMENT, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile,
};

const REQUEST_MAGIC: &[u8; 4] = b"GVT1";
const WORKSPACE_TASK: u8 = 0;
const WORKSPACE_PREVIEW: u8 = 1;
const WORKSPACE_PREVIEW_OVERLAY: u8 = 5;
const WORKSPACE_SETUP: u8 = 2;
const WORKSPACE_AGENT_OVERLAY: u8 = 3;
const WORKSPACE_AGENT_GIT: u8 = 4;
const CLI_REQUEST_MAGIC: &[u8; 4] = b"GVT2";
const BUNDLE_REQUEST_MAGIC: &[u8; 4] = b"GVT3";
const BUNDLE_MISMATCH: &[u8; 4] = b"BND1";
const SHA256_BYTES: usize = 32;
const HEX_DIGITS_PER_BYTE: usize = 2;
const BUNDLE_LENGTH_BYTES: usize = 8;
const BUNDLE_FIELD_BYTES: usize = BUNDLE_LENGTH_BYTES + SHA256_BYTES;
const BUNDLE_MISMATCH_BYTES: usize = BUNDLE_MISMATCH.len() + BUNDLE_FIELD_BYTES;
const CLAUDE_PROGRAM: &str = "/bin/claude";
const CODEX_PROGRAM: &str = "/bin/codex";
const ACKNOWLEDGEMENT: &[u8; 4] = b"ACK1";
const UNAVAILABLE: &[u8; 4] = b"UNA1";
const OVERLAY_FAILED: &[u8; 4] = b"MNT1";
const DISPATCH_FAILED: &[u8; 4] = b"LCH1";
const TASK_BUSY: &[u8; 4] = b"BUS1";
const CANCELLATION: &[u8; 8] = b"\0\0\0\x04CAN1";
const HEADER_BYTES: usize = 20;
const CLI_HEADER_BYTES: usize = HEADER_BYTES + 2;
const BUNDLE_HEADER_BYTES: usize = CLI_HEADER_BYTES + BUNDLE_FIELD_BYTES;
pub const MAX_PROCESS_CAP: u16 = 4096;
pub const DEFAULT_PROCESS_CAP: u16 = 128;
const RESUME_ARGUMENTS: usize = 2;
const PREFIX_BYTES: usize = 4;
const MAX_REQUEST_BYTES: usize = 512 * 1024;
const MAX_REPLY_BYTES: usize = 16 * 1024 + 1;
const MAX_VALUE_BYTES: usize = 4096;
const MAX_CONSOLE_REPORT_BYTES: usize = 320;
const GUEST_MOUNT_PREFIX: &str = "mount: ";
const GUEST_RUNTIME_FAILURE_PREFIX: &str = "gitvane-runtime: failed at ";
pub const MAX_INPUT_BYTES: usize = 256 * 1024;
const EVENT_KIND_BYTES: usize = 1;
const EXIT_CODE_BYTES: usize = 4;
const EXIT_RESIDUE_OFFSET: usize = EVENT_KIND_BYTES + EXIT_CODE_BYTES;
const EXIT_BYTES: usize = EXIT_RESIDUE_OFFSET + 1;
const RESIDUE_PRESENT: u8 = 1;
const CLEANUP_FAILURE_MARKER: u8 = 0;
const STDOUT_KIND: u8 = 1;
const STDERR_KIND: u8 = 2;
const EXIT_KIND: u8 = 3;
const TRUNCATED_KIND: u8 = 4;
const TIMEOUT_KIND: u8 = 5;
const TRUNCATED_BYTES: usize = 9;
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const RESERVED_OUTPUT_UPDATES: usize = 2;
const OUTPUT_STREAM_COUNT: usize = 2;
pub const MIN_GUEST_OUTPUT_UPDATES: usize = MAX_OUTPUT_BYTES
    .div_ceil(MAX_WORKER_OUTPUT_CHUNK_BYTES)
    + OUTPUT_STREAM_COUNT
    + RESERVED_OUTPUT_UPDATES;
const COMMAND_SET: &str = include_str!("../../../../nix/guest-commands.json");
const DOORBELL_RUNTIME: Duration = Duration::from_secs(2);
pub const OUTPUT_FRAME_DRAIN: Duration = Duration::from_secs(1);
pub const TRUNCATION_FRAME_DRAIN: Duration = Duration::from_secs(1);
pub const TERMINAL_FRAME_DRAIN: Duration = Duration::from_secs(1);
pub const FRAME_DRAIN: Duration =
    OUTPUT_FRAME_DRAIN.saturating_add(TRUNCATION_FRAME_DRAIN).saturating_add(TERMINAL_FRAME_DRAIN);

#[derive(Deserialize)]
struct GuestCommand {
    path: String,
    doorbell_prefix: Option<String>,
}

pub const DOORBELL_DEADLINE: Duration = DOORBELL_RUNTIME.saturating_add(FRAME_DRAIN);

pub fn encode_inbox_doorbell(revision: u64) -> Result<Vec<u8>> {
    if revision == 0 {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let commands: Vec<GuestCommand> =
        serde_json::from_str(COMMAND_SET).map_err(|_| invalid(MicroVmStage::Preflight))?;
    let mut doorbells = commands.iter().filter(|command| command.doorbell_prefix.is_some());
    let command = doorbells.next().ok_or_else(|| invalid(MicroVmStage::Preflight))?;
    if doorbells.next().is_some() {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let prefix =
        command.doorbell_prefix.as_deref().ok_or_else(|| invalid(MicroVmStage::Preflight))?;
    if prefix.is_empty() {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let profile = WorkerProcessProfile::new(
        PathBuf::from(&command.path),
        vec![OsString::from(format!("{prefix}{revision}"))],
        Vec::new(),
    )
    .map_err(|_| invalid(MicroVmStage::Preflight))?;
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: DOORBELL_RUNTIME,
            termination_grace: DOORBELL_RUNTIME,
            drain_deadline: DOORBELL_RUNTIME,
            output_updates: MIN_GUEST_OUTPUT_UPDATES,
        },
    })
    .map_err(|_| invalid(MicroVmStage::Preflight))?;
    encode_request(&task)
}

pub struct GuestTaskProtocol {
    sequence: u64,
    output_bytes: usize,
    output_frames: usize,
    output_frame_limit: usize,
    bundle_descriptor: Option<ConflictBundleFile>,
}

impl GuestTaskProtocol {
    pub fn new() -> Self {
        Self {
            sequence: 0,
            output_bytes: 0,
            output_frames: 0,
            output_frame_limit: MAX_WORKER_OUTPUT_UPDATES - RESERVED_OUTPUT_UPDATES,
            bundle_descriptor: None,
        }
    }

    pub fn with_output_updates(updates: usize) -> Result<Self> {
        if !(MIN_GUEST_OUTPUT_UPDATES..=MAX_WORKER_OUTPUT_UPDATES).contains(&updates) {
            return Err(invalid(MicroVmStage::Preflight));
        }
        Ok(Self {
            sequence: 0,
            output_bytes: 0,
            output_frames: 0,
            output_frame_limit: updates - RESERVED_OUTPUT_UPDATES,
            bundle_descriptor: None,
        })
    }

    pub fn with_bundle_descriptor(mut self, descriptor: Option<ConflictBundleFile>) -> Self {
        self.bundle_descriptor = descriptor;
        self
    }

    pub fn acknowledge(&mut self, stream: &mut impl Read) -> Result<()> {
        let reply = read_frame(stream, self.ack_limit(), None)
            .map_err(|_| invalid(MicroVmStage::Handshake))?;
        self.parse_acknowledgement(&reply)
    }

    pub fn acknowledge_until(&mut self, stream: &mut impl Read, deadline: Instant) -> Result<()> {
        let reply = read_frame(stream, self.ack_limit(), Some(deadline))?;
        self.parse_acknowledgement(&reply)
    }

    fn ack_limit(&self) -> usize {
        if self.bundle_descriptor.is_some() { BUNDLE_MISMATCH_BYTES } else { ACKNOWLEDGEMENT.len() }
    }

    fn parse_acknowledgement(&self, reply: &[u8]) -> Result<()> {
        if reply.len() == BUNDLE_MISMATCH_BYTES
            && reply.starts_with(BUNDLE_MISMATCH)
            && let Some(descriptor) = &self.bundle_descriptor
        {
            let bytes = u64::from_be_bytes(
                reply[BUNDLE_MISMATCH.len()..BUNDLE_MISMATCH.len() + BUNDLE_LENGTH_BYTES]
                    .try_into()
                    .map_err(|_| invalid(MicroVmStage::Handshake))?,
            );
            let actual_bytes =
                usize::try_from(bytes).map_err(|_| invalid(MicroVmStage::Handshake))?;
            let actual_sha256 = reply[BUNDLE_MISMATCH.len() + BUNDLE_LENGTH_BYTES..]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            return Err(Error::ConflictAgentRefused {
                reason: ConflictAgentRefusal::StagedBundleMismatch {
                    path: descriptor.path.clone(),
                    expected_sha256: descriptor.sha256.clone(),
                    actual_sha256,
                    expected_bytes: descriptor.bytes,
                    actual_bytes,
                },
            });
        }
        if reply == UNAVAILABLE {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            });
        }
        if reply == OVERLAY_FAILED {
            return Err(Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable });
        }
        if reply == DISPATCH_FAILED {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::GuestTaskLaunchFailed,
            });
        }
        if reply == TASK_BUSY {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::GuestTaskBusy,
            });
        }
        if reply != ACKNOWLEDGEMENT {
            return Err(invalid(MicroVmStage::Handshake));
        }
        Ok(())
    }

    pub fn next(
        &mut self,
        stream: &mut impl Read,
        deadline: Instant,
    ) -> Result<(SessionEvent, bool)> {
        let frame = read_event_frame(stream, deadline)?;
        self.decode_event(&frame)
    }

    pub fn decode_event(&mut self, frame: &[u8]) -> Result<(SessionEvent, bool)> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| protocol_violation(GuestTaskProtocolViolation::SequenceOverflow))?;
        let kind = *frame.first().ok_or_else(|| {
            protocol_violation(GuestTaskProtocolViolation::EventLength {
                kind: None,
                observed: frame.len(),
            })
        })?;
        let invalid_length = || {
            protocol_violation(GuestTaskProtocolViolation::EventLength {
                kind: Some(kind),
                observed: frame.len(),
            })
        };
        match kind {
            STDOUT_KIND | STDERR_KIND if frame.len() > EVENT_KIND_BYTES => {
                let invalid_frames = || {
                    protocol_violation(GuestTaskProtocolViolation::OutputFrames {
                        kind,
                        limit: self.output_frame_limit,
                    })
                };
                self.output_frames =
                    self.output_frames.checked_add(1).ok_or_else(invalid_frames)?;
                if self.output_frames > self.output_frame_limit {
                    return Err(invalid_frames());
                }
                let bytes = frame[EVENT_KIND_BYTES..].to_vec();
                let invalid_bytes = || {
                    protocol_violation(GuestTaskProtocolViolation::OutputBytes {
                        kind,
                        limit: MAX_OUTPUT_BYTES,
                    })
                };
                self.output_bytes =
                    self.output_bytes.checked_add(bytes.len()).ok_or_else(invalid_bytes)?;
                if self.output_bytes > MAX_OUTPUT_BYTES {
                    return Err(invalid_bytes());
                }
                let bytes = EventBytes::try_from(bytes)?;
                let event = if kind == STDOUT_KIND {
                    SessionEvent::Stdout { sequence: self.sequence, bytes }
                } else {
                    SessionEvent::Stderr { sequence: self.sequence, bytes }
                };
                Ok((event, false))
            }
            EXIT_KIND if frame.len() == EXIT_BYTES => {
                let residue = frame[EXIT_RESIDUE_OFFSET];
                if residue > RESIDUE_PRESENT {
                    return Err(protocol_violation(GuestTaskProtocolViolation::ExitResidue {
                        observed: residue,
                    }));
                }
                let code = i32::from_be_bytes(
                    frame[EVENT_KIND_BYTES..EXIT_RESIDUE_OFFSET]
                        .try_into()
                        .map_err(|_| invalid_length())?,
                );
                let outcome = if code < 0 {
                    GuestExit::Signal {
                        signal: code.checked_neg().ok_or_else(|| {
                            protocol_violation(GuestTaskProtocolViolation::ExitCode {
                                observed: code,
                            })
                        })?,
                    }
                } else {
                    GuestExit::Code { code }
                };
                Ok((
                    SessionEvent::Exited { sequence: self.sequence, outcome },
                    residue == RESIDUE_PRESENT,
                ))
            }
            TRUNCATED_KIND if frame.len() == TRUNCATED_BYTES => {
                let dropped_bytes = u64::from_be_bytes(
                    frame[EVENT_KIND_BYTES..].try_into().map_err(|_| invalid_length())?,
                );
                if dropped_bytes == 0 {
                    return Err(protocol_violation(GuestTaskProtocolViolation::DroppedBytes {
                        observed: dropped_bytes,
                    }));
                }
                Ok((
                    SessionEvent::OutputTruncated { sequence: self.sequence, dropped_bytes },
                    false,
                ))
            }
            TIMEOUT_KIND if frame.len() == EVENT_KIND_BYTES => Err(timeout()),
            STDOUT_KIND | STDERR_KIND | EXIT_KIND | TRUNCATED_KIND | TIMEOUT_KIND => {
                Err(invalid_length())
            }
            _ => Err(protocol_violation(GuestTaskProtocolViolation::UnknownKind { kind })),
        }
    }
}

impl Default for GuestTaskProtocol {
    fn default() -> Self {
        Self::new()
    }
}

pub fn supported(task: &GuestTask) -> Result<u8> {
    supported_executable(task.profile().executable())
}

pub fn supported_executable(executable: &std::path::Path) -> Result<u8> {
    let commands: Vec<GuestCommand> =
        serde_json::from_str(COMMAND_SET).map_err(|_| invalid(MicroVmStage::Preflight))?;
    if commands.is_empty() || commands.len() > usize::from(u8::MAX) {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let mut selected = None;
    for (index, command) in commands.iter().enumerate() {
        let path = std::path::Path::new(&command.path);
        if !path.is_absolute()
            || !path.components().all(|component| {
                matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
            })
            || commands[..index].iter().any(|previous| previous.path == command.path)
        {
            return Err(invalid(MicroVmStage::Preflight));
        }
        if path.as_os_str() == executable.as_os_str() {
            selected = Some(u8::try_from(index + 1).map_err(|_| invalid(MicroVmStage::Preflight))?);
        }
    }
    selected.ok_or_else(unsupported)
}

pub fn supported_preview_command(command: &PreviewCommand) -> Result<&'static str> {
    let executable = match command.executable.as_str() {
        "node" => "/bin/node",
        "npm" => "/bin/npm",
        "npx" => "/bin/npx",
        "python3" => "/bin/python3",
        "cargo" => "/bin/cargo",
        _ => return Err(unsupported()),
    };
    supported_executable(std::path::Path::new(executable))?;
    Ok(executable)
}

pub fn encode_request(task: &GuestTask) -> Result<Vec<u8>> {
    let input = match task.input() {
        Some(value) => value.as_str().as_bytes(),
        None => &[],
    };
    encode_fields(
        task.profile(),
        input,
        &task.limits(),
        task.max_processes(),
        if task.is_environment_setup() {
            WORKSPACE_SETUP
        } else if task.uses_preview_overlay() {
            WORKSPACE_PREVIEW_OVERLAY
        } else if task.is_preview() {
            WORKSPACE_PREVIEW
        } else if task.uses_environment_overlay() {
            WORKSPACE_AGENT_OVERLAY
        } else if task.uses_agent_git() {
            WORKSPACE_AGENT_GIT
        } else {
            WORKSPACE_TASK
        },
        None,
        None,
    )
}

pub fn encode_cli_request(
    command: &GuestCommandSpec,
    runtime: Duration,
    output_updates: usize,
    environment_overlay: bool,
) -> Result<Vec<u8>> {
    if !matches!(command.program, CLAUDE_PROGRAM | CODEX_PROGRAM | ANTIGRAVITY_PROGRAM)
        || (command.resume_session.is_some()
            && command.arguments.len() > MAX_WORKER_PROFILE_ARGUMENTS - RESUME_ARGUMENTS)
        || std::str::from_utf8(&command.stdin).is_err()
    {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let profile = WorkerProcessProfile::new(
        PathBuf::from(command.program),
        command.arguments.iter().map(|argument| OsString::from(argument.as_str())).collect(),
        command
            .environment
            .iter()
            .map(|(name, value)| (OsString::from(name.as_str()), OsString::from(value.as_str())))
            .collect(),
    )
    .map_err(|_| invalid(MicroVmStage::Preflight))?;
    let limits = WorkerProcessLimits {
        max_runtime: runtime,
        termination_grace: DOORBELL_RUNTIME,
        drain_deadline: DOORBELL_RUNTIME,
        output_updates,
    };
    let bundle = conflict_delivery::launch_descriptor(&command.input, &command.stdin)?;
    let input = if command.program == ANTIGRAVITY_PROGRAM {
        Cow::Owned(antigravity_prompt(&command.stdin, bundle.is_some())?)
    } else {
        Cow::Borrowed(command.stdin.as_slice())
    };
    encode_fields(
        &profile,
        &input,
        &limits,
        DEFAULT_PROCESS_CAP,
        if environment_overlay { WORKSPACE_AGENT_OVERLAY } else { WORKSPACE_AGENT_GIT },
        Some(command.resume_session.as_ref()),
        bundle.as_ref(),
    )
}

pub fn explain_runtime_setup_failure(error: Error, console: Option<&[u8]>) -> Error {
    if !matches!(error, Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable }) {
        return error;
    }
    match console.and_then(runtime_setup_report) {
        Some(report) => {
            Error::AgentRun { reason: AgentRunError::GuestRuntimeSetupFailed { report } }
        }
        None => error,
    }
}

fn runtime_setup_report(console: &[u8]) -> Option<String> {
    let mut mount = None;
    let mut report = None;
    for line in console.split(|byte| *byte == b'\n') {
        let line = line.trim_ascii_end();
        if line.len() > MAX_CONSOLE_REPORT_BYTES
            || !line.iter().all(|byte| byte.is_ascii_graphic() || *byte == b' ')
        {
            continue;
        }
        let Ok(line) = std::str::from_utf8(line) else { continue };
        if line.starts_with(GUEST_MOUNT_PREFIX) {
            mount = Some(line);
        } else if let Some((step, status)) = line
            .strip_prefix(GUEST_RUNTIME_FAILURE_PREFIX)
            .and_then(|rest| rest.strip_suffix(')'))
            .and_then(|rest| rest.split_once(" (exit "))
            && step.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            && let Ok(status) = status.parse::<u8>()
        {
            let cause =
                mount.take().map(|line| format!(", {line}")).into_iter().collect::<String>();
            report = Some(format!("step {step} ended with status {status}{cause}"));
        }
    }
    report
}

pub fn checked_guest_task_input(input: &[u8]) -> Result<()> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge {
                input_bytes: input.len(),
                limit_bytes: MAX_INPUT_BYTES,
            },
        });
    }
    Ok(())
}

pub fn validate_process_cap(max_processes: u16) -> Result<()> {
    if !(1..=MAX_PROCESS_CAP).contains(&max_processes) {
        return Err(invalid(MicroVmStage::Preflight));
    }
    Ok(())
}

fn encode_fields(
    profile: &WorkerProcessProfile,
    input: &[u8],
    limits: &WorkerProcessLimits,
    max_processes: u16,
    workspace: u8,
    resume: Option<Option<&CliSessionId>>,
    bundle: Option<&ConflictBundleFile>,
) -> Result<Vec<u8>> {
    validate_process_cap(max_processes)?;
    let command = supported_executable(profile.executable())?;
    if profile.arguments().len() > MAX_WORKER_PROFILE_ARGUMENTS
        || profile.environment().len() > MAX_WORKER_PROFILE_ENVIRONMENT
        || limits.max_runtime.is_zero()
        || limits.max_runtime > MAX_WORKER_PROCESS_RUNTIME
        || !(MIN_GUEST_OUTPUT_UPDATES..=MAX_WORKER_OUTPUT_UPDATES).contains(&limits.output_updates)
    {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let runtime_millis = u32::try_from(limits.max_runtime.as_millis())
        .map_err(|_| invalid(MicroVmStage::Preflight))?;
    if runtime_millis == 0 {
        return Err(invalid(MicroVmStage::Preflight));
    }
    checked_guest_task_input(input)?;
    let mut body = Vec::with_capacity(if bundle.is_some() {
        BUNDLE_HEADER_BYTES
    } else if resume.is_some() {
        CLI_HEADER_BYTES
    } else {
        HEADER_BYTES
    });
    body.extend_from_slice(if bundle.is_some() {
        BUNDLE_REQUEST_MAGIC
    } else if resume.is_some() {
        CLI_REQUEST_MAGIC
    } else {
        REQUEST_MAGIC
    });
    body.push(command);
    body.push(
        u8::try_from(profile.arguments().len()).map_err(|_| invalid(MicroVmStage::Preflight))?,
    );
    body.push(
        u8::try_from(profile.environment().len()).map_err(|_| invalid(MicroVmStage::Preflight))?,
    );
    body.extend_from_slice(
        &u32::try_from(input.len()).map_err(|_| invalid(MicroVmStage::Preflight))?.to_be_bytes(),
    );
    body.extend_from_slice(&runtime_millis.to_be_bytes());
    body.extend_from_slice(
        &u16::try_from(limits.output_updates)
            .map_err(|_| invalid(MicroVmStage::Preflight))?
            .to_be_bytes(),
    );
    body.extend_from_slice(&max_processes.to_be_bytes());
    body.push(workspace);
    if let Some(session) = resume {
        let length = session.map_or(0, |value| value.as_str().len());
        body.extend_from_slice(
            &u16::try_from(length).map_err(|_| invalid(MicroVmStage::Preflight))?.to_be_bytes(),
        );
    }
    if let Some(bundle) = bundle {
        if resume.is_none() {
            return Err(invalid(MicroVmStage::Preflight));
        }
        body.extend_from_slice(
            &u64::try_from(bundle.bytes)
                .map_err(|_| invalid(MicroVmStage::Preflight))?
                .to_be_bytes(),
        );
        let (pairs, remainder) = bundle.sha256.as_bytes().as_chunks::<HEX_DIGITS_PER_BYTE>();
        if !remainder.is_empty() {
            return Err(invalid(MicroVmStage::Preflight));
        }
        for pair in pairs {
            let high =
                char::from(pair[0]).to_digit(16).ok_or_else(|| invalid(MicroVmStage::Preflight))?;
            let low =
                char::from(pair[1]).to_digit(16).ok_or_else(|| invalid(MicroVmStage::Preflight))?;
            body.push(u8::try_from(high * 16 + low).map_err(|_| invalid(MicroVmStage::Preflight))?);
        }
    }
    for argument in profile.arguments() {
        if resume.is_some() && std::str::from_utf8(argument.as_bytes()).is_err() {
            return Err(invalid(MicroVmStage::Preflight));
        }
        append_field(&mut body, argument.as_bytes())?;
    }
    for (name, value) in profile.environment() {
        if resume.is_some()
            && (std::str::from_utf8(name.as_bytes()).is_err()
                || std::str::from_utf8(value.as_bytes()).is_err())
        {
            return Err(invalid(MicroVmStage::Preflight));
        }
        if !valid_environment_name(name.as_bytes()) {
            return Err(invalid(MicroVmStage::Preflight));
        }
        let mut variable = Vec::with_capacity(name.len() + value.len() + 1);
        variable.extend_from_slice(name.as_bytes());
        variable.push(b'=');
        variable.extend_from_slice(value.as_bytes());
        append_field(&mut body, &variable)?;
    }
    if let Some(Some(session)) = resume {
        append_resume(&mut body, session.as_str())?;
    }
    body.extend_from_slice(input);
    if body.len() > MAX_REQUEST_BYTES {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let length = u32::try_from(body.len()).map_err(|_| invalid(MicroVmStage::Preflight))?;
    let mut framed = Vec::with_capacity(PREFIX_BYTES + body.len());
    framed.extend_from_slice(&length.to_be_bytes());
    framed.extend_from_slice(&body);
    Ok(framed)
}

fn append_resume(body: &mut Vec<u8>, session: &str) -> Result<()> {
    CliSessionId::new(session.to_owned()).map_err(|_| invalid(MicroVmStage::Preflight))?;
    body.extend_from_slice(session.as_bytes());
    Ok(())
}

fn valid_environment_name(name: &[u8]) -> bool {
    let Some(first) = name.first() else { return false };
    if !first.is_ascii_alphabetic() && *first != b'_' {
        return false;
    }
    name.iter().skip(1).all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

pub fn write_request(stream: &mut impl Write, task: &GuestTask) -> Result<()> {
    stream.write_all(&encode_request(task)?).map_err(|_| invalid(MicroVmStage::Stream))
}

pub fn write_cancel(stream: &mut impl Write) -> Result<()> {
    stream.write_all(CANCELLATION).map_err(|_| invalid(MicroVmStage::Stream))
}

pub fn is_timeout_frame(frame: &[u8]) -> bool {
    frame == [TIMEOUT_KIND]
}

pub fn read_event_frame(stream: &mut impl Read, deadline: Instant) -> Result<Vec<u8>> {
    read_frame(stream, MAX_REPLY_BYTES, Some(deadline))
}

pub fn await_close(stream: &mut impl Read, deadline: Instant) -> Result<()> {
    let mut byte = [0_u8; 1];
    loop {
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        let read = stream.read(&mut byte);
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        match read {
            Ok(0) => return Ok(()),
            Ok(_) => {
                let violation = if byte[0] == CLEANUP_FAILURE_MARKER {
                    GuestTaskProtocolViolation::CleanupFailed { marker: byte[0] }
                } else {
                    GuestTaskProtocolViolation::TrailingByte { observed: byte[0] }
                };
                return Err(protocol_violation(violation));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(read_failure(GuestTaskReadField::AfterExit, &error)),
        }
    }
}

fn append_field(body: &mut Vec<u8>, value: &[u8]) -> Result<()> {
    if value.len() > MAX_VALUE_BYTES || value.contains(&0) {
        return Err(invalid(MicroVmStage::Preflight));
    }
    let length = u16::try_from(value.len()).map_err(|_| invalid(MicroVmStage::Preflight))?;
    body.extend_from_slice(&length.to_be_bytes());
    body.extend_from_slice(value);
    Ok(())
}

pub(super) fn read_frame(
    stream: &mut impl Read,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<Vec<u8>> {
    let mut prefix = [0; PREFIX_BYTES];
    read_exact_retry(stream, &mut prefix, deadline, GuestTaskReadField::FrameLength)?;
    let observed = u32::from_be_bytes(prefix);
    let invalid_length =
        || protocol_violation(GuestTaskProtocolViolation::FrameLength { observed, limit });
    let length = usize::try_from(observed).map_err(|_| invalid_length())?;
    if length == 0 || length > limit {
        return Err(invalid_length());
    }
    let mut body = vec![0; length];
    read_exact_retry(stream, &mut body, deadline, GuestTaskReadField::FrameBody)?;
    Ok(body)
}

fn read_exact_retry(
    stream: &mut impl Read,
    mut bytes: &mut [u8],
    deadline: Option<Instant>,
    field: GuestTaskReadField,
) -> Result<()> {
    while !bytes.is_empty() {
        if deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(timeout());
        }
        let read = stream.read(bytes);
        if deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(timeout());
        }
        match read {
            Ok(0) => {
                return Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Stream,
                    reason: MicroVmRefusal::GuestStreamClosed,
                });
            }
            Ok(count) => bytes = &mut bytes[count..],
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                ) =>
            {
                if deadline.is_some_and(|end| Instant::now() >= end) {
                    return Err(timeout());
                }
            }
            Err(error) => return Err(read_failure(field, &error)),
        }
    }
    Ok(())
}

fn timeout() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Stream, reason: MicroVmRefusal::GuestTaskTimedOut }
}

fn unsupported() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::UnsupportedGuestCommand,
    }
}

fn invalid(stage: MicroVmStage) -> Error {
    Error::MicroVmRefused { stage, reason: MicroVmRefusal::InvalidGuestProtocol }
}

fn protocol_violation(violation: GuestTaskProtocolViolation) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::GuestTaskProtocol(violation),
    }
}

fn read_failure(field: GuestTaskReadField, error: &std::io::Error) -> Error {
    protocol_violation(GuestTaskProtocolViolation::Read { field, os_error: error.raw_os_error() })
}
