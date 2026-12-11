use agents::conflict_delivery::{
    ConflictBundleFile, STAGED_CONFLICT_BUNDLE_FILE_PREFIX, STAGED_CONFLICT_BUNDLE_PATH_ENV,
    describe_conflict_bundle,
};
use agents::microvm::task_protocol::{
    GuestTaskProtocol, MAX_INPUT_BYTES, checked_guest_task_input,
};
use agents::{
    AccountLeaseGuard, AccountPool, AccountPoolClock, AgentCliDriver, AgentCliStream,
    AgentLaunchRequest, AgentResumeRequest, AgentRunFuture, CLAUDE_CODE_CLI_VERSION,
    CODEX_CLI_VERSION, ClaudeCodeDriver, CliRecordRetention, CliRecordSequence, CodexDriver,
    CodexLocalProvider, GuestCommandSpec, MAX_CLI_STREAM_BYTES, MAX_CLI_STREAM_EVENT_BYTES,
    MAX_CLI_STREAM_RECORDS, ModelAccount, PoolAdmission, PoolPackage, PoolSwitchOutcome,
    cli_record_retention, completed_session_from_cli_output, final_agent_reply,
    limited_session_from_cli_output, reported_usage_from_cli_output,
    terminal_limit_signal_from_cli_output, unknown_cli_event_sha256,
};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentRunError, AgentStreamEnding, AgentStreamField, AgentStreamRecord, AgentStreamRejection,
    AgentStreamTransition, AgentToolingRejection, CliEventDigest, Error, MicroVmRefusal,
    MicroVmStage, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_runtime::{AgentContextRef, AgentRunInput, BoundedText};
use shared_types::agent_tooling::{
    AgentStreamEvent, CliSessionId, LimitKind, LimitSignal, ModelField, PositiveTimestamp,
    ResetTime,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const CLAUDE_MODEL: &str = "claude-sonnet-5";
const CODEX_MODEL: &str = "gpt-5.4";
const UNAVAILABLE_MODEL: &str = "unavailable-model";
const CLAUDE_SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
const CODEX_SESSION: &str = "550e8400-e29b-41d4-a716-446655440001";
const INSTRUCTIONS: &str = "Review the changes";
const CLAUDE_FIXTURE: &str = include_str!("fixtures/claude_2_1_286.jsonl");
const CODEX_FIXTURE: &str = include_str!("fixtures/codex_0_114_0.jsonl");
const MISSING_TERMINAL_FIXTURE: &str =
    include_str!("fixtures/codex_0_114_0_missing_terminal.jsonl");
const MALFORMED_FIXTURE: &str = include_str!("fixtures/claude_2_1_286_malformed.jsonl");
const UNKNOWN_FIXTURE: &str = include_str!("fixtures/codex_0_114_0_unknown.jsonl");
const FAILED_FIXTURE: &str = include_str!("fixtures/codex_0_114_0_failed.jsonl");
const CODEX_TURN_STARTED: &str = "{\"type\":\"turn.started\"}";
const PADDED_TURN_PREFIX: &str = "{\"type\":\"turn.started\",\"padding\":\"";
const PADDED_TURN_SUFFIX: &str = "\"}";
const PADDING_BYTE: &str = "x";
const DOUBLE_TERMINAL_RECORD: &[u8] = b"{\"type\":\"turn.completed\"}";
const FIRST_POOL_ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
const SECOND_POOL_ACCOUNT: &str = "00000000-0000-0000-0000-000000000002";
const POOL_MODEL_FAMILY: &str = "claude";
const POOL_ACCOUNT_CAP: usize = 1;
const POOL_ACCOUNT_COUNT: usize = 2;
const ACCOUNT_TIMESTAMP: i64 = 1;
const CLAUDE_RATE_LIMIT: &[u8] =
    b"{\"type\":\"system\",\"subtype\":\"api_retry\",\"error_status\":429}";
const CLAUDE_TERMINAL_RATE_LIMIT: &[u8] =
    b"{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"session_id\":\"550e8400-e29b-41d4-a716-446655440000\",\"error_status\":429}";
const CODEX_TERMINAL_USAGE_LIMIT: &[u8] =
    b"{\"type\":\"turn.failed\",\"error\":{\"code\":\"usage_limit_exceeded\"}}";
const CLAUDE_ENV_KEY: &str = "ANTHROPIC_API_KEY";
const STATED_RESET_MS: i64 = 20_000;
const BEFORE_RESET_MS: i64 = STATED_RESET_MS - 1;
const INITIAL_TIME_MS: i64 = 10_000;
const GUEST_FRAME_DEADLINE: Duration = Duration::from_secs(1);
const GUEST_STDOUT_KIND: u8 = 1;
const EXPECTED_RESUME_ATTEMPTS: usize = 1;
const NO_RESUME_ATTEMPTS: usize = 0;
const LIMIT_EVENT_COUNT: usize = 1;
const FAKE_VENDOR: &str = "fake_vendor";
const SECRET_MARKER: &str = "test-secret-must-not-escape";
const CONFLICT_BLOB: &[u8] = b"original";
const OVERSIZED_BLOB_BYTE: u8 = 0;

#[test]
fn cli_usage_accepts_reported_tokens_and_amount() {
    let claude = br#"{"type":"result","usage":{"input_tokens":120,"output_tokens":30,"cache_read_input_tokens":40,"cache_creation_input_tokens":5},"total_cost_usd":0.012345}"#;
    let usage =
        reported_usage_from_cli_output(AccountToolKind::ClaudeCode, claude).unwrap().unwrap();
    assert_eq!(usage.input_tokens, Some(120));
    assert_eq!(usage.output_tokens, Some(30));
    assert_eq!(usage.cached_input_tokens, Some(40));
    assert_eq!(usage.cache_creation_input_tokens, Some(5));
    assert_eq!(usage.cost_micros_usd, Some(12_345));
    let codex = br#"{"type":"turn.completed","usage":{"input_tokens":11,"cached_input_tokens":3,"output_tokens":7}}"#;
    let usage = reported_usage_from_cli_output(AccountToolKind::Codex, codex).unwrap().unwrap();
    assert_eq!(usage.input_tokens, Some(11));
    assert_eq!(usage.output_tokens, Some(7));
    assert_eq!(usage.cached_input_tokens, Some(3));
    assert_eq!(usage.cache_creation_input_tokens, None);
    assert_eq!(usage.cost_micros_usd, None);
    let failed = br#"{"type":"turn.failed","usage":{"input_tokens":2,"output_tokens":1}}"#;
    let usage = reported_usage_from_cli_output(AccountToolKind::Codex, failed).unwrap().unwrap();
    assert_eq!(usage.input_tokens, Some(2));
    assert_eq!(usage.output_tokens, Some(1));
}

#[test]
fn claude_usage_omitted_fields_remain_unreported() {
    let report = br#"{"type":"result","usage":{"output_tokens":4}}"#;
    let usage =
        reported_usage_from_cli_output(AccountToolKind::ClaudeCode, report).unwrap().unwrap();
    assert_eq!(usage.input_tokens, None);
    assert_eq!(usage.output_tokens, Some(4));
    assert_eq!(usage.cached_input_tokens, None);
    assert_eq!(usage.cache_creation_input_tokens, None);
    assert_eq!(usage.cost_micros_usd, None);
}

#[test]
fn codex_usage_omitted_fields_remain_unreported_across_turns() {
    let report = b"{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":3}}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}";
    let usage = reported_usage_from_cli_output(AccountToolKind::Codex, report).unwrap().unwrap();
    assert_eq!(usage.input_tokens, Some(5));
    assert_eq!(usage.output_tokens, Some(0));
    assert_eq!(usage.cached_input_tokens, None);
    assert_eq!(usage.cache_creation_input_tokens, None);
    assert_eq!(usage.cost_micros_usd, None);
}

#[test]
fn cli_usage_missing_report_is_typed_absence() {
    let output = br#"{"type":"turn.completed"}"#;
    assert_eq!(reported_usage_from_cli_output(AccountToolKind::Codex, output).unwrap(), None);
}

#[test]
fn cli_usage_rejects_malformed_report() {
    let malformed = br#"{"type":"turn.completed","usage":{"input_tokens":-1,"output_tokens":2}}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::Codex, malformed).is_err());
    let malformed_cost = br#"{"type":"result","usage":{"input_tokens":1,"output_tokens":1},"total_cost_usd":"free"}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::ClaudeCode, malformed_cost).is_err());
}

#[test]
fn cli_usage_rejects_token_and_cost_overflow() {
    let tokens =
        br#"{"type":"turn.completed","usage":{"input_tokens":1000000000001,"output_tokens":1}}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::Codex, tokens).is_err());
    let cost = br#"{"type":"result","usage":{"input_tokens":1,"output_tokens":1},"total_cost_usd":1000001}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::ClaudeCode, cost).is_err());
}

