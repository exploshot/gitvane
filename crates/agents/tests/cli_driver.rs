use agents::microvm::backend::RELAY_PORT;
use agents::{
    AccountLeaseGuard, AccountPool, AgentCliDriver, AgentCliStream, AgentLaunchRequest,
    AgentResumeRequest, AgentRunFuture, CLAUDE_CODE_CLI_VERSION, CODEX_CLI_VERSION,
    ClaudeCodeDriver, CodexDriver, CodexLocalProvider, GuestCommandSpec, MAX_CLI_STREAM_BYTES,
    MAX_CLI_STREAM_EVENT_BYTES, MAX_CLI_STREAM_RECORDS, ModelAccount, PoolAdmission, PoolPackage,
    terminal_limit_signal_from_cli_output,
};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::agent_tooling::{
    AgentStreamEvent, CliSessionId, LimitKind, ModelField, ResetTime,
};
use std::sync::Arc;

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
const DOUBLE_TERMINAL_RECORD: &[u8] = b"double-terminal";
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
    Ok(Arc::new(AccountPool::new(&registry, accounts, Arc::new(agents::SystemAccountPoolClock))?))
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
            Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
    ));
    Ok(())
}

#[test]
fn unknown_fixture_is_refused_with_only_a_byte_digest() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?, None);
    let lines: Vec<_> = UNKNOWN_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        let sha256 = Sha256::digest(line.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let error = driver.parse_event(line.as_bytes());
        assert!(matches!(error, Err(Error::Validation { reason })
            if reason.contains(&sha256) && !reason.contains("cli-event-secret")));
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
    assert!(matches!(stream.push_line(unknown[0].as_bytes()), Err(Error::Validation { .. })));
    assert!(matches!(
        stream.push_line(lines[1].as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
    ));
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    assert!(matches!(
        stream.finish(),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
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
    assert!(
        command.arguments.windows(2).any(|args| args[0] == "--resume" && args[1] == CLAUDE_SESSION)
    );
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
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let mut stream = AgentCliStream::new(&driver, None);
    let first_line = CLAUDE_FIXTURE.lines().next().expect("CLI init event");
    stream.push_line(first_line.as_bytes())?;
    let (_, resumed) = stream
        .push_line_with_pool(CLAUDE_RATE_LIMIT, &mut lease, &package, |account| {
            let input = AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, vec![])?;
            Ok(AgentResumeRequest::new(AgentLaunchRequest::new(
                input,
                vec![model(CLAUDE_MODEL)?],
                vec![(CLAUDE_ENV_KEY.to_owned(), account.as_str().to_owned())],
            )?))
        })
        .await?;
    let (second_account, command) = resumed.expect("resume command");
    assert_ne!(second_account, first_account);
    assert_eq!(lease.lease()?.account_id, second_account);
    assert!(
        command
            .arguments
            .windows(2)
            .any(|args| { args[0] == "--resume" && args[1] == CLAUDE_SESSION })
    );
    assert_eq!(command.environment, vec![(CLAUDE_ENV_KEY.to_owned(), second_account.to_string())]);
    assert!(pool.cooling_until(&first_account)?.is_some());
    stream.push_line(first_line.as_bytes())?;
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
    assert!(
        command.arguments.windows(2).any(|args| args[0] == "resume" && args[1] == CODEX_SESSION)
    );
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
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
    assert_eq!(claude_command.stdin.as_slice(), INSTRUCTIONS.as_bytes());
    assert_eq!(codex_command.stdin.as_slice(), INSTRUCTIONS.as_bytes());
    assert_eq!(claude_command.input.instructions().as_str(), INSTRUCTIONS);
    let claude_mcp_config = serde_json::json!({
        "mcpServers": {
            "gitvane": {
                "command": "/bin/gitvane-mcp-relay",
                "args": [RELAY_PORT.to_string()],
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
            "mcp_servers.gitvane.command=\"/bin/gitvane-mcp-relay\"".to_owned(),
            "-c".to_owned(),
            format!("mcp_servers.gitvane.args=[\"{RELAY_PORT}\"]"),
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
    ));
    Ok(())
}

#[test]
fn claude_retry_requires_numeric_error_status() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let record = "{\"type\":\"system\",\"subtype\":\"api_retry\",\"error_status\":\"429\"}";
    assert!(matches!(
        driver.parse_record(record.as_bytes()),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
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
        Err(Error::AgentTooling { reason: AgentToolingRejection::StreamRejected })
    ));
}
