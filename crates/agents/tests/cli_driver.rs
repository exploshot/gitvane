use agents::conflict_delivery::ConflictBundleFile;
use agents::{
    ACCOUNT_DEFAULT_MODEL, AgentCliDriver, AgentCliStream, AgentLaunchRequest, AgentResumeRequest,
    AgentRunFuture, AntigravityDriver, ApiKeyLane, CLAUDE_CODE_CLI_VERSION, CODEX_CLI_VERSION,
    ClaudeCodeDriver, CliFileTools, CliRecordRetention, CliRecordSequence, CodexDriver,
    GuestCommandSpec, MAX_CLI_STREAM_BYTES, MAX_CLI_STREAM_EVENT_BYTES, MAX_CLI_STREAM_RECORDS,
    ModelLaneAdapter, ReadableKind, account_refusal_from_cli_output, agent_messages, cli_clock,
    codex_model_list_unread, completed_session_from_cli_output, final_agent_reply,
    limit_signal_from_cli_output, readable_output, reported_usage_from_cli_output,
    sign_in_ended_in_cli_output, terminal_limit_signal_from_cli_output, unknown_cli_event_cause,
};
use jiff::Zoned;
use jiff::civil::{DateTime, date};
use jiff::tz::{TimeZone, offset};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentRunOutputInvalidCause, AgentStreamEnding, AgentStreamRecord, AgentStreamRejection,
    AgentStreamTransition, AgentToolingRejection, CliEventDigest, Error, MicroVmRefusal,
    ModelKeyRefusal, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::{AgentContextRef, AgentRunInput, BoundedText, IsolationClass};