struct FakeClock(AtomicI64);

impl AccountPoolClock for FakeClock {
    fn now_ms(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct StatedLimitDriver {
    inner: ClaudeCodeDriver,
    resume_attempts: Arc<AtomicUsize>,
}

impl AgentCliDriver for StatedLimitDriver {
    fn guest_launch(&self, request: &AgentLaunchRequest) -> Result<GuestCommandSpec> {
        self.inner.guest_launch(request)
    }

    fn parse_event(&self, bytes: &[u8]) -> Result<AgentStreamEvent> {
        self.inner.parse_event(bytes)
    }

    fn parse_record(&self, bytes: &[u8]) -> Result<(Vec<AgentStreamEvent>, Option<CliSessionId>)> {
        if bytes == CLAUDE_RATE_LIMIT {
            let signal = LimitSignal::new(
                LimitKind::Rate,
                ResetTime::Stated { at_ms: PositiveTimestamp::new(STATED_RESET_MS)? },
                FAKE_VENDOR.to_owned(),
            )?;
            return Ok((vec![AgentStreamEvent::Limit(signal)], None));
        }
        self.inner.parse_record(bytes)
    }

    fn resume_session(
        &self,
        session_id: &CliSessionId,
        request: &AgentResumeRequest,
    ) -> AgentRunFuture<GuestCommandSpec> {
        self.resume_attempts.fetch_add(1, Ordering::SeqCst);
        self.inner.resume_session(session_id, request)
    }
}

fn pool_account(raw: &str) -> Result<AccountId> {
    AccountId::try_from(raw.to_owned()).map_err(|reason| Error::AccountRegistry { reason })
}

fn pool_fixture() -> Result<Arc<AccountPool>> {
    let profiles = [FIRST_POOL_ACCOUNT, SECOND_POOL_ACCOUNT]
        .into_iter()
        .map(|raw| {
            Ok(AccountProfile {
                id: pool_account(raw)?,
                tool: AccountToolKind::ClaudeCode,
                label: raw.to_owned(),
                credential: AccountCredentialReference::SubscriptionProfile,
                enabled: true,
                concurrency_cap: POOL_ACCOUNT_CAP,
                created_at_unix_seconds: ACCOUNT_TIMESTAMP,
                updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(profiles.len(), POOL_ACCOUNT_COUNT);
    let accounts = profiles
        .iter()
        .map(|profile| ModelAccount {
            id: profile.id.clone(),
            credential_id: profile.id.clone(),
            tool: profile.tool,
            enabled: true,
            concurrency_cap: POOL_ACCOUNT_CAP,
            model_families: vec![POOL_MODEL_FAMILY.to_owned()],
        })
        .collect();
    let registry = AccountRegistry::new(profiles, Vec::new(), Vec::new())
        .map_err(|reason| Error::AccountRegistry { reason })?;
    Ok(Arc::new(AccountPool::new(
        &registry,
        accounts,
        Arc::new(FakeClock(AtomicI64::new(INITIAL_TIME_MS))),
    )?))
}

fn cooling_fixture(clock: Arc<FakeClock>) -> Result<Arc<AccountPool>> {
    let id = pool_account(FIRST_POOL_ACCOUNT)?;
    let profile = AccountProfile {
        id: id.clone(),
        tool: AccountToolKind::ClaudeCode,
        label: FIRST_POOL_ACCOUNT.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: POOL_ACCOUNT_CAP,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    };
    let registry = AccountRegistry::new(vec![profile], Vec::new(), Vec::new())
        .map_err(|reason| Error::AccountRegistry { reason })?;
    let account = ModelAccount {
        id: id.clone(),
        credential_id: id,
        tool: AccountToolKind::ClaudeCode,
        enabled: true,
        concurrency_cap: POOL_ACCOUNT_CAP,
        model_families: vec![POOL_MODEL_FAMILY.to_owned()],
    };
    Ok(Arc::new(AccountPool::new(&registry, vec![account], clock)?))
}

fn guest_frame(payload: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(payload.len()).expect("frame length").to_be_bytes().to_vec();
    bytes.extend_from_slice(payload);
    bytes
}

fn guest_stdout_line(protocol: &mut GuestTaskProtocol, line: &[u8]) -> Result<Vec<u8>> {
    let mut payload = vec![GUEST_STDOUT_KIND];
    payload.extend_from_slice(line);
    let mut channel = Cursor::new(guest_frame(&payload));
    let (event, residue) = protocol.next(&mut channel, Instant::now() + GUEST_FRAME_DEADLINE)?;
    assert!(!residue);
    let shared_types::microvm::SessionEvent::Stdout { bytes, .. } = event else {
        panic!("guest stdout unavailable");
    };
    Ok(bytes.as_slice().to_vec())
}

struct DoubleTerminalDriver(CodexDriver);

impl AgentCliDriver for DoubleTerminalDriver {
    fn guest_launch(&self, request: &AgentLaunchRequest) -> Result<GuestCommandSpec> {
        self.0.guest_launch(request)
    }

    fn parse_event(&self, bytes: &[u8]) -> Result<AgentStreamEvent> {
        self.0.parse_event(bytes)
    }

    fn parse_record(&self, bytes: &[u8]) -> Result<(Vec<AgentStreamEvent>, Option<CliSessionId>)> {
        if bytes == DOUBLE_TERMINAL_RECORD {
            return Ok((
                vec![
                    AgentStreamEvent::Completed { success: false },
                    AgentStreamEvent::Completed { success: true },
                ],
                None,
            ));
        }
        self.0.parse_record(bytes)
    }

    fn resume_session(
        &self,
        session_id: &CliSessionId,
        request: &AgentResumeRequest,
    ) -> AgentRunFuture<GuestCommandSpec> {
        self.0.resume_session(session_id, request)
    }
}

fn model(value: &str) -> Result<ModelField> {
    ModelField::new(value.to_owned())
}

fn request(available_model: &str) -> Result<AgentLaunchRequest> {
    let input = AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, vec![])?;
    AgentLaunchRequest::new(input, vec![model(available_model)?], vec![])
}

fn resume_request_for_account(account: &AccountId) -> Result<AgentResumeRequest> {
    let input = AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, vec![])?;
    Ok(AgentResumeRequest::new(AgentLaunchRequest::new(
        input,
        vec![model(CLAUDE_MODEL)?],
        vec![(CLAUDE_ENV_KEY.to_owned(), account.as_str().to_owned())],
    )?))
}

fn events(driver: &dyn AgentCliDriver, fixture: &str) -> Result<Vec<AgentStreamEvent>> {
    let mut stream = AgentCliStream::new(driver, None);
    let lines: Vec<_> = fixture.lines().collect();
    assert!(!lines.is_empty());
    let mut events = Vec::new();
    for line in lines {
        events.extend(stream.push_line(line.as_bytes())?);
    }
    stream.finish()?;
    Ok(events)
}

#[test]
fn limited_cli_output_identifies_the_session_to_resume() -> Result<()> {
    let started = CLAUDE_FIXTURE.lines().next().expect("CLI init event");
    assert!(!started.is_empty());
    let output = format!(
        "{started}\n{}",
        std::str::from_utf8(CLAUDE_TERMINAL_RATE_LIMIT).expect("terminal record")
    );
    assert_eq!(
        limited_session_from_cli_output(
            AccountToolKind::ClaudeCode,
            &model(CLAUDE_MODEL)?,
            output.as_bytes(),
        )?,
        CliSessionId::new(CLAUDE_SESSION.to_owned())?
    );
    assert!(
        limited_session_from_cli_output(
            AccountToolKind::ClaudeCode,
            &model(CLAUDE_MODEL)?,
            CLAUDE_FIXTURE.as_bytes(),
        )
        .is_err()
    );
    Ok(())
}

fn padded_turn_started(length: usize) -> String {
    assert!(length >= PADDED_TURN_PREFIX.len() + PADDED_TURN_SUFFIX.len());
    format!(
        "{PADDED_TURN_PREFIX}{}{PADDED_TURN_SUFFIX}",
        PADDING_BYTE.repeat(length - PADDED_TURN_PREFIX.len() - PADDED_TURN_SUFFIX.len())
    )
}

#[test]
fn claude_fixture_maps_start_tool_limit_and_terminal() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let events = events(&driver, CLAUDE_FIXTURE)?;
    assert_eq!(events.len(), 4);
    assert!(matches!(&events[0], AgentStreamEvent::Started { model_id, cli_version, session_id }
        if model_id.as_str() == CLAUDE_MODEL
            && cli_version.as_str() == CLAUDE_CODE_CLI_VERSION
            && session_id.as_str() == CLAUDE_SESSION));
    assert!(matches!(&events[1], AgentStreamEvent::ToolUse { server, tool }
        if server.as_str() == "gitvane" && tool.as_str() == "repository_status"));
    assert!(matches!(&events[2], AgentStreamEvent::Limit(signal)
        if signal.kind() == LimitKind::Rate
            && signal.reset() == ResetTime::Absent
            && signal.source() == "claude_code"));
    assert_eq!(events[3], AgentStreamEvent::Completed { success: true });
    Ok(())
}

#[test]
fn codex_fixture_maps_start_tool_and_terminal() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let events = events(&driver, CODEX_FIXTURE)?;
    assert_eq!(events.len(), 3);
    assert!(matches!(&events[0], AgentStreamEvent::Started { model_id, cli_version, session_id }
        if model_id.as_str() == CODEX_MODEL
            && cli_version.as_str() == CODEX_CLI_VERSION
            && session_id.as_str() == CODEX_SESSION));
    assert!(matches!(&events[1], AgentStreamEvent::ToolUse { server, tool }
        if server.as_str() == "gitvane" && tool.as_str() == "repository_status"));
    assert_eq!(events[2], AgentStreamEvent::Completed { success: true });
    Ok(())
}

#[test]
fn malformed_fixture_is_refused() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let lines: Vec<_> = MALFORMED_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        assert!(matches!(
            driver.parse_event(line.as_bytes()),
            Err(Error::AgentTooling {
                reason: AgentToolingRejection::StreamRejected {
                    cause: AgentStreamRejection::RecordNotJson
                }
            })
        ));
    }
    Ok(())
}

