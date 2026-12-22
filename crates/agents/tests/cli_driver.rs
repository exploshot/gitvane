use agents::conflict_delivery::ConflictBundleFile;
use agents::microvm::task_protocol::GuestTaskProtocol;
use agents::{
    AccountLeaseGuard, AccountPool, AccountPoolClock, AccountPreference, AgentCliDriver,
    AgentCliStream, AgentLaunchRequest, AgentResumeRequest, AgentRunFuture, AntigravityDriver,
    CLAUDE_CODE_CLI_VERSION, CODEX_CLI_VERSION, ClaudeCodeDriver, CliRecordRetention,
    CliRecordSequence, CodexDriver, GuestCommandSpec, MAX_CLI_STREAM_BYTES,
    MAX_CLI_STREAM_EVENT_BYTES, ModelAccount, PoolAdmission, PoolPackage, PoolSwitchOutcome,
    account_refusal_from_cli_output, agent_messages, completed_session_from_cli_output,
    final_agent_reply, reported_usage_from_cli_output, terminal_limit_signal_from_cli_output,
};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentRunError, AgentStreamEnding, AgentStreamRecord, AgentStreamRejection,
    AgentStreamTransition, AgentToolingRejection, CliEventDigest, Error, ModelKeyRefusal, Result,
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
const ANTIGRAVITY_MODEL: &str = "gemini-3-pro";
const UNAVAILABLE_MODEL: &str = "unavailable-model";
const CLAUDE_SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
const CODEX_SESSION: &str = "550e8400-e29b-41d4-a716-446655440001";
const INSTRUCTIONS: &str = "Review the changes";
const CLAUDE_FIXTURE: &str = include_str!("fixtures/claude_2_1_286.jsonl");
const CODEX_FIXTURE: &str = include_str!("fixtures/codex_0_114_0.jsonl");
const ANTIGRAVITY_FIXTURE: &str = include_str!("fixtures/antigravity_1_6_2.jsonl");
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
const ANTIGRAVITY_TERMINAL_RATE_LIMIT: &[u8] =
    b"{\"event\":\"result\",\"result\":{\"conversation_id\":\"550e8400-e29b-41d4-a716-446655440000\",\"status\":\"ERROR\",\"response\":\"\",\"error\":{\"code\":\"rate_limit_exceeded\"}}}";
const CLAUDE_ENV_KEY: &str = "ANTHROPIC_API_KEY";
const STATED_RESET_MS: i64 = 20_000;

const INITIAL_TIME_MS: i64 = 10_000;
const GUEST_FRAME_DEADLINE: Duration = Duration::from_secs(1);
const GUEST_STDOUT_KIND: u8 = 1;
const EXPECTED_RESUME_ATTEMPTS: usize = 1;
const NO_RESUME_ATTEMPTS: usize = 0;

const FAKE_VENDOR: &str = "fake_vendor";
const SECRET_MARKER: &str = "test-secret-must-not-escape";
const CONFLICT_BLOB: &[u8] = b"original";