use shared_types::agent_tooling::{
    AgentStreamEvent, CliSessionId, LimitKind, ModelField, PositiveTimestamp, ResetTime,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const CLAUDE_MODEL: &str = "claude-sonnet-5";
const CODEX_MODEL: &str = "gpt-5.4";
const ANTIGRAVITY_MODEL: &str = "gemini-3-pro";
const UNAVAILABLE_MODEL: &str = "unavailable-model";
const CLAUDE_SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
const CODEX_SESSION: &str = "550e8400-e29b-41d4-a716-446655440001";
const INSTRUCTIONS: &str = "Review the changes";
const CLAUDE_FIXTURE: &str = include_str!("fixtures/claude_2_1_286.jsonl");
const CLAUDE_FIXTURE_VERSION: &str = "2.1.286";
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
const CLAUDE_RATE_LIMIT: &[u8] =
    b"{\"type\":\"system\",\"subtype\":\"api_retry\",\"error_status\":429}";
const CLAUDE_TERMINAL_RATE_LIMIT: &[u8] =
    b"{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"session_id\":\"550e8400-e29b-41d4-a716-446655440000\",\"error_status\":429}";
const CODEX_TERMINAL_USAGE_LIMIT: &[u8] =
    b"{\"type\":\"turn.failed\",\"error\":{\"code\":\"usage_limit_exceeded\"}}";
const ANTIGRAVITY_TERMINAL_RATE_LIMIT: &[u8] =
    b"{\"event\":\"result\",\"result\":{\"conversation_id\":\"550e8400-e29b-41d4-a716-446655440000\",\"status\":\"ERROR\",\"response\":\"\",\"error\":{\"code\":\"rate_limit_exceeded\"}}}";
const CONFLICT_BLOB: &[u8] = b"original";

#[test]
fn cli_usage_rejects_malformed_report() {
    let malformed = br#"{"type":"turn.completed","usage":{"input_tokens":-1,"output_tokens":2}}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::Codex, malformed).is_err());
    let malformed_cost = br#"{"type":"result","usage":{"input_tokens":1,"output_tokens":1},"total_cost_usd":"free"}"#;
    assert!(reported_usage_from_cli_output(AccountToolKind::ClaudeCode, malformed_cost).is_err());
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
    let recorded = CLAUDE_FIXTURE.replace(CLAUDE_FIXTURE_VERSION, CLAUDE_CODE_CLI_VERSION);
    let events = events(&driver, &recorded)?;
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
fn antigravity_without_a_chosen_model_leaves_the_model_to_the_account() -> Result<()> {
    let driver = AntigravityDriver::new(model(ACCOUNT_DEFAULT_MODEL)?);
    let command = driver.guest_launch(&request(ACCOUNT_DEFAULT_MODEL)?)?;
    assert!(command.arguments.iter().any(|argument| argument == "--input-format"));
    assert!(!command.arguments.iter().any(|argument| argument == "--model"));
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
        assert_eq!(
            stream_cause(driver.parse_record(refused.as_bytes())).0,
            AgentStreamRejection::BuiltInTool
        );
    }
    let writing = AntigravityDriver::new(model(ANTIGRAVITY_MODEL)?)
        .with_file_tools(CliFileTools::CheckoutEdits);
    for name in ["read_file", "view_file", "write_to_file", "multi_replace_file_content"] {
        let file_tool = step(name, serde_json::Value::Null);
        assert!(matches!(
            writing.parse_record(file_tool.as_bytes())?.0.as_slice(),
            [AgentStreamEvent::ToolUse { .. }]
        ));
        assert_eq!(
            stream_cause(driver.parse_record(file_tool.as_bytes())).0,
            AgentStreamRejection::BuiltInTool
        );
    }
    let command = step("run_command", serde_json::Value::Null);
    assert_eq!(
        stream_cause(writing.parse_record(command.as_bytes())).0,
        AgentStreamRejection::BuiltInTool
    );
    assert!(matches!(
        stream_cause(driver.parse_record(br#"{"event":"error"}"#)).0,
        AgentStreamRejection::UnknownEvent { .. }
    ));
    Ok(())
}

#[test]
fn malformed_fixture_is_refused() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let lines: Vec<_> = MALFORMED_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    for line in lines {
        assert_eq!(
            stream_cause(driver.parse_event(line.as_bytes())).0,
            AgentStreamRejection::RecordNotJson
        );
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
    assert_eq!(
        stream_cause(stream.finish()).0,
        AgentStreamRejection::Ending { ending: AgentStreamEnding::WithoutTerminal }
    );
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
    assert_eq!(
        stream_cause(stream.finish()).0,
        AgentStreamRejection::Ending { ending: AgentStreamEnding::Unsuccessful }
    );
    Ok(())
}

#[test]
fn two_terminal_events_in_one_record_cannot_replace_failure_with_success() -> Result<()> {
    let driver = DoubleTerminalDriver(CodexDriver::new(model(CODEX_MODEL)?));
    let mut stream = AgentCliStream::new(&driver, None);
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    stream.push_line(lines[0].as_bytes())?;
    assert_eq!(
        stream_cause(stream.push_line(DOUBLE_TERMINAL_RECORD)).0,
        AgentStreamRejection::Transition {
            record: AgentStreamRecord::TurnCompleted,
            transition: AgentStreamTransition::AfterTerminal
        }
    );
    assert_eq!(
        stream_cause(stream.finish()).0,
        AgentStreamRejection::Ending { ending: AgentStreamEnding::AfterRejection }
    );
    Ok(())
}

#[test]
fn resume_refuses_another_session() -> Result<()> {
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
    let mut stream =
        AgentCliStream::new(&driver, Some(CliSessionId::new(CLAUDE_SESSION.to_owned())?));
    let lines: Vec<_> = CODEX_FIXTURE.lines().collect();
    assert!(!lines.is_empty());
    assert_eq!(
        stream_cause(stream.push_line(lines[0].as_bytes())).0,
        AgentStreamRejection::Transition {
            record: AgentStreamRecord::ThreadStarted,
            transition: AgentStreamTransition::SessionMismatch
        }
    );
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
                "timeout": 1_920_000,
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
            "features.plugins=false".to_owned(),
            "-c".to_owned(),
            "web_search=\"disabled\"".to_owned(),
            "-c".to_owned(),
            format!(
                "sandbox_workspace_write.writable_roots=[\"{}/{}\"]",
                agents::microvm::protocol::SHARE_MOUNT_POINT,
                engine_git::MICROVM_WORKTREE_GIT_DIRECTORY
            ),
            "-c".to_owned(),
            "mcp_servers.gitvane.command=\"/bin/gitvane-mcp-relay\"".to_owned(),
            "-c".to_owned(),
            "mcp_servers.gitvane.args=[]".to_owned(),
            "-c".to_owned(),
            "mcp_servers.gitvane.tool_timeout_sec=1920".to_owned(),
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
fn a_writing_claude_launch_gets_file_tools_for_the_checkout_only() -> Result<()> {
    let claude =
        ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).guest_launch(&request(CLAUDE_MODEL)?)?;
    assert!(claude.clone().allowing_file_edits(IsolationClass::Host).is_err());
    let writing = claude.clone().allowing_file_edits(IsolationClass::MicroVm)?;
    let value_after = |flag: &str| {
        let start = writing.arguments.iter().position(|argument| argument == flag).expect("flag");
        writing.arguments[start + 1..]
            .iter()
            .take_while(|argument| !argument.starts_with("--"))
            .map(String::as_str)
            .collect::<Vec<_>>()
    };
    assert_eq!(value_after("--tools"), ["Read,Edit,Write,Glob,Grep"]);
    assert_eq!(
        value_after("--allowedTools"),
        ["Read(//worktree/**)", "Edit(//worktree/**)", "mcp__gitvane__*"]
    );
    assert_eq!(value_after("--permission-mode"), ["dontAsk"]);
    let denied = value_after("--disallowedTools");
    for rule in ["Read", "Edit"] {
        for path in [
            "//run/gitvane/**",
            "//proc/**",
            "//worktree/.git",
            "//worktree/.git/**",
            "//worktree/.gitvane-guest-git/**",
        ] {
            assert!(denied.contains(&format!("{rule}({path})").as_str()), "{rule} {path}");
        }
    }
    assert!(writing.restricted_to_reading(IsolationClass::MicroVm).is_err());
    let codex = CodexDriver::new(model(CODEX_MODEL)?).guest_launch(&request(CODEX_MODEL)?)?;
    assert!(codex.clone().allowing_file_edits(IsolationClass::MicroVm)? == codex);
    Ok(())
}

#[test]
fn only_a_codex_signed_in_inside_can_be_given_the_provider_web_search() -> Result<()> {
    let searches = |command: &GuestCommandSpec| {
        !command.arguments.iter().any(|argument| argument == "web_search=\"disabled\"")
    };
    let driver = CodexDriver::new(model(CODEX_MODEL)?);
    let keyed = driver.guest_launch(&request(CODEX_MODEL)?)?;
    assert!(!searches(&keyed.allowing_provider_web()));
    let account = vec![(
        "GITVANE_EGRESS_ACCOUNT_ID".to_owned(),
        "00000000-0000-0000-0000-000000000001".to_owned(),
    )];
    let signed_in = driver.guest_launch(&request(CODEX_MODEL)?.with_environment(account)?)?;
    assert!(!searches(&signed_in));
    assert!(searches(&signed_in.allowing_provider_web()));
    Ok(())
}

#[test]
fn a_command_restricted_to_reading_gives_codex_no_writes_and_no_web_search() -> Result<()> {
    let command = CodexDriver::new(model(CODEX_MODEL)?).guest_launch(&request(CODEX_MODEL)?)?;
    let writes = "workspace-write".to_owned();
    assert!(command.arguments.contains(&writes));
    assert!(command.clone().restricted_to_reading(IsolationClass::Host).is_err());
    let restricted = command.restricted_to_reading(IsolationClass::MicroVm)?.arguments;
    let sandboxes: Vec<_> = restricted
        .windows(2)
        .filter(|pair| pair[0] == "--sandbox")
        .map(|pair| pair[1].as_str())
        .collect();
    assert_eq!(sandboxes, ["read-only"]);
    assert_eq!(restricted[..2], ["-c", "web_search=\"disabled\""]);
    assert!(!restricted.contains(&writes));
    let claude =
        ClaudeCodeDriver::new(model(CLAUDE_MODEL)?).guest_launch(&request(CLAUDE_MODEL)?)?;
    assert!(claude.clone().restricted_to_reading(IsolationClass::Host)? == claude);
    let with_tools = GuestCommandSpec { arguments: Vec::new(), ..claude.clone() };
    let unknown = GuestCommandSpec { program: "/bin/other", ..claude.clone() };
    let antigravity = GuestCommandSpec { program: "/bin/agy", ..claude };
    assert!(antigravity.clone().restricted_to_reading(IsolationClass::MicroVm).is_err());
    assert!(antigravity.restricted_to_reading(IsolationClass::Host).is_err());
    for refused in [with_tools, unknown] {
        assert!(refused.restricted_to_reading(IsolationClass::MicroVm).is_err());
    }
    Ok(())
}

#[test]
fn a_signed_in_codex_guest_is_told_whether_it_may_write() -> Result<()> {
    let account = vec![(
        "GITVANE_EGRESS_ACCOUNT_ID".to_owned(),
        "00000000-0000-0000-0000-000000000001".to_owned(),
    )];
    let input = AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned())?, vec![])?;
    let request = AgentLaunchRequest::new(input, vec![model(CODEX_MODEL)?], account)?;
    let command = CodexDriver::new(model(CODEX_MODEL)?).guest_launch(&request)?;
    let mode = |command: &GuestCommandSpec| {
        assert!(!command.arguments.iter().any(|argument| argument.contains("--sandbox")));
        let mut modes = command.environment.iter().filter(|(key, _)| key == "GITVANE_CODEX_FILES");
        let mode = modes.next().map(|(_, mode)| mode.clone());
        assert!(modes.next().is_none());
        mode
    };
    assert_eq!(mode(&command).as_deref(), Some("read"));
    let writing = command.clone().allowing_file_edits(IsolationClass::MicroVm)?;
    assert_eq!(mode(&writing).as_deref(), Some("write"));
    let reading = writing.restricted_to_reading(IsolationClass::MicroVm)?;
    assert_eq!(mode(&reading).as_deref(), Some("read"));
    Ok(())
}

#[test]
fn an_ended_sign_in_is_read_from_the_program_and_not_from_the_agent() {
    for (record, ended) in [
        (r#"{"type":"assistant","error":"authentication_failed","message":{}}"#, true),
        (r#"{"type":"result","is_error":true,"api_error_status":401}"#, true),
        (r#"{"type":"result","is_error":true,"api_error_status":429}"#, false),
        (
            r#"{"type":"turn.failed","error":{"message":"Your access token could not be refreshed. Please sign in again."}}"#,
            true,
        ),
        (r#"{"type":"turn.failed","error":{"message":"stream disconnected"}}"#, false),
        (
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"sign in again"}}"#,
            false,
        ),
    ] {
        assert_eq!(sign_in_ended_in_cli_output(record.as_bytes()), ended, "{record}");
    }
}

#[test]
fn only_an_unread_model_list_that_produced_nothing_is_started_again() {
    let stderr = b"ERROR codex_models_manager::manager: failed to refresh available models: \
                   unexpected status 401";
    let failed = r#"{"type":"turn.failed","error":{"message":"{\"code\":\"model_not_found\",\"subreason\":\"model_not_in_accessible_catalog\"}"}}"#;
    let worked = r#"{"type":"item.completed","item":{"type":"agent_message","text":"done"}}"#;
    assert!(codex_model_list_unread(failed.as_bytes(), stderr));
    assert!(!codex_model_list_unread(failed.as_bytes(), b""));
    assert!(!codex_model_list_unread(format!("{worked}\n{failed}").as_bytes(), stderr));
    assert!(!codex_model_list_unread(br#"{"type":"turn.failed"}"#, stderr));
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
        let actual =
            terminal_limit_signal_from_cli_output(record, &cli_clock(IsolationClass::MicroVm))?
                .map(|signal| signal.kind());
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
const CODEX_0_157_PLAN_REPLY: &str = "Create `docs/flow-proof.md` containing exactly one line, `GitVane flow proof (PROJ-2131).`, and change nothing else.";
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

#[test]
fn codex_0_157_plan_stream_replays_to_a_completed_reply() -> Result<()> {
    let fixtures = [CODEX_0_157_PLAN_FIXTURE, CODEX_0_157_WARNING_FIXTURE];
    assert!(fixtures.iter().flat_map(|fixture| fixture.lines()).next().is_some());
    assert!(fixtures.iter().all(|fixture| fixture.lines().count() > 1));
    let model = model(CODEX_MODEL)?;
    for fixture in fixtures {
        let driver = CodexDriver::new(model.clone());
        let events = events(&driver, fixture)?;
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], AgentStreamEvent::Started { session_id, cli_version, .. }
            if session_id.as_str() == CODEX_SESSION
                && cli_version.as_str() == CODEX_0_157_VERSION));
        assert_eq!(events[1], AgentStreamEvent::Completed { success: true });
        let session = completed_session_from_cli_output(
            AccountToolKind::Codex,
            &model,
            CliFileTools::Denied,
            fixture.as_bytes(),
        )?;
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

const CLAUDE_RESULT_SUCCESS: &str = "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"session_id\":\"550e8400-e29b-41d4-a716-446655440000\"}";
const CLAUDE_EARLY_NOTICE_SUBTYPES: [&str; 4] =
    ["hook_started", "hook_progress", "hook_response", "plugin_install"];
const CLAUDE_LATE_NOTICE_SUBTYPES: [&str; 17] = [
    "status",
    "compact_boundary",
    "informational",
    "permission_denied",
    "task_started",
    "task_progress",
    "task_updated",
    "task_notification",
    "background_tasks_changed",
    "thinking_tokens",
    "session_state_changed",
    "commands_changed",
    "files_persisted",
    "worker_shutting_down",
    "session_writes_lost",
    "control_request_progress",
    "model_refusal_no_fallback",
];
const CLAUDE_NOTICE_TYPES: [&str; 6] = [
    "tool_progress",
    "tool_use_summary",
    "auth_status",
    "prompt_suggestion",
    "conversation_reset",
    "stream_event",
];
const CLAUDE_RESET_SECONDS: i64 = 1_800_000_000;

fn claude_init() -> String {
    format!(
        "{{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"{CLAUDE_MODEL}\",\"claude_code_version\":\"{CLAUDE_CODE_CLI_VERSION}\",\"session_id\":\"{CLAUDE_SESSION}\"}}"
    )
}

fn system_record(subtype: &str) -> String {
    format!("{{\"type\":\"system\",\"subtype\":\"{subtype}\"}}")
}

fn typed_record(kind: &str) -> String {
    format!("{{\"type\":\"{kind}\"}}")
}

fn rate_limit_record(status: &str) -> String {
    format!(
        "{{\"type\":\"rate_limit_event\",\"rate_limit_info\":{{\"status\":\"{status}\",\"resetsAt\":{CLAUDE_RESET_SECONDS}}}}}"
    )
}

fn late_notices() -> Vec<String> {
    CLAUDE_LATE_NOTICE_SUBTYPES
        .iter()
        .map(|subtype| system_record(subtype))
        .chain(CLAUDE_NOTICE_TYPES.iter().map(|kind| typed_record(kind)))
        .chain(["allowed", "allowed_warning"].map(rate_limit_record))
        .collect()
}

#[test]
fn claude_notices_give_no_event_and_end_no_run() -> Result<()> {
    let model = model(CLAUDE_MODEL)?;
    let early: Vec<_> =
        CLAUDE_EARLY_NOTICE_SUBTYPES.iter().map(|subtype| system_record(subtype)).collect();
    let late = late_notices();
    assert!(early.len() >= CLAUDE_EARLY_NOTICE_SUBTYPES.len() && late.len() > early.len());
    let mut lines = early.clone();
    lines.push(claude_init());
    lines.extend(late.iter().cloned());
    lines.push(CLAUDE_RESULT_SUCCESS.to_owned());
    lines.extend(late.iter().cloned());
    let driver = ClaudeCodeDriver::new(model.clone());
    assert_eq!(events(&driver, &lines.join("\n"))?.len(), 2);
    let mut sequence = CliRecordSequence::new();
    for line in &lines {
        sequence.push(line.as_bytes())?;
    }
    let session = completed_session_from_cli_output(
        AccountToolKind::ClaudeCode,
        &model,
        CliFileTools::Denied,
        lines.join("\n").as_bytes(),
    )?;
    assert_eq!(session.as_str(), CLAUDE_SESSION);
    for notice in late {
        assert!(CliRecordSequence::new().push(notice.as_bytes()).is_err(), "{notice}");
        assert!(AgentCliStream::new(&driver, None).push_line(notice.as_bytes()).is_err());
    }
    Ok(())
}

#[test]
fn claude_progress_notices_do_not_use_up_the_record_limit() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let mut stream = AgentCliStream::new(&driver, None);
    let mut sequence = CliRecordSequence::new();
    let init = claude_init();
    stream.push_line(init.as_bytes())?;
    sequence.push(init.as_bytes())?;
    for notice in [system_record("thinking_tokens"), typed_record("tool_progress")] {
        for _ in 0..=MAX_CLI_STREAM_RECORDS {
            stream.push_line(notice.as_bytes())?;
            sequence.push(notice.as_bytes())?;
        }
    }
    stream.push_line(CLAUDE_RESULT_SUCCESS.as_bytes())?;
    sequence.push(CLAUDE_RESULT_SUCCESS.as_bytes())?;
    stream.finish()
}

#[test]
fn a_rejected_claude_rate_limit_event_is_a_limit_with_its_reset() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let rejected = rate_limit_record("rejected");
    let lines = [claude_init(), rejected.clone(), CLAUDE_RESULT_SUCCESS.to_owned()];
    let events = events(&driver, &lines.join("\n"))?;
    assert!(matches!(&events[1], AgentStreamEvent::Limit(signal)
        if signal.kind() == LimitKind::Rate
            && matches!(signal.reset(), ResetTime::Stated { at_ms }
                if at_ms.value() == CLAUDE_RESET_SECONDS * 1_000)));
    let mut sequence = CliRecordSequence::new();
    sequence.push(claude_init().as_bytes())?;
    assert_eq!(sequence.push(rejected.as_bytes())?, CliRecordRetention::Required);
    let output = [rejected, String::from_utf8_lossy(CLAUDE_RATE_LIMIT).into_owned()].join("\n");
    let signal = limit_signal_from_cli_output(output.as_bytes())?.expect("limit signal");
    assert!(matches!(signal.reset(), ResetTime::Stated { .. }));
    for status in ["allowed", "allowed_warning"] {
        assert_eq!(limit_signal_from_cli_output(rate_limit_record(status).as_bytes())?, None);
    }
    let mentioned = br#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Grep","input":{"pattern":"rate_limit_event"}}]}}"#;
    assert_eq!(limit_signal_from_cli_output(mentioned)?, None);
    let refused = br#"{"type":"result","subtype":"success","is_error":true,"api_error_status":429,"session_id":"550e8400-e29b-41d4-a716-446655440000"}"#;
    assert_eq!(
        terminal_limit_signal_from_cli_output(refused, &cli_clock(IsolationClass::MicroVm))?
            .map(|signal| signal.kind()),
        Some(LimitKind::Rate)
    );
    Ok(())
}

#[test]
fn a_claude_refusal_fallback_to_another_model_is_refused() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let result = driver.parse_record(system_record("model_refusal_fallback").as_bytes());
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    Ok(())
}

#[test]
fn claude_content_blocks_are_accepted_except_server_tool_blocks() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let message = |kind: &str, block: &str| {
        format!("{{\"type\":\"{kind}\",\"message\":{{\"content\":[{{\"type\":\"{block}\"}}]}}}}")
    };
    let accepted = [
        message("assistant", "redacted_thinking"),
        message("user", "image"),
        message("user", "document"),
        message("user", "search_result"),
    ];
    for record in accepted {
        assert!(driver.parse_record(record.as_bytes())?.0.is_empty(), "{record}");
    }
    for block in ["server_tool_use", "web_search_tool_result"] {
        let record = message("assistant", block);
        assert!(driver.parse_record(record.as_bytes()).is_err(), "{record}");
    }
    Ok(())
}

#[test]
fn an_unknown_claude_record_names_its_type_and_subtype() -> Result<()> {
    let driver = ClaudeCodeDriver::new(model(CLAUDE_MODEL)?);
    let too_long = "a".repeat(65);
    let cases = [
        (system_record("future_notice"), Some("system"), Some("future_notice")),
        (typed_record("future.event"), Some("future.event"), None),
        (system_record("Secret Value"), Some("system"), None),
        (typed_record(&too_long), None, None),
    ];
    for (record, expected_kind, expected_subtype) in cases {
        let Err(error) = driver.parse_record(record.as_bytes()) else {
            panic!("unknown record accepted: {record}");
        };
        let cause = unknown_cli_event_cause(&error, record.as_bytes()).expect("unknown cause");
        assert!(matches!(&cause, AgentRunOutputInvalidCause::CliEventUnknown { kind, subtype, .. }
            if kind.as_deref() == expected_kind && subtype.as_deref() == expected_subtype));
        assert!(!cause.to_string().contains("Secret"));
    }
    let stored: AgentRunOutputInvalidCause =
        serde_json::from_str(r#"{"cliEventUnknown":{"sha256":"00"}}"#).expect("stored cause");
    assert!(matches!(stored, AgentRunOutputInvalidCause::CliEventUnknown { kind: None, .. }));
    Ok(())
}

#[test]
fn antigravity_may_edit_and_write_files_in_a_writing_run_only() -> Result<()> {
    let writing = AntigravityDriver::new(model(ANTIGRAVITY_MODEL)?)
        .with_file_tools(CliFileTools::CheckoutEdits);
    let reading = AntigravityDriver::new(model(ANTIGRAVITY_MODEL)?)
        .with_file_tools(CliFileTools::CheckoutReads);
    for name in ["edit_file", "write_file"] {
        let step = format!(
            "{{\"event\":\"step_update\",\"step_update\":{{\"step_type\":\"tool\",\"state\":\"DONE\",\"tool_name\":\"{name}\",\"tool_info\":{{\"parameters\":{{\"Path\":\"/worktree/calc.py\"}}}}}}}}"
        );
        assert!(matches!(
            writing.parse_record(step.as_bytes())?.0.as_slice(),
            [AgentStreamEvent::ToolUse { tool, .. }] if tool.as_str() == name
        ));
        assert_eq!(
            stream_cause(reading.parse_record(step.as_bytes())).0,
            AgentStreamRejection::BuiltInTool
        );
    }
    Ok(())
}

#[test]
fn without_a_chosen_model_the_program_picks_its_own() -> Result<()> {
    let claude = ClaudeCodeDriver::new(model(ACCOUNT_DEFAULT_MODEL)?);
    let codex = CodexDriver::new(model(ACCOUNT_DEFAULT_MODEL)?);
    for driver in [&claude as &dyn AgentCliDriver, &codex] {
        let command = driver.guest_launch(&request(ACCOUNT_DEFAULT_MODEL)?)?;
        assert!(
            !command
                .arguments
                .iter()
                .any(|argument| argument == "--model" || argument == "--fallback-model")
        );
    }
    let init = format!(
        "{{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"{CLAUDE_MODEL}\",\"claude_code_version\":\"{CLAUDE_CODE_CLI_VERSION}\",\"session_id\":\"0f0e0d0c-0000-4000-8000-000000000001\"}}"
    );
    assert!(matches!(
        claude.parse_event(init.as_bytes())?,
        AgentStreamEvent::Started { model_id, .. } if model_id.as_str() == CLAUDE_MODEL
    ));
    Ok(())
}

#[test]
fn a_key_account_still_needs_a_chosen_model() -> Result<()> {
    for tool in [AccountToolKind::ClaudeCode, AccountToolKind::Codex] {
        let profile = AccountProfile {
            id: AccountId::try_from("00000000-0000-0000-0000-000000000001".to_owned())
                .expect("account id"),
            tool,
            label: "key".to_owned(),
            credential: AccountCredentialReference::ApiKey {
                handle: "model-api-key:00000000-0000-0000-0000-000000000001".to_owned(),
            },
            enabled: true,
            concurrency_cap: 1,
            key_account_use: KeyAccountUse::Unasked,
            run_limit: None,
            created_at_unix_seconds: 1,
            updated_at_unix_seconds: 1,
        };
        assert!(matches!(
            ApiKeyLane::new(true).prepare(
                &profile,
                &model(ACCOUNT_DEFAULT_MODEL)?,
                &request(ACCOUNT_DEFAULT_MODEL)?,
                std::path::Path::new("/"),
            ),
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingModel, .. })
        ));
    }
    Ok(())
}