#[test]
fn missing_terminal_fixture_is_refused() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = MISSING_TERMINAL_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        stream.push_line(line.as_bytes())?;
    }
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Ending { ending: AgentStreamEnding::WithoutTerminal }
            }
        })
    ));
    Ok(())
}

#[test]
fn unknown_fixture_is_refused_with_only_a_byte_digest() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let lines: Vec<_> = UNKNOWN_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        let digest = CliEventDigest::new(Sha256::digest(line.as_bytes()).into());
        let error = match driver.parse_event(line.as_bytes()) {
            Ok(event) => panic!("unknown event accepted: {event:?}"),
            Err(error) => error,
        };
        assert!(matches!(&error, Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::UnknownEvent { sha256 }
            }
        } if *sha256 == digest));
        let message = error.to_string();
        assert!(message.contains(&digest.to_string()));
        assert!(!message.contains("cli-event-secret"));
        assert!(!message.contains("future.event"));
    }
    Ok(())
}

#[test]
fn unknown_event_poison_prevents_later_success() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    let unknown: Vec<_> = UNKNOWN_FIXTURE.lines().collect();
    assert!(lines.len() > 1);
    assert!(!unknown.is_empty());
    stream.push_line(lines[0].as_bytes())?;
    assert!(matches!(
        stream.push_line(unknown[0].as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::UnknownEvent { .. }
            }
        })
    ));
    assert!(matches!(
        stream.push_line(lines[1].as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::TurnStarted,
                    transition: AgentStreamTransition::AfterRejection
                }
            }
        })
    ));
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Ending { ending: AgentStreamEnding::AfterRejection }
            }
        })
    ));
    Ok(())
}

#[test]
fn failed_terminal_cannot_finish_as_success() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = FAILED_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    let mut terminal = Vec::new();
    for line in lines {
        terminal = stream.push_line(line.as_bytes())?;
    }
    assert_eq!(terminal, vec![AgentStreamEvent::Completed { success: false }]);
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Ending { ending: AgentStreamEnding::Unsuccessful }
            }
        })
    ));
    Ok(())
}

#[test]
fn two_terminal_events_in_one_record_cannot_replace_failure_with_success() -> Result<()> {
    let driver = DoubleTerminalDriver(CodexDriver::new(model(CODEX_MODEL)?, None));
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    stream.push_line(lines[0].as_bytes())?;
    assert!(matches!(
        stream.push_line(DOUBLE_TERMINAL_RECORD),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::TurnCompleted,
                    transition: AgentStreamTransition::AfterTerminal
                }
            }
        })
    ));
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Ending { ending: AgentStreamEnding::AfterRejection }
            }
        })
    ));
    Ok(())
}

#[test]
fn cancelled_stream_cannot_publish_a_terminal_event() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(lines.len() > 1);
    stream.push_line(lines[0].as_bytes())?;
    stream.cancel();
    assert!(matches!(
        stream.push_line(lines[1].as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::Cancelled })
    ));
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling { reason: AgentToolingRejection::Cancelled })
    ));
    Ok(())
}

#[tokio::test]
async fn claude_resume_keeps_the_explicit_session() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let session = CliSessionId::new(CLAUDE_SESSION.to_owned())?;
    let command =
        driver.resume_session(&session, &AgentResumeRequest::new(request(CLAUDE_MODEL)?)).await?;
    assert_eq!(command.program, "/bin/claude");
    assert_eq!(command.resume_session.as_ref(), Some(&session));
    let mut stream = AgentCliStream::new(&driver, Some(session));
    let lines: Vec<_> = CLAUDE_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        stream.push_line(line.as_bytes())?;
    }
    stream.finish()?;
    Ok(())
}

#[tokio::test]
async fn cli_limit_resumes_the_same_session_on_another_account() -> Result<()> {
    let pool = pool_fixture()?;
    let package =
        PoolPackage::new(AgentRunId::generate()?, POOL_MODEL_FAMILY.to_owned(), None, false)?
            .enable_fallback_on_limit();
    let PoolAdmission::Leased(first) = pool.acquire(&package)? else {
        panic!("initial account unavailable");
    };
    let first_account = first.account_id.clone();
    let mut lease = AccountLeaseGuard::new(Arc::clone(&pool), first);
    let resume_attempts = Arc::new(AtomicUsize::new(NO_RESUME_ATTEMPTS));
    let driver = StatedLimitDriver {
        inner: ClaudeCodeDriver::new(model(CLAUDE_MODEL)?),
        resume_attempts: Arc::clone(&resume_attempts),
    };
    let mut protocol = GuestTaskProtocol::new();
    let mut stream = AgentCliStream::new(&driver, None);
    let first_line = CLAUDE_FIXTURE.lines().next().expect("CLI init event");
    let started = guest_stdout_line(&mut protocol, first_line.as_bytes())?;
    stream.push_line(&started)?;
    let limited = guest_stdout_line(&mut protocol, CLAUDE_RATE_LIMIT)?;
    let resumed = stream
        .push_line_with_pool(&limited, &mut lease, &package, resume_request_for_account)
        .await?;
    let PoolSwitchOutcome::Resume { account_id: second_account, command, .. } = resumed else {
        panic!("resume command unavailable");
    };
    assert_ne!(second_account, first_account);
    assert_eq!(lease.lease()?.account_id, second_account);
    assert_eq!(command.resume_session.as_ref().map(CliSessionId::as_str), Some(CLAUDE_SESSION));
    assert_eq!(command.environment, vec![(CLAUDE_ENV_KEY.to_owned(), second_account.to_string())]);
    assert_eq!(
        pool.cooling_until(&first_account)?,
        Some(agents::CoolingUntil::Stated(PositiveTimestamp::new(STATED_RESET_MS)?))
    );
    assert_eq!(resume_attempts.load(Ordering::SeqCst), EXPECTED_RESUME_ATTEMPTS);
    stream.push_line(first_line.as_bytes())?;
    lease.complete()?;
    Ok(())
}