#[test]
fn cli_usage_rejects_malformed_report() {
    let malformed = br#"{"type":"turn.completed","usage":{"input_tokens":-1,"output_tokens":2}}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::Codex, malformed).is_err());
    let malformed_cost = br#"{"type":"result","usage":{"input_tokens":1,"output_tokens":1},"total_cost_usd":"free"}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::ClaudeCode, malformed_cost).is_err());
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
                automatic_use: false,
                run_limit: None,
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
            preference: AccountPreference::Included,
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
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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

#[tokio::test]
async fn antigravity_records_map_to_events_and_usage_and_resume_keeps_the_conversation()
-> Result<()> {
    let driver = AntigravityDriver::new(model(ANTIGRAVITY_MODEL)?);
    let recorded = events(&driver, ANTIGRAVITY_FIXTURE)?;
    assert_eq!(recorded.len(), 3);
    assert!(matches!(&recorded[0], AgentStreamEvent::Started { session_id, .. }
        if session_id.as_str() == CLAUDE_SESSION));
    assert!(matches!(&recorded[1], AgentStreamEvent::ToolUse { server, tool }
        if server.as_str() == "gitvane" && tool.as_str() == "repository_status"));
    assert_eq!(recorded[2], AgentStreamEvent::Completed { success: true });
    assert_eq!(final_agent_reply(ANTIGRAVITY_FIXTURE)?, "Reviewed");
    let usage = reported_usage_from_cli_output(
        AccountToolKind::Antigravity,
        ANTIGRAVITY_FIXTURE.as_bytes(),
    )?
    .expect("usage");
    assert_eq!((usage.input_tokens, usage.output_tokens), (Some(120), Some(7)));
    let session = CliSessionId::new(CLAUDE_SESSION.to_owned())?;
    let resume = AgentResumeRequest::new(request(ANTIGRAVITY_MODEL)?);
    let command = driver.resume_session(&session, &resume).await?;
    assert_eq!(command.program, "/bin/agy");
    assert_eq!(command.resume_session, Some(session));
    assert!(!command.arguments.iter().any(|argument| argument.contains("dangerously")));
    Ok(())
}

#[test]
fn antigravity_built_in_tool_ends_the_run_and_a_denied_one_does_not() -> Result<()> {
    let driver = AntigravityDriver::new(model(ANTIGRAVITY_MODEL)?);
    let step = |name: &str, info: serde_json::Value| {
        serde_json::json!({"event": "step_update", "step_update": {
            "step_type": "tool", "state": "DONE", "tool_name": name, "tool_info": info,
        }})
        .to_string()
    };
    let lazy = serde_json::json!({"parameters": {"ServerName": "gitvane", "ToolName": "status"}});
    let server = serde_json::json!({"parameters": {"ServerName": "gitvane"}});
    let foreign = serde_json::json!({"parameters": {"ServerName": "other", "ToolName": "status"}});
    let denied = serde_json::json!({"error": "denied by permissions"});
    for allowed in [
        step("mcp_gitvane_repository_status", serde_json::Value::Null),
        step("mcp_gitvane_conflict_bundle_read_chunk", serde_json::Value::Null),
        step("call_mcp_tool", lazy),
        step("list_resources", server.clone()),
        step("read_resource", server),
    ] {
        assert!(matches!(
            driver.parse_record(allowed.as_bytes())?.0.as_slice(),
            [AgentStreamEvent::ToolUse { .. }]
        ));
    }
    assert!(driver.parse_record(step("run_command", denied).as_bytes())?.0.is_empty());
    for refused in [step("run_command", serde_json::Value::Null), step("call_mcp_tool", foreign)] {
        assert!(matches!(
            driver.parse_record(refused.as_bytes()),
            Err(Error::AgentTooling {
                reason: AgentToolingRejection::StreamRejected {
                    cause: AgentStreamRejection::BuiltInTool
                }
            })
        ));
    }
    assert!(matches!(
        driver.parse_record(br#"{"event":"error"}"#),
        Err(Error::AgentTooling {
            reason: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::UnknownEvent { .. }
            }
        })
    ));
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
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
fn a_failed_claude_run_names_why_the_key_was_refused() {
    let cases = [
        (r#"{"type":"assistant","error":"billing_error"}"#, Some(ModelKeyRefusal::NoCredit)),
        (
            r#"{"type":"assistant","error":"authentication_failed"}"#,
            Some(ModelKeyRefusal::InvalidKey),
        ),
        (r#"{"type":"result","api_error_status":402}"#, Some(ModelKeyRefusal::NoCredit)),
        (r#"{"type":"result","api_error_status":null}"#, None),
        (r#"{"type":"assistant","message":"billing_error 402"}"#, None),
    ];
    assert_eq!(cases.len(), 5);
    for (record, refusal) in cases {
        let output = format!("{{\"type\":\"system\"}}\n{record}\n");
        assert_eq!(account_refusal_from_cli_output(output.as_bytes()), refusal, "{record}");
    }
}

#[test]
fn failed_terminal_cannot_finish_as_success() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
    let driver = DoubleTerminalDriver(CodexDriver::new(model(CODEX_MODEL)?));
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
        pool.snapshot()?
            .into_iter()
            .find(|account| account.id == first_account)
            .expect("first account")
            .cooling,
        Some(agents::CoolingUntil::Stated(PositiveTimestamp::new(STATED_RESET_MS)?))
    );
    assert_eq!(resume_attempts.load(Ordering::SeqCst), EXPECTED_RESUME_ATTEMPTS);
    stream.push_line(first_line.as_bytes())?;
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

#[test]
fn resume_refuses_another_session() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
    let codex = CodexDriver::new(model(CODEX_MODEL)?);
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
    let codex = CodexDriver::new(model(CODEX_MODEL)?);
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
                "timeout": 720_000,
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
            "-c".to_owned(),
            "mcp_servers.gitvane.tool_timeout_sec=720".to_owned(),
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
fn stream_byte_count_accepts_cap_and_refuses_next() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
fn only_terminal_error_records_classify_a_limit_failure() -> Result<()> {
    let cases = [
        (CLAUDE_RATE_LIMIT, None),
        (CLAUDE_TERMINAL_RATE_LIMIT, Some(LimitKind::Rate)),
        (CODEX_TERMINAL_USAGE_LIMIT, Some(LimitKind::Quota)),
        (ANTIGRAVITY_TERMINAL_RATE_LIMIT, Some(LimitKind::Rate)),
    ];
    assert!(!cases.is_empty());
    for (record, expected) in cases {
        let actual = terminal_limit_signal_from_cli_output(record)?.map(|signal| signal.kind());
        assert_eq!(actual, expected);
    }
    Ok(())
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

const CODEX_USAGE_LIMIT_RECORD: &str =
    "{\"type\":\"turn.failed\",\"error\":{\"code\":\"usage_limit_exceeded\"}}";

const JSON_STDERR_LINE: &str = "{\"message\":\"connection reset\"}";

fn codex_agent_reply(text: &str) -> String {
    let encoded = serde_json::Value::String(text.to_owned());
    format!("{CODEX_AGENT_REPLY_PREFIX}{encoded}{CODEX_AGENT_REPLY_SUFFIX}")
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
    assert_eq!(agent_messages(CLAUDE_FIXTURE), CLAUDE_FINAL_REPLY);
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
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
fn codex_0_157_failed_stream_ends_unsuccessful_without_leaking_the_error() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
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