fn texts(output: &str) -> Vec<String> {
    readable_output(output).into_iter().map(|line| line.text).collect()
}

#[test]
fn readable_output_shows_text_and_work_of_all_three_programs_without_json() {
    let codex = [
        r#"{"type":"thread.started"}"#,
        r#"{"type":"item.started","item":{"type":"command_execution","command":"ls -a"}}"#,
        r#"{"type":"item.completed","item":{"type":"command_execution","command":"ls -a"}}"#,
        r#"{"type":"item.completed","item":{"type":"file_change","changes":[{"path":"a.rs","kind":"update"}]}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done.\n\u001b[2J"}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_mess"#,
    ]
    .join("\n");
    assert_eq!(texts(&codex), ["$ ls -a", "update a.rs", "Done.", "\\u{1b}[2J"]);
    let claude = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Checking."},{"type":"tool_use","name":"Read","input":{"file_path":"a.rs"}},{"type":"tool_use","name":"Bash","input":{"command":"ls"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#;
    assert_eq!(texts(claude), ["Checking.", "Read a.rs", "Bash ls"]);
    let antigravity = r#"{"event":"init"}
{"event":"step_update","step_update":{"step_type":"tool","state":"ACTIVE","tool_name":"edit_file","tool_info":{"parameters":{"Path":"/worktree/calc.py"}}}}
{"event":"step_update","step_update":{"step_type":"tool","state":"DONE","tool_name":"edit_file","tool_info":{"parameters":{"Path":"/worktree/calc.py"}}}}
{"event":"unheard_of"}"#;
    assert_eq!(texts(antigravity), ["edit_file /worktree/calc.py"]);
    assert_eq!(texts("plain\ntext"), ["plain", "text"]);
    let ran = [
        r#"{"type":"item.started","item":{"type":"command_execution","command":"make"}}"#,
        r#"{"type":"item.completed","item":{"type":"command_execution","command":"make","exit_code":2}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
    ]
    .join("\n");
    let kinds: Vec<ReadableKind> =
        readable_output(&ran).into_iter().map(|line| line.kind).collect();
    let failed = ReadableKind::Command { succeeded: Some(false) };
    assert_eq!(kinds, [failed, ReadableKind::Command { succeeded: Some(true) }]);
}