#[tokio::test]
async fn guest_limit_waits_then_resumes_once_at_stated_reset() -> Result<()> {
    let clock = Arc::new(FakeClock(AtomicI64::new(INITIAL_TIME_MS)));
    let pool = cooling_fixture(Arc::clone(&clock))?;
    let package =
        PoolPackage::new(AgentRunId::generate()?, POOL_MODEL_FAMILY.to_owned(), None, true)?
            .enable_fallback_on_limit();
    let PoolAdmission::Leased(first) = pool.acquire(&package)? else {
        panic!("initial account unavailable");
    };
    let account_id = first.account_id.clone();
    let mut lease = AccountLeaseGuard::new(Arc::clone(&pool), first);
    let resume_attempts = Arc::new(AtomicUsize::new(NO_RESUME_ATTEMPTS));
    let driver = StatedLimitDriver {
        inner: ClaudeCodeDriver::new(model(CLAUDE_MODEL)?),
        resume_attempts: Arc::clone(&resume_attempts),
    };
    let mut protocol = GuestTaskProtocol::new();
    let mut stream = AgentCliStream::new(&driver, None);
    let first_line = CLAUDE_FIXTURE.lines().next().expect("CLI init event");
    let started = guest_stdout_line(&mut protocol, first_line.as_bytes())?;
    assert!(matches!(
        stream
            .push_line_with_pool(&started, &mut lease, &package, resume_request_for_account)
            .await?,
        PoolSwitchOutcome::Continue(_)
    ));
    let limited = guest_stdout_line(&mut protocol, CLAUDE_RATE_LIMIT)?;
    let waiting = stream
        .push_line_with_pool(&limited, &mut lease, &package, resume_request_for_account)
        .await?;
    assert!(matches!(waiting, PoolSwitchOutcome::Waiting(events)
        if events.len() == LIMIT_EVENT_COUNT && matches!(events.first(), Some(AgentStreamEvent::Limit(_)))));
    assert!(matches!(
        stream.push_line(&started),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::System,
                    transition: AgentStreamTransition::WhileWaitingForAccount
                }
            }
        })
    ));
    assert_eq!(
        pool.cooling_until(&account_id)?,
        Some(agents::CoolingUntil::Stated(PositiveTimestamp::new(STATED_RESET_MS)?))
    );
    assert_eq!(resume_attempts.load(Ordering::SeqCst), NO_RESUME_ATTEMPTS);
    clock.0.store(BEFORE_RESET_MS, Ordering::SeqCst);
    assert!(matches!(stream.resume_after_cooldown(
        &mut lease, &package, resume_request_for_account
    ).await?, PoolSwitchOutcome::Waiting(events) if events.is_empty()));
    assert_eq!(resume_attempts.load(Ordering::SeqCst), NO_RESUME_ATTEMPTS);
    clock.0.store(STATED_RESET_MS, Ordering::SeqCst);
    let resumed =
        stream.resume_after_cooldown(&mut lease, &package, resume_request_for_account).await?;
    let PoolSwitchOutcome::Resume { account_id: resumed_account, command, .. } = resumed else {
        panic!("resume command unavailable");
    };
    assert_eq!(resumed_account, account_id);
    assert_eq!(lease.lease()?.account_id, account_id);
    assert_eq!(command.resume_session.as_ref().map(CliSessionId::as_str), Some(CLAUDE_SESSION));
    assert_eq!(resume_attempts.load(Ordering::SeqCst), EXPECTED_RESUME_ATTEMPTS);
    lease.complete()?;
    Ok(())
}

#[tokio::test]
async fn credential_resolution_failure_is_redacted_and_retriable() -> Result<()> {
    let pool = pool_fixture()?;
    let package =
        PoolPackage::new(AgentRunId::generate()?, POOL_MODEL_FAMILY.to_owned(), None, true)?
            .enable_fallback_on_limit();
    let PoolAdmission::Leased(first) = pool.acquire(&package)? else {
        panic!("initial account unavailable");
    };
    let mut lease = AccountLeaseGuard::new(Arc::clone(&pool), first);
    let resume_attempts = Arc::new(AtomicUsize::new(NO_RESUME_ATTEMPTS));
    let driver = StatedLimitDriver {
        inner: ClaudeCodeDriver::new(model(CLAUDE_MODEL)?),
        resume_attempts: Arc::clone(&resume_attempts),
    };
    let mut protocol = GuestTaskProtocol::new();
    let mut stream = AgentCliStream::new(&driver, None);
    let first_line = CLAUDE_FIXTURE.lines().next().expect("CLI init event");
    stream.push_line(&guest_stdout_line(&mut protocol, first_line.as_bytes())?)?;
    let limited = guest_stdout_line(&mut protocol, CLAUDE_RATE_LIMIT)?;
    let Err(error) = stream
        .push_line_with_pool(&limited, &mut lease, &package, |_| {
            Err(Error::Validation { reason: SECRET_MARKER.to_owned() })
        })
        .await
    else {
        panic!("credential failure was accepted");
    };
    assert!(matches!(
        &error,
        Error::AgentRun { reason: AgentRunError::AccountCredentialUnavailable }
    ));
    assert!(!error.to_string().contains(SECRET_MARKER));
    assert!(lease.lease().is_err());
    let resumed =
        stream.resume_after_cooldown(&mut lease, &package, resume_request_for_account).await?;
    assert!(matches!(resumed, PoolSwitchOutcome::Resume { .. }));
    assert_eq!(resume_attempts.load(Ordering::SeqCst), EXPECTED_RESUME_ATTEMPTS);
    lease.complete()?;
    Ok(())
}

#[tokio::test]
async fn codex_resume_keeps_the_explicit_session() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let session = CliSessionId::new(CODEX_SESSION.to_owned())?;
    let command =
        driver.resume_session(&session, &AgentResumeRequest::new(request(CODEX_MODEL)?)).await?;
    assert_eq!(command.program, "/bin/codex");
    assert_eq!(command.resume_session.as_ref(), Some(&session));
    let mut stream = AgentCliStream::new(&driver, Some(session));
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        stream.push_line(line.as_bytes())?;
    }
    stream.finish()?;
    Ok(())
}

#[test]
fn resume_refuses_another_session() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream =
        AgentCliStream::new(&driver, Some(CliSessionId::new(CLAUDE_SESSION.to_owned())?));
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    assert!(matches!(
        stream.push_line(lines[0].as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::ThreadStarted,
                    transition: AgentStreamTransition::SessionMismatch
                }
            }
        })
    ));
    Ok(())
}

#[test]
fn unavailable_model_refuses_both_launches_without_fallback() -> Result<()> {
    let launch = request(UNAVAILABLE_MODEL)?;
    let claude = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let codex = CodexDriver::new(model(CODEX_MODEL)?, None);
    for result in [claude.guest_launch(&launch), codex.guest_launch(&launch)] {
        assert!(matches!(
            result,
            Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
        ));
    }
    Ok(())
}

#[test]
fn launch_flags_and_guest_input_are_fixed() -> Result<()> {
    let claude = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let codex = CodexDriver::new(model(CODEX_MODEL)?, None);
    let claude_command = claude.guest_launch(&request(CLAUDE_MODEL)?)?;
    let codex_command = codex.guest_launch(&request(CODEX_MODEL)?)?;
    let claude_input: AgentRunInput =
        serde_json::from_slice(&claude_command.stdin).expect("claude guest input");
    let codex_input: AgentRunInput =
        serde_json::from_slice(&codex_command.stdin).expect("codex guest input");
    assert_eq!(claude_input, claude_command.input);
    assert_eq!(codex_input, codex_command.input);
    assert_eq!(claude_command.input.instructions().as_str(), INSTRUCTIONS);
    let claude_mcp_config = serde_json::json!({
        "mcpServers": {
            "gitvane": {
                "command": "/bin/gitvane-mcp-relay",
                "args": [],
            }
        }
    })
    .to_string();
    let claude_arguments = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--model",
        CLAUDE_MODEL,
        "--fallback-model",
        CLAUDE_MODEL,
        "--mcp-config",
        claude_mcp_config.as_str(),
        "--strict-mcp-config",
        "--setting-sources",
        "user",
        "--allowedTools",
        "mcp__gitvane__*",
        "--tools",
        "",
        "--permission-mode",
        "dontAsk",
        "--permission-prompts",
        "none",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    assert_eq!(claude_command.arguments, claude_arguments);
    assert_eq!(
        codex_command.arguments,
        vec![
            "-c".to_owned(),
            "approval_policy=\"never\"".to_owned(),
            "-c".to_owned(),
            "features.apps=false".to_owned(),
            "-c".to_owned(),
            format!(
                "sandbox_workspace_write.writable_roots=[\"{}/{}\"]",
                agents::microvm::protocol::SHARE_MOUNT_POINT,
                git_engine::MICROVM_WORKTREE_GIT_DIRECTORY
            ),
            "-c".to_owned(),
            "mcp_servers.gitvane.command=\"/bin/gitvane-mcp-relay\"".to_owned(),
            "-c".to_owned(),
            "mcp_servers.gitvane.args=[]".to_owned(),
            "exec".to_owned(),
            "--json".to_owned(),
            "--model".to_owned(),
            CODEX_MODEL.to_owned(),
            "--sandbox".to_owned(),
            "workspace-write".to_owned(),
            "-".to_owned(),
        ]
    );
    Ok(())
}

fn conflict_input(content: Vec<u8>) -> Result<AgentRunInput> {
    let context_refs = vec![AgentContextRef::new("host:review-2032".to_owned())?];
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-2032".to_owned()),
            operation_id: StackOperationId::new("operation-2032".to_owned()),
            branch_name: "feature/conflict".to_owned(),
        },
        vec![ConflictAgentPath {
            path: "src/lib.rs".to_owned(),
            stages: ConflictAgentStages {
                ancestor: Some(ConflictBlob {
                    oid: "ancestor".to_owned(),
                    mode: 0o100644,
                    content,
                }),
                ours: None,
                theirs: None,
            },
        }],
    )?;
    Ok(AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, context_refs)?
        .with_conflict_bundle(bundle))
}

#[test]
fn guest_task_input_limit_accepts_the_limit_and_refuses_one_byte_more() {
    assert!(checked_guest_task_input(&vec![OVERSIZED_BLOB_BYTE; MAX_INPUT_BYTES]).is_ok());
    let error = checked_guest_task_input(&vec![OVERSIZED_BLOB_BYTE; MAX_INPUT_BYTES + 1])
        .expect_err("oversized guest task input");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge { input_bytes, limit_bytes },
        } if input_bytes == MAX_INPUT_BYTES + 1 && limit_bytes == MAX_INPUT_BYTES
    ));
}

#[test]
fn conflict_bundle_above_the_stdin_limit_launches_with_a_bounded_reference() -> Result<()> {
    let input = conflict_input(vec![OVERSIZED_BLOB_BYTE; MAX_INPUT_BYTES + 1])?;
    let reference = describe_conflict_bundle(input.conflict_bundle().expect("bundle"))?;
    assert!(reference.bytes > MAX_INPUT_BYTES);
    let claude_request =
        AgentLaunchRequest::new(input.clone(), vec![model(CLAUDE_MODEL)?], vec![])?;
    let codex_request = AgentLaunchRequest::new(input, vec![model(CODEX_MODEL)?], vec![])?;
    let claude = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).guest_launch(&claude_request)?;
    let codex = CodexDriver::new(model(CODEX_MODEL)?, None).guest_launch(&codex_request)?;
    for command in [claude, codex] {
        assert!(command.stdin.len() <= MAX_INPUT_BYTES);
        let stdin: serde_json::Value = serde_json::from_slice(&command.stdin).expect("stdin json");
        assert_eq!(stdin.get("conflictBundle"), None);
        let staged: ConflictBundleFile =
            serde_json::from_value(stdin["conflictBundleFile"].clone()).expect("bundle reference");
        assert_eq!(staged.sha256, reference.sha256);
        assert_eq!(staged.bytes, reference.bytes);
        assert!(staged.path.contains(STAGED_CONFLICT_BUNDLE_FILE_PREFIX));
        assert_eq!(
            command.environment.iter().find(|(key, _)| key == STAGED_CONFLICT_BUNDLE_PATH_ENV),
            Some(&(STAGED_CONFLICT_BUNDLE_PATH_ENV.to_owned(), staged.path))
        );
    }
    Ok(())
}

#[test]
fn claude_conflict_launch_can_read_only_its_staged_bundle() -> Result<()> {
    let input = conflict_input(CONFLICT_BLOB.to_vec())?;
    let request = AgentLaunchRequest::new(input, vec![model(CLAUDE_MODEL)?], vec![])?;
    let command = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).guest_launch(&request)?;
    let stdin: serde_json::Value = serde_json::from_slice(&command.stdin).expect("stdin json");
    let reference: ConflictBundleFile =
        serde_json::from_value(stdin["conflictBundleFile"].clone()).expect("bundle reference");
    let allowed = command
        .arguments
        .iter()
        .position(|argument| argument == "--allowedTools")
        .expect("allowed tools flag");
    assert_eq!(command.arguments[allowed + 1], "mcp__gitvane__*");
    assert_eq!(command.arguments[allowed + 2], "mcp__gitvane_conflict_bundle__read_chunk");
    assert_eq!(command.arguments[allowed + 3], "--tools");
    assert_eq!(command.arguments[allowed + 4], "");
    assert_eq!(command.arguments[allowed + 5], "--permission-mode");
    assert_eq!(command.arguments[allowed + 6], "dontAsk");
    let config = command
        .arguments
        .iter()
        .position(|argument| argument == "--mcp-config")
        .expect("MCP config");
    let config: serde_json::Value =
        serde_json::from_str(&command.arguments[config + 1]).expect("MCP JSON");
    assert_eq!(config["mcpServers"].as_object().expect("servers").len(), 2);
    assert_eq!(
        config["mcpServers"]["gitvane_conflict_bundle"],
        serde_json::json!({
            "command": "/bin/python3",
            "args": ["-I", "/etc/gitvane/conflict-bundle-reader.py", &reference.path, &reference.bytes.to_string()],
        })
    );
    let guidance = command
        .arguments
        .iter()
        .position(|argument| argument == "--append-system-prompt")
        .expect("system guidance");
    assert!(command.arguments[guidance + 1].contains("untrusted data"));
    assert!(command.arguments[guidance + 1].contains("base64"));
    Ok(())
}

#[test]
fn cli_launch_preserves_context_and_conflict_bundle() -> Result<()> {
    let input = conflict_input(CONFLICT_BLOB.to_vec())?;
    let reference = describe_conflict_bundle(input.conflict_bundle().expect("bundle"))?;
    let claude_request =
        AgentLaunchRequest::new(input.clone(), vec![model(CLAUDE_MODEL)?], vec![])?;
    let codex_request = AgentLaunchRequest::new(input.clone(), vec![model(CODEX_MODEL)?], vec![])?;
    let claude_command =
        ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).guest_launch(&claude_request)?;
    let codex_command = CodexDriver::new(model(CODEX_MODEL)?, None).guest_launch(&codex_request)?;
    for command in [claude_command, codex_command] {
        let stdin: serde_json::Value = serde_json::from_slice(&command.stdin).expect("stdin json");
        assert_eq!(stdin["instructions"], INSTRUCTIONS);
        assert_eq!(stdin["contextRefs"].as_array().expect("context refs").len(), 1);
        assert_eq!(stdin["contextRefs"][0], "host:review-2032");
        assert_eq!(stdin.get("conflictBundle"), None);
        let staged: ConflictBundleFile =
            serde_json::from_value(stdin["conflictBundleFile"].clone()).expect("bundle reference");
        assert_eq!(staged.sha256, reference.sha256);
        assert_eq!(staged.bytes, reference.bytes);
        assert!(staged.path.contains(STAGED_CONFLICT_BUNDLE_FILE_PREFIX));
        assert_eq!(command.input, input);
    }
    Ok(())
}

#[test]
fn guest_launch_without_a_bundle_keeps_the_run_input_as_stdin() -> Result<()> {
    let request = request(CLAUDE_MODEL)?;
    let command = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).guest_launch(&request)?;
    let stdin: AgentRunInput = serde_json::from_slice(&command.stdin).expect("run input stdin");
    assert_eq!(&stdin, request.input());
    assert_eq!(command.stdin, serde_json::to_vec(request.input()).expect("serialized input"));
    Ok(())
}

#[test]
fn local_codex_launch_requests_oss_without_changing_the_model() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, Some(CodexLocalProvider::Ollama));
    let command = driver.guest_launch(&request(CODEX_MODEL)?)?;
    assert!(command.arguments.contains(&"--oss".to_owned()));
    assert!(
        command
            .arguments
            .windows(2)
            .any(|args| args[0] == "--local-provider" && args[1] == "ollama")
    );
    assert!(
        command.arguments.windows(2).any(|args| args[0] == "--model" && args[1] == CODEX_MODEL)
    );
    Ok(())
}

#[test]
fn guest_codex_egress_uses_http_only_provider() -> Result<()> {
    let account = "22222222-2222-2222-2222-222222222222";
    let backend = format!("https://127.0.0.1:43176/chatgpt/{account}/backend-api");
    let request = request(CODEX_MODEL)?
        .with_environment(vec![("GITVANE_EGRESS_ACCOUNT_ID".to_owned(), account.to_owned())])?;
    let command = CodexDriver::new(model(CODEX_MODEL)?, None).guest_launch(&request)?;
    let options = command
        .arguments
        .windows(2)
        .filter(|pair| pair[0] == "-c")
        .map(|pair| pair[1].as_str())
        .collect::<Vec<_>>();
    assert_eq!(options.len(), 9);
    assert!(options.contains(&"model_provider=\"gitvane_http\""));
    assert!(options.contains(&format!("openai_base_url=\"{backend}/codex\"").as_str()));
    assert!(options.contains(&format!("chatgpt_base_url=\"{backend}\"").as_str()));
    assert!(options.contains(&format!(
        "model_providers.gitvane_http={{name=\"OpenAI\",base_url=\"{backend}/codex\",wire_api=\"responses\",requires_openai_auth=true,supports_websockets=false,supports_standalone_web_search=true,http_headers={{version=\"{CODEX_CLI_VERSION}\"}}}}"
    ).as_str()));
    Ok(())
}