const CODEX_HOST_OFFSET_HOURS: i8 = 2;

fn codex_limit_record(message: &str) -> Vec<u8> {
    serde_json::json!({"type": "turn.failed", "error": {"message": message}})
        .to_string()
        .into_bytes()
}

fn codex_now(at: DateTime, zone: &TimeZone) -> Zoned {
    at.to_zoned(zone.clone()).expect("test clock")
}

fn codex_reset(record: &[u8], now: &Zoned) -> Result<Option<ResetTime>> {
    Ok(terminal_limit_signal_from_cli_output(record, now)?.map(|signal| signal.reset()))
}

fn stated(at: DateTime, zone: &TimeZone) -> Result<Option<ResetTime>> {
    let at_ms = codex_now(at, zone).timestamp().as_millisecond();
    Ok(Some(ResetTime::Stated { at_ms: PositiveTimestamp::new(at_ms)? }))
}

#[test]
fn every_codex_0_157_limit_form_with_a_time_states_its_reset() -> Result<()> {
    let messages = [
        "You’ve hit your usage limit. Try again at 5:23 AM.",
        "You've hit your usage limit. Try again at 5:23 AM.",
        "You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), \
         visit https://chatgpt.com/codex/settings/usage to purchase more credits \
         or try again at 5:23 AM.",
        "You’ve hit your usage limit. To get more access now, send a request to your admin \
         or try again at 5:23 AM.",
        "You’ve hit your usage limit. Upgrade to Plus to continue using Codex \
         (https://chatgpt.com/explore/plus), or try again at 5:23 AM.",
        "You’ve hit your usage limit for spark. Switch to another model now, \
         or try again at 5:23 AM.",
        "You’ve hit your usage limit. Try again at Jan 1st, 2027 5:23 AM.",
    ];
    assert!(messages.len() >= 7);
    for zone in [TimeZone::UTC, TimeZone::fixed(offset(CODEX_HOST_OFFSET_HOURS))] {
        let now = codex_now(date(2026, 12, 31).at(23, 50, 0, 0), &zone);
        let expected = stated(date(2027, 1, 1).at(5, 24, 0, 0), &zone)?;
        for message in messages {
            assert_eq!(codex_reset(&codex_limit_record(message), &now)?, expected, "{message}");
        }
    }
    Ok(())
}