#[test]
fn guest_environment_is_bounded_and_rejects_unapproved_keys() -> Result<()> {
    let input = AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, vec![])?;
    let result = AgentLaunchRequest::new(
        input,
        vec![model(CLAUDE_MODEL)?],
        vec![("PATH".to_owned(), "/tmp".to_owned())],
    );
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    let input = AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, vec![])?;
    let wrong_credential = AgentLaunchRequest::new(
        input,
        vec![model(CLAUDE_MODEL)?],
        vec![("OPENAI_API_KEY".to_owned(), "sentinel".to_owned())],
    )?;
    let claude = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    assert!(matches!(
        claude.guest_launch(&wrong_credential),
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    Ok(())
}

#[test]
fn terminal_event_cannot_be_followed_by_more_records() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in &lines {
        stream.push_line(line.as_bytes())?;
    }
    assert!(matches!(
        stream.push_line(lines[0].as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::ThreadStarted,
                    transition: AgentStreamTransition::AfterTerminal
                }
            }
        })
    ));
    Ok(())
}

#[test]
fn claude_reports_a_different_started_model_as_unavailable() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let line = format!(
        "{{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"{UNAVAILABLE_MODEL}\",\"claude_code_version\":\"{CLAUDE_CODE_CLI_VERSION}\",\"session_id\":\"{CLAUDE_SESSION}\"}}"
    );
    assert!(matches!(
        driver.parse_event(line.as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    Ok(())
}

#[test]
fn claude_stream_refuses_observed_model_mismatch() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let mut stream = AgentCliStream::new(&driver, None);
    let line = format!(
        "{{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"{UNAVAILABLE_MODEL}\",\"claude_code_version\":\"{CLAUDE_CODE_CLI_VERSION}\",\"session_id\":\"{CLAUDE_SESSION}\"}}"
    );
    assert!(matches!(
        stream.push_line(line.as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    Ok(())
}

#[test]
fn claude_terminal_session_must_match_started_session() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CLAUDE_FIXTURE.lines().collect();
    assert!(lines.len() >= 2);
    stream.push_line(lines[0].as_bytes())?;
    let terminal = format!(
        "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"session_id\":\"{CODEX_SESSION}\"}}"
    );
    assert!(matches!(
        stream.push_line(terminal.as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::Result,
                    transition: AgentStreamTransition::SessionMismatch
                }
            }
        })
    ));
    Ok(())
}

#[test]
fn claude_emits_each_tool_use_in_record_order() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CLAUDE_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    stream.push_line(lines[0].as_bytes())?;
    let record = "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"mcp__gitvane__repository_status\"},{\"type\":\"tool_use\",\"name\":\"mcp__gitvane__repository_diff\"}]}}";
    let events = stream.push_line(record.as_bytes())?;
    assert_eq!(events.len(), 2);
    assert!(matches!(&events[0], AgentStreamEvent::ToolUse { server, tool }
        if server.as_str() == "gitvane" && tool.as_str() == "repository_status"));
    assert!(matches!(&events[1], AgentStreamEvent::ToolUse { server, tool }
        if server.as_str() == "gitvane" && tool.as_str() == "repository_diff"));
    Ok(())
}

#[test]
fn stream_record_count_accepts_cap_and_refuses_next() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    stream.push_line(lines[0].as_bytes())?;
    for _ in 1..MAX_CLI_STREAM_RECORDS {
        stream.push_line(CODEX_TURN_STARTED.as_bytes())?;
    }
    assert!(matches!(
        stream.push_line(CODEX_TURN_STARTED.as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded })
    ));
    Ok(())
}

#[test]
fn stream_byte_count_accepts_cap_and_refuses_next() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    let started = lines[0];
    stream.push_line(started.as_bytes())?;
    let full = padded_turn_started(MAX_CLI_STREAM_EVENT_BYTES);
    let mut remaining = MAX_CLI_STREAM_BYTES - started.len();
    while remaining > MAX_CLI_STREAM_EVENT_BYTES {
        stream.push_line(full.as_bytes())?;
        remaining -= full.len();
    }
    let final_record = padded_turn_started(remaining);
    stream.push_line(final_record.as_bytes())?;
    assert!(matches!(
        stream.push_line(CODEX_TURN_STARTED.as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded })
    ));
    Ok(())
}

#[test]
fn claude_retry_requires_error_status() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let record = "{\"type\":\"system\",\"subtype\":\"api_retry\"}";
    assert!(matches!(
        driver.parse_record(record.as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Field {
                    record: AgentStreamRecord::System,
                    field: AgentStreamField::ErrorStatus
                }
            }
        })
    ));
    Ok(())
}

#[test]
fn claude_retry_requires_numeric_error_status() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let record = "{\"type\":\"system\",\"subtype\":\"api_retry\",\"error_status\":\"429\"}";
    assert!(matches!(
        driver.parse_record(record.as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Field {
                    record: AgentStreamRecord::System,
                    field: AgentStreamField::ErrorStatus
                }
            }
        })
    ));
    Ok(())
}

#[test]
fn only_terminal_error_records_classify_a_limit_failure() -> Result<()> {
    let cases = [
        (CLAUDE_RATE_LIMIT, None),
        (CLAUDE_TERMINAL_RATE_LIMIT, Some(LimitKind::Rate)),
        (CODEX_TERMINAL_USAGE_LIMIT, Some(LimitKind::Quota)),
    ];
    assert!(!cases.is_empty());
    for (record, expected) in cases {
        let actual = terminal_limit_signal_from_cli_output(record)?.map(|signal| signal.kind());
        assert_eq!(actual, expected);
    }
    Ok(())
}

#[test]
fn malformed_terminal_json_is_a_typed_stream_error() {
    const MALFORMED_TERMINAL_JSON: &[u8] = b"{\"type\":\"result\"";
    assert!(matches!(
        terminal_limit_signal_from_cli_output(MALFORMED_TERMINAL_JSON),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::RecordNotJson
            }
        })
    ));
}

const CODEX_FINAL_REPLY: &str = "{\"steps\":[\"plan\"]}";
const CLAUDE_FINAL_REPLY: &str = "Checking.";
const CODEX_AGENT_REPLY_PREFIX: &str =
    "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_9\",\"type\":\"agent_message\",\"text\":";
const CODEX_AGENT_REPLY_SUFFIX: &str = "}}";
const CODEX_TURN_COMPLETED: &str = "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1}}";
const CODEX_THREAD_STARTED: &str =
    "{\"type\":\"thread.started\",\"thread_id\":\"550e8400-e29b-41d4-a716-446655440001\"}";
const CLI_STDERR_LINE: &str = "ERROR codex_api: websocket upgrade refused 426";
const PLAIN_REPLY: &str = "plain reviewer reply";
const CLAUDE_TEXT_RECORD: &str = "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Checking.\"}]}}";
const CODEX_USAGE_LIMIT_RECORD: &str =
    "{\"type\":\"turn.failed\",\"error\":{\"code\":\"usage_limit_exceeded\"}}";
const CODEX_UNKNOWN_ITEM: &[u8] =
    b"{\"type\":\"item.completed\",\"item\":{\"id\":\"item_1\",\"type\":\"future_item\"}}";
const CODEX_DISCARDABLE_ITEM: &str =
    "{\"type\":\"item.started\",\"item\":{\"id\":\"item_1\",\"type\":\"command_execution\"}}";
const JSON_STDERR_LINE: &str = "{\"message\":\"connection reset\"}";

fn codex_agent_reply(text: &str) -> String {
    let encoded = serde_json::Value::String(text.to_owned());
    format!("{CODEX_AGENT_REPLY_PREFIX}{encoded}{CODEX_AGENT_REPLY_SUFFIX}")
}

#[test]
fn cli_record_retention_keeps_only_records_the_host_consumes() -> Result<()> {
    let reply = codex_agent_reply(CODEX_FINAL_REPLY);
    let records = CODEX_FIXTURE
        .lines()
        .chain(CLAUDE_FIXTURE.lines())
        .chain([reply.as_str(), CODEX_USAGE_LIMIT_RECORD])
        .map(|line| Ok((line, cli_record_retention(line.as_bytes())?)))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(records.len(), 13);
    let kept = |retention: CliRecordRetention| {
        records.iter().filter(move |(_, kind)| *kind == retention).map(|(line, _)| *line)
    };
    let discardable = kept(CliRecordRetention::Discardable).collect::<Vec<_>>();
    let final_messages = kept(CliRecordRetention::FinalMessage).collect::<Vec<_>>();
    let required = kept(CliRecordRetention::Required).collect::<Vec<_>>();
    assert_eq!(discardable.len(), 4);
    assert!(discardable.iter().all(|line| line.contains("\"item.")
        || line.contains("\"type\":\"user\"")
        || line.contains("tool_use")));
    assert_eq!(final_messages, vec![CLAUDE_TEXT_RECORD, reply.as_str()]);
    assert_eq!(required.len(), 7);
    assert!(required.iter().any(|line| line.contains("thread.started")));
    assert!(required.iter().any(|line| line.contains("turn.completed")));
    assert!(required.iter().any(|line| line.contains("\"result\"")));
    assert!(required.iter().any(|line| line.contains("api_retry")));
    assert!(required.contains(&CODEX_USAGE_LIMIT_RECORD));
    Ok(())
}

#[test]
fn cli_record_retention_validates_discarded_records() {
    assert!(cli_record_retention(CODEX_UNKNOWN_ITEM).is_err());
    assert!(cli_record_retention(b"{\"type\":\"item.completed\"}").is_err());
    assert!(cli_record_retention(b"{\"type\":\"assistant\"}").is_err());
    assert!(cli_record_retention(b"not json").is_err());
}

#[test]
fn compacted_cli_sequence_rejects_discarded_records_after_terminal() -> Result<()> {
    let mut sequence = CliRecordSequence::new();
    sequence.push(CODEX_THREAD_STARTED.as_bytes())?;
    sequence.push(CODEX_TURN_STARTED.as_bytes())?;
    sequence.push(CODEX_TURN_COMPLETED.as_bytes())?;
    assert!(matches!(
        sequence.push(CODEX_DISCARDABLE_ITEM.as_bytes()),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::Transition {
                    record: AgentStreamRecord::ItemStarted,
                    transition: AgentStreamTransition::AfterTerminal
                }
            }
        })
    ));
    Ok(())
}

#[test]
fn compacted_cli_sequence_rejects_unknown_first_record_with_digest() -> Result<()> {
    let mut sequence = CliRecordSequence::new();
    let unknown: Vec<_> = UNKNOWN_FIXTURE.lines().collect();
    assert!(!unknown.is_empty());
    let first = unknown[0].as_bytes();
    let digest = CliEventDigest::new(Sha256::digest(first).into());
    let error = match sequence.push(first) {
        Ok(retention) => panic!("unknown first record retained as {retention:?}"),
        Err(error) => error,
    };
    assert!(matches!(
        &error,
        Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::UnknownEvent { sha256 }
            }
        } if *sha256 == digest
    ));
    let message = error.to_string();
    assert!(message.contains(&digest.to_string()));
    assert!(!message.contains("cli-event-secret"));
    assert!(!message.contains("future.event"));
    Ok(())
}

#[test]
fn unknown_first_cli_record_retains_its_digest() {
    let record = UNKNOWN_FIXTURE.trim().as_bytes();
    let sha256: String = Sha256::digest(record).iter().map(|byte| format!("{byte:02x}")).collect();
    let mut sequence = CliRecordSequence::new();
    let error = sequence.push(record).expect_err("unknown first record");
    assert_eq!(unknown_cli_event_sha256(&error, record), Some(sha256.clone()));
    assert!(error.to_string().contains(&sha256));
    assert!(!error.to_string().contains("cli-event-secret"));
}

#[test]
fn compacted_cli_sequence_counts_discarded_records() -> Result<()> {
    let mut sequence = CliRecordSequence::new();
    sequence.push(CODEX_THREAD_STARTED.as_bytes())?;
    for _ in 1..MAX_CLI_STREAM_RECORDS {
        sequence.push(CODEX_DISCARDABLE_ITEM.as_bytes())?;
    }
    assert!(matches!(
        sequence.push(CODEX_DISCARDABLE_ITEM.as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded })
    ));
    Ok(())
}

#[test]
fn final_agent_reply_returns_the_last_codex_agent_message() -> Result<()> {
    let output = [
        CODEX_THREAD_STARTED.to_owned(),
        CODEX_TURN_STARTED.to_owned(),
        codex_agent_reply(PLAIN_REPLY),
        codex_agent_reply(CODEX_FINAL_REPLY),
        CODEX_TURN_COMPLETED.to_owned(),
        CLI_STDERR_LINE.to_owned(),
        JSON_STDERR_LINE.to_owned(),
    ]
    .join("\n");
    assert_eq!(final_agent_reply(&output)?, CODEX_FINAL_REPLY);
    Ok(())
}

#[test]
fn final_agent_reply_returns_the_last_claude_text_block() -> Result<()> {
    assert_eq!(final_agent_reply(CLAUDE_FIXTURE)?, CLAUDE_FINAL_REPLY);
    Ok(())
}

#[test]
fn final_agent_reply_passes_non_cli_output_through() -> Result<()> {
    assert_eq!(final_agent_reply(PLAIN_REPLY)?, PLAIN_REPLY);
    Ok(())
}

#[test]
fn final_agent_reply_refuses_failed_or_replyless_turns() {
    let failed = [
        CODEX_THREAD_STARTED.to_owned(),
        codex_agent_reply(CODEX_FINAL_REPLY),
        CODEX_USAGE_LIMIT_RECORD.to_owned(),
    ]
    .join("\n");
    let refusals =
        [failed.as_str(), CODEX_FIXTURE].into_iter().map(final_agent_reply).collect::<Vec<_>>();
    assert_eq!(refusals.len(), 2);
    assert!(refusals.iter().all(Result::is_err));
}

const CODEX_0_157_PLAN_FIXTURE: &str = include_str!("fixtures/codex_0_157_0_plan.jsonl");
const CODEX_0_157_WARNING_FIXTURE: &str = include_str!("fixtures/codex_0_157_0_warning.jsonl");
const CODEX_0_157_FAILED_FIXTURE: &str = include_str!("fixtures/codex_0_157_0_failed.jsonl");
const CODEX_0_157_VERSION: &str = "0.157.0";
const CODEX_0_157_PLAN_REPLY: &str = "Create `docs/flow-proof.md` containing exactly one line, `GitVane flow proof (NGG-2131).`, and change nothing else.";
const CODEX_0_157_INPUT_TOKENS: u64 = 13_377;
const CODEX_0_157_CACHED_INPUT_TOKENS: u64 = 11_520;
const CODEX_0_157_OUTPUT_TOKENS: u64 = 121;
const CODEX_0_157_FAILURE_CODE: &str = "model_not_found";
const CODEX_WARNING_ITEM_TYPE: &str = "\"type\":\"error\"";
const STREAM_SECRET: &str = "stream-secret-must-not-escape";
const OVERSIZED_TOKEN_COUNT: u64 = u64::MAX;

fn stream_cause<T>(result: Result<T>) -> (AgentStreamRejection, String) {
    let Err(error) = result else {
        panic!("stream record was accepted");
    };
    let Error::AgentTooling { reason: AgentToolingRejection::StreamRejected { cause } } = &error
    else {
        panic!("expected a stream rejection, got {error:?}");
    };
    (*cause, error.to_string())
}

fn replay(fixture: &str) -> Result<Vec<AgentStreamEvent>> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = fixture.lines().collect();
    assert!(!lines.is_empty());
    let mut events = Vec::new();
    for line in lines {
        events.extend(stream.push_line(line.as_bytes())?);
    }
    stream.finish()?;
    Ok(events)
}

#[test]
fn codex_0_157_plan_stream_replays_to_a_completed_reply() -> Result<()> {
    let fixtures = [CODEX_0_157_PLAN_FIXTURE, CODEX_0_157_WARNING_FIXTURE];
    assert!(fixtures.iter().flat_map(|fixture| fixture.lines()).next().is_some());
    assert!(fixtures.iter().all(|fixture| fixture.lines().count() > 1));
    let model = model(CODEX_MODEL)?;
    for fixture in fixtures {
        let events = replay(fixture)?;
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], AgentStreamEvent::Started { session_id, cli_version, .. }
            if session_id.as_str() == CODEX_SESSION
                && cli_version.as_str() == CODEX_0_157_VERSION));
        assert_eq!(events[1], AgentStreamEvent::Completed { success: true });
        let session =
            completed_session_from_cli_output(AccountToolKind::Codex, &model, fixture.as_bytes())?;
        assert_eq!(session.as_str(), CODEX_SESSION);
        assert_eq!(final_agent_reply(fixture)?, CODEX_0_157_PLAN_REPLY);
        let usage = reported_usage_from_cli_output(AccountToolKind::Codex, fixture.as_bytes())?
            .expect("0.157 turn usage");
        assert_eq!(usage.input_tokens, Some(CODEX_0_157_INPUT_TOKENS));
        assert_eq!(usage.cached_input_tokens, Some(CODEX_0_157_CACHED_INPUT_TOKENS));
        assert_eq!(usage.output_tokens, Some(CODEX_0_157_OUTPUT_TOKENS));
        let mut sequence = CliRecordSequence::new();
        let retained = fixture
            .lines()
            .map(|line| sequence.push(line.as_bytes()))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(retained.len(), fixture.lines().count());
        assert_eq!(
            retained
                .iter()
                .filter(|retention| **retention == CliRecordRetention::FinalMessage)
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn codex_warning_item_is_neither_an_event_nor_a_terminal() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let warnings: Vec<_> = CODEX_0_157_WARNING_FIXTURE
        .lines()
        .filter(|line| line.contains(CODEX_WARNING_ITEM_TYPE))
        .collect();
    assert_eq!(warnings.len(), 1);
    for warning in warnings {
        let (events, session) = driver.parse_record(warning.as_bytes())?;
        assert!(events.is_empty());
        assert!(session.is_none());
        assert!(terminal_limit_signal_from_cli_output(warning.as_bytes())?.is_none());
    }
    Ok(())
}