#[test]
fn a_codex_reset_time_still_ahead_is_today_up_to_the_end_of_its_minute() -> Result<()> {
    let zone = TimeZone::UTC;
    let now = codex_now(date(2026, 12, 31).at(5, 23, 30, 0), &zone);
    let record = codex_limit_record("You’ve hit your usage limit. Try again at 5:23 AM.");
    assert_eq!(codex_reset(&record, &now)?, stated(date(2026, 12, 31).at(5, 24, 0, 0), &zone)?);
    Ok(())
}

#[test]
fn unknown_codex_limit_forms_stay_a_plain_failure() -> Result<()> {
    let now = codex_now(date(2026, 12, 31).at(23, 50, 0, 0), &TimeZone::UTC);
    let messages = [
        "You’ve hit your usage limit. Try again later.",
        "You’ve hit your usage limit. To get more access now, send a request to your admin \
         or try again later.",
        "Your workspace is out of credits. Add credits to continue.",
        "You’ve hit your usage limit. Try again at 05:23 AM.",
        "You’ve hit your usage limit. Try again at 17:23.",
        "You’ve hit your usage limit. Try again at 5:23 AM",
        "You’ve hit your usage limit. Try again at Jan 1th, 2027 5:23 AM.",
        "You’ve hit your usage limit. Try again at Dec 30th, 2026 5:23 AM.",
        "You’ve hit your usage limit. Try again at Mar 1st, 2027 5:23 AM.",
        "You’ve hit your usage limit or try again at 5:23 AM.",
        "stream disconnected: You’ve hit your usage limit. Try again at 5:23 AM.",
    ];
    assert!(messages.len() >= 11);
    for message in messages {
        assert_eq!(codex_reset(&codex_limit_record(message), &now)?, None, "{message}");
    }
    Ok(())
}

#[test]
fn the_codex_limit_sentence_in_agent_text_states_nothing() -> Result<()> {
    let now = cli_clock(IsolationClass::MicroVm);
    let record = codex_agent_reply("You’ve hit your usage limit. Try again at 5:23 AM.");
    assert_eq!(codex_reset(record.as_bytes(), &now)?, None);
    Ok(())
}

#[test]
fn a_microvm_run_reads_utc_and_a_host_run_the_zone_of_the_computer() {
    assert_eq!(cli_clock(IsolationClass::MicroVm).time_zone(), &TimeZone::UTC);
    assert_eq!(cli_clock(IsolationClass::Host).time_zone(), &TimeZone::system());
}