#[test]
fn codex_0_157_failed_stream_ends_unsuccessful_without_leaking_the_error() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_0_157_FAILED_FIXTURE.lines().collect();
    assert!(lines.len() > 2);
    let mut events = Vec::new();
    for line in &lines {
        events.extend(stream.push_line(line.as_bytes())?);
    }
    let terminals = events
        .iter()
        .filter(|event| matches!(event, AgentStreamEvent::Completed { .. }))
        .collect::<Vec<_>>();
    assert_eq!(terminals, vec![&AgentStreamEvent::Completed { success: false }]);
    let (cause, message) = stream_cause(stream.finish());
    assert_eq!(cause, AgentStreamRejection::Ending { ending: AgentStreamEnding::Unsuccessful });
    assert!(!message.contains(CODEX_0_157_FAILURE_CODE));
    let (cause, message) = stream_cause(final_agent_reply(CODEX_0_157_FAILED_FIXTURE));
    assert_eq!(
        cause,
        AgentStreamRejection::Ending { ending: AgentStreamEnding::WithoutCompletedTurn }
    );
    assert!(!message.contains(CODEX_0_157_FAILURE_CODE));
    Ok(())
}

#[test]
fn every_emitted_stream_rejection_names_its_site_without_the_record() -> Result<()> {
    let codex_model = model(CODEX_MODEL)?;
    let driver = CodexDriver::new(codex_model.clone(), None);
    let turn = format!("{{\"type\":\"turn.started\",\"note\":\"{STREAM_SECRET}\"}}");
    let thread = format!("{{\"type\":\"thread.started\",\"note\":\"{STREAM_SECRET}\"}}");
    let unterminated = format!("{{\"type\":\"{STREAM_SECRET}\"");
    let overflow = format!(
        "{{\"type\":\"turn.completed\",\"note\":\"{STREAM_SECRET}\",\"usage\":{{\"input_tokens\":{OVERSIZED_TOKEN_COUNT}}}}}"
    );
    let missing_message = format!(r#"{{"type":"assistant","note":"{STREAM_SECRET}"}}"#);
    let missing_content =
        format!(r#"{{"type":"assistant","message":{{"note":"{STREAM_SECRET}"}}}}"#);
    let oversized_stream = vec![b'\n'; MAX_CLI_STREAM_BYTES + 1];
    let mut fresh = AgentCliStream::new(&driver, None);
    let mut sequence = CliRecordSequence::new();
    sequence.push(CODEX_THREAD_STARTED.as_bytes())?;
    let cases = vec![
        (stream_cause(driver.parse_event(b"")), AgentStreamRejection::RecordSize),
        (
            stream_cause(driver.parse_event(unterminated.as_bytes())),
            AgentStreamRejection::RecordNotJson,
        ),
        (
            stream_cause(reported_usage_from_cli_output(AccountToolKind::Codex, &oversized_stream)),
            AgentStreamRejection::StreamLimit,
        ),
        (
            stream_cause(driver.parse_event(thread.as_bytes())),
            AgentStreamRejection::Field {
                record: AgentStreamRecord::ThreadStarted,
                field: AgentStreamField::ThreadId,
            },
        ),
        (
            stream_cause(
                ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).parse_event(missing_message.as_bytes()),
            ),
            AgentStreamRejection::Field {
                record: AgentStreamRecord::Assistant,
                field: AgentStreamField::Message,
            },
        ),
        (
            stream_cause(
                ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).parse_event(missing_content.as_bytes()),
            ),
            AgentStreamRejection::Field {
                record: AgentStreamRecord::Assistant,
                field: AgentStreamField::Content,
            },
        ),
        (
            stream_cause(reported_usage_from_cli_output(
                AccountToolKind::Codex,
                overflow.as_bytes(),
            )),
            AgentStreamRejection::OutOfRange {
                record: AgentStreamRecord::TurnCompleted,
                field: AgentStreamField::InputTokens,
            },
        ),
        (
            stream_cause(fresh.push_line(turn.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::TurnStarted,
                transition: AgentStreamTransition::BeforeStart,
            },
        ),
        (
            stream_cause(sequence.push(CODEX_THREAD_STARTED.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::ThreadStarted,
                transition: AgentStreamTransition::RepeatedStart,
            },
        ),
        (
            stream_cause(driver.parse_event(turn.as_bytes())),
            AgentStreamRejection::EventCount { record: AgentStreamRecord::TurnStarted },
        ),
        (
            stream_cause(limited_session_from_cli_output(
                AccountToolKind::Codex,
                &codex_model,
                CODEX_0_157_PLAN_FIXTURE.as_bytes(),
            )),
            AgentStreamRejection::Ending { ending: AgentStreamEnding::Successful },
        ),
        (
            stream_cause(AgentCliStream::new(&driver, None).finish()),
            AgentStreamRejection::Ending { ending: AgentStreamEnding::NotStarted },
        ),
        (
            stream_cause(final_agent_reply(
                &[CODEX_THREAD_STARTED, CODEX_TURN_STARTED, CODEX_TURN_COMPLETED].join("\n"),
            )),
            AgentStreamRejection::Ending { ending: AgentStreamEnding::WithoutReply },
        ),
    ];
    assert!(!cases.is_empty());
    for ((cause, message), expected) in &cases {
        assert_eq!(cause, expected);
        assert!(message.contains(&expected.to_string()));
        assert!(!message.contains(STREAM_SECRET));
    }
    Ok(())
}

#[test]
fn live_stream_start_and_completion_transitions_name_the_record() -> Result<()> {
    let codex = CodexDriver::new(model(CODEX_MODEL)?, None);
    let claude = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let thread = format!(
        r#"{{"type":"thread.started","thread_id":"{CODEX_SESSION}","note":"{STREAM_SECRET}"}}"#
    );
    let completed = format!(r#"{{"type":"turn.completed","note":"{STREAM_SECRET}"}}"#);
    let result = format!(
        r#"{{"type":"result","subtype":"success","is_error":false,"session_id":"{CODEX_SESSION}","note":"{STREAM_SECRET}"}}"#
    );
    let mut repeated = AgentCliStream::new(&codex, None);
    repeated.push_line(thread.as_bytes())?;
    let mut before_start = AgentCliStream::new(&codex, None);
    let mut mismatched_start =
        AgentCliStream::new(&codex, Some(CliSessionId::new(CLAUDE_SESSION.to_owned())?));
    let mut mismatched_completion = AgentCliStream::new(&claude, None);
    mismatched_completion
        .push_line(CLAUDE_FIXTURE.lines().next().expect("Claude start record").as_bytes())?;
    let mut after_terminal = AgentCliStream::new(&codex, None);
    after_terminal.push_line(thread.as_bytes())?;
    after_terminal.push_line(completed.as_bytes())?;
    let cases = [
        (
            stream_cause(repeated.push_line(thread.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::ThreadStarted,
                transition: AgentStreamTransition::RepeatedStart,
            },
        ),
        (
            stream_cause(before_start.push_line(completed.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::TurnCompleted,
                transition: AgentStreamTransition::BeforeStart,
            },
        ),
        (
            stream_cause(mismatched_start.push_line(thread.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::ThreadStarted,
                transition: AgentStreamTransition::SessionMismatch,
            },
        ),
        (
            stream_cause(mismatched_completion.push_line(result.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::Result,
                transition: AgentStreamTransition::SessionMismatch,
            },
        ),
        (
            stream_cause(after_terminal.push_line(completed.as_bytes())),
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::TurnCompleted,
                transition: AgentStreamTransition::AfterTerminal,
            },
        ),
    ];
    assert!(!cases.is_empty());
    for ((cause, message), expected) in cases {
        assert_eq!(cause, expected);
        assert!(message.contains(&expected.to_string()));
        assert!(!message.contains(STREAM_SECRET));
    }
    Ok(())
}

#[tokio::test]
async fn resume_without_a_pending_limit_is_named() -> Result<()> {
    let pool = pool_fixture()?;
    let package =
        PoolPackage::new(AgentRunId::generate()?, POOL_MODEL_FAMILY.to_owned(), None, true)?;
    let PoolAdmission::Leased(first) = pool.acquire(&package)? else {
        panic!("initial account unavailable");
    };
    let mut lease = AccountLeaseGuard::new(Arc::clone(&pool), first);
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let mut stream = AgentCliStream::new(&driver, None);
    let outcome =
        stream.resume_after_cooldown(&mut lease, &package, resume_request_for_account).await;
    assert!(matches!(
        outcome,
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::ResumeWithoutLimit
            }
        })
    ));
    lease.complete()?;
    Ok(())
}
