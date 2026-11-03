use crate::AgentRunFuture;
use crate::conflict_delivery::guest_stdin_bytes;
use crate::microvm::task_protocol::checked_guest_task_input;
use crate::{AccountLeaseGuard, PoolAdmission, PoolPackage};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, AgentToolingRejection, Error, Result};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::AgentRunInput;
use shared_types::agent_tooling::{
    AgentStreamEvent, CliSessionId, LimitKind, LimitSignal, ModelField, ResetTime, ToolIdentifier,
};
use shared_types::repository_insights::{
    AgentRunUsage, MAX_AGENT_RUN_COST_MICROS_USD, MAX_AGENT_RUN_TOKENS,
};

pub const CLAUDE_CODE_CLI_VERSION: &str = "2.1.286";
pub const CODEX_CLI_VERSION: &str = "0.114.0";
pub const MAX_CLI_STREAM_EVENT_BYTES: usize = 1_048_576;
pub const MAX_CLI_STREAM_RECORDS: usize = 10_000;
pub const MAX_CLI_STREAM_BYTES: usize = 16_777_216;
const UNKNOWN_CLI_EVENT_REASON: &str = "unknown agent CLI event sha256:";
pub const MAX_GUEST_ENVIRONMENT_ENTRIES: usize = 8;
pub const MAX_GUEST_ENVIRONMENT_VALUE_BYTES: usize = 4096;
pub const MAX_AVAILABLE_MODELS: usize = 8;
const CLAUDE_PROGRAM: &str = "/bin/claude";
const CODEX_PROGRAM: &str = "/bin/codex";
const CODEX_APPS_DISABLED: &str = "features.apps=false";
pub(crate) const CODEX_STDIN_ARGUMENT: &str = "-";
const GUEST_MCP_RELAY: &str = "/bin/gitvane-mcp-relay";
const CLAUDE_SOURCE: &str = "claude_code";
const CODEX_SOURCE: &str = "codex";
const CLAUDE_BUILTIN_SERVER: &str = "claude";
const CODEX_BUILTIN_SERVER: &str = "codex";
const RATE_LIMIT_STATUS: u64 = 429;
const USD_MICROS: f64 = 1_000_000.0;
const CLAUDE_API_RETRY_MARKER: &[u8] = b"\"api_retry\"";
const CLAUDE_TEXT_BLOCK: &str = "text";
const CODEX_AGENT_MESSAGE: &str = "agent_message";
const CLI_START_RECORDS: [&str; 2] = ["thread.started", "system"];
const JSON_OBJECT_START: char = '{';
const CLAUDE_ENV_KEY: &str = "ANTHROPIC_API_KEY";
const CODEX_ENV_KEY: &str = "OPENAI_API_KEY";
pub const GUEST_EGRESS_ACCOUNT_KEY: &str = "GITVANE_EGRESS_ACCOUNT_ID";
const GUEST_EGRESS_BASE_URL: &str = "http://127.0.0.1:43175";
const GUEST_EGRESS_TLS_BASE_URL: &str = "https://127.0.0.1:43176";
const GUEST_CHATGPT_ROUTE: &str = "chatgpt";
const CHATGPT_BACKEND_PATH: &str = "backend-api";
const CHATGPT_CODEX_PATH: &str = "codex";
pub const ANTHROPIC_BASE_URL_KEY: &str = "ANTHROPIC_BASE_URL";
pub const CLAUDE_CONFIG_DIR_KEY: &str = "CLAUDE_CONFIG_DIR";
pub const CODEX_HOME_KEY: &str = "CODEX_HOME";
const GUEST_ENVIRONMENT_KEYS: &[&str] = &[
    CLAUDE_ENV_KEY,
    CODEX_ENV_KEY,
    CLAUDE_CONFIG_DIR_KEY,
    CODEX_HOME_KEY,
    GUEST_EGRESS_ACCOUNT_KEY,
];

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn guest_stdin(input: &AgentRunInput) -> Result<Vec<u8>> {
    let stdin = guest_stdin_bytes(input)?;
    checked_guest_task_input(&stdin)?;
    Ok(stdin)
}

pub fn validate_guest_run_input(input: &AgentRunInput) -> Result<()> {
    guest_stdin(input).map(|_| ())
}

fn stream_rejected() -> Error {
    rejected(AgentToolingRejection::StreamRejected)
}

fn cli_event_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unknown_event(bytes: &[u8]) -> Error {
    Error::Validation { reason: format!("{UNKNOWN_CLI_EVENT_REASON}{}", cli_event_sha256(bytes)) }
}

pub fn unknown_cli_event_sha256(error: &Error, bytes: &[u8]) -> Option<String> {
    let sha256 = cli_event_sha256(bytes);
    matches!(
        error,
        Error::Validation { reason }
            if reason.strip_prefix(UNKNOWN_CLI_EVENT_REASON) == Some(sha256.as_str())
    )
    .then_some(sha256)
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value.get(name).and_then(Value::as_str).ok_or_else(stream_rejected)
}

fn event_value(bytes: &[u8]) -> Result<Value> {
    if bytes.is_empty() || bytes.len() > MAX_CLI_STREAM_EVENT_BYTES {
        return Err(stream_rejected());
    }
    serde_json::from_slice(bytes).map_err(|_| stream_rejected())
}

fn usage_tokens(value: &Value, name: &str) -> Result<Option<u64>> {
    let tokens =
        value.get(name).map(|value| value.as_u64().ok_or_else(stream_rejected)).transpose()?;
    if tokens.is_some_and(|count| count > MAX_AGENT_RUN_TOKENS) {
        return Err(stream_rejected());
    }
    Ok(tokens)
}

fn add_usage_tokens(left: Option<u64>, right: Option<u64>) -> Result<Option<u64>> {
    match (left, right) {
        (Some(left), Some(right)) => Ok(Some(left.checked_add(right).ok_or_else(stream_rejected)?)),
        (Some(tokens), None) | (None, Some(tokens)) => Ok(Some(tokens)),
        (None, None) => Ok(None),
    }
}

fn usage_cost(value: &Value) -> Result<Option<u64>> {
    let Some(cost) = value.get("total_cost_usd") else {
        return Ok(None);
    };
    let amount = cost.as_f64().ok_or_else(stream_rejected)?;
    if !amount.is_finite()
        || amount < 0.0
        || amount > MAX_AGENT_RUN_COST_MICROS_USD as f64 / USD_MICROS
    {
        return Err(stream_rejected());
    }
    Ok(Some((amount * USD_MICROS).round() as u64))
}

pub fn reported_usage_from_cli_output(
    tool: shared_types::account_registry::AccountToolKind,
    bytes: &[u8],
) -> Result<Option<AgentRunUsage>> {
    if bytes.len() > MAX_CLI_STREAM_BYTES {
        return Err(stream_rejected());
    }
    let mut usage: Option<AgentRunUsage> = None;
    let mut records = 0_usize;
    for line in bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
        records = records.checked_add(1).ok_or_else(stream_rejected)?;
        if records > MAX_CLI_STREAM_RECORDS {
            return Err(stream_rejected());
        }
        let value = event_value(line)?;
        let terminal = matches!(
            (tool, value.get("type").and_then(Value::as_str)),
            (shared_types::account_registry::AccountToolKind::ClaudeCode, Some("result"))
                | (
                    shared_types::account_registry::AccountToolKind::Codex,
                    Some("turn.completed" | "turn.failed")
                )
        );
        if !terminal {
            continue;
        }
        let Some(tokens) = value.get("usage") else {
            if value.get("total_cost_usd").is_none() {
                continue;
            }
            return Err(stream_rejected());
        };
        if !tokens.is_object() {
            return Err(stream_rejected());
        }
        let cache_name = match tool {
            shared_types::account_registry::AccountToolKind::ClaudeCode => {
                "cache_read_input_tokens"
            }
            shared_types::account_registry::AccountToolKind::Codex => "cached_input_tokens",
        };
        let next = AgentRunUsage {
            input_tokens: usage_tokens(tokens, "input_tokens")?,
            output_tokens: usage_tokens(tokens, "output_tokens")?,
            cached_input_tokens: usage_tokens(tokens, cache_name)?,
            cache_creation_input_tokens: usage_tokens(tokens, "cache_creation_input_tokens")?,
            cost_micros_usd: usage_cost(&value)?,
        };
        let combined = match usage {
            Some(previous) => AgentRunUsage {
                input_tokens: add_usage_tokens(previous.input_tokens, next.input_tokens)?,
                output_tokens: add_usage_tokens(previous.output_tokens, next.output_tokens)?,
                cached_input_tokens: add_usage_tokens(
                    previous.cached_input_tokens,
                    next.cached_input_tokens,
                )?,
                cache_creation_input_tokens: add_usage_tokens(
                    previous.cache_creation_input_tokens,
                    next.cache_creation_input_tokens,
                )?,
                cost_micros_usd: match (previous.cost_micros_usd, next.cost_micros_usd) {
                    (Some(left), Some(right)) => {
                        Some(left.checked_add(right).ok_or_else(stream_rejected)?)
                    }
                    (Some(amount), None) | (None, Some(amount)) => Some(amount),
                    (None, None) => None,
                },
            },
            None => next,
        };
        if !combined.valid() {
            return Err(stream_rejected());
        }
        usage = Some(combined);
    }
    Ok(usage)
}

fn claude_api_retry_signal(status: u64) -> Result<Option<LimitSignal>> {
    if status == RATE_LIMIT_STATUS {
        Ok(Some(LimitSignal::new(LimitKind::Rate, ResetTime::Absent, CLAUDE_SOURCE.to_owned())?))
    } else {
        Ok(None)
    }
}

pub fn limit_signal_from_cli_output(bytes: &[u8]) -> Result<Option<LimitSignal>> {
    let mut signal = None;
    for line in bytes.split(|byte| *byte == b'\n') {
        if !line.windows(CLAUDE_API_RETRY_MARKER.len()).any(|part| part == CLAUDE_API_RETRY_MARKER)
        {
            continue;
        }
        let value = event_value(line)?;
        if field(&value, "type")? != "system" || field(&value, "subtype")? != "api_retry" {
            return Err(stream_rejected());
        }
        let status =
            value.get("error_status").and_then(Value::as_u64).ok_or_else(stream_rejected)?;
        if let Some(limited) = claude_api_retry_signal(status)? {
            signal = Some(limited);
        }
    }
    Ok(signal)
}

pub fn terminal_limit_signal_from_cli_output(bytes: &[u8]) -> Result<Option<LimitSignal>> {
    let value = serde_json::from_slice::<Value>(bytes).map_err(|_| stream_rejected())?;
    let (kind, source) = match value.get("type").and_then(Value::as_str) {
        Some("result") if !claude_result(&value, bytes)?.0 => {
            match value.get("error_status").and_then(Value::as_u64) {
                Some(RATE_LIMIT_STATUS) => (Some(LimitKind::Rate), CLAUDE_SOURCE),
                _ => (None, CLAUDE_SOURCE),
            }
        }
        Some("turn.failed" | "error") => {
            let model = ModelField::new(CODEX_SOURCE.to_owned())?;
            if !matches!(
                codex_record(&model, bytes)?,
                Some(AgentStreamEvent::Completed { success: false })
            ) {
                return Ok(None);
            }
            match value.get("error").and_then(|error| error.get("code")).and_then(Value::as_str) {
                Some("rate_limit_exceeded") => (Some(LimitKind::Rate), CODEX_SOURCE),
                Some("usage_limit_exceeded") => (Some(LimitKind::Quota), CODEX_SOURCE),
                _ => (None, CODEX_SOURCE),
            }
        }
        _ => (None, CLAUDE_SOURCE),
    };
    kind.map(|kind| LimitSignal::new(kind, ResetTime::Absent, source.to_owned())).transpose()
}

pub fn limited_session_from_cli_output(
    tool: shared_types::account_registry::AccountToolKind,
    model: &ModelField,
    bytes: &[u8],
) -> Result<CliSessionId> {
    let driver: Box<dyn AgentCliDriver> = match tool {
        shared_types::account_registry::AccountToolKind::ClaudeCode => {
            Box::new(ClaudeCodeDriver::new(model.clone()))
        }
        shared_types::account_registry::AccountToolKind::Codex => {
            Box::new(CodexDriver::new(model.clone(), None))
        }
    };
    let mut stream = AgentCliStream::new(driver.as_ref(), None);
    for line in bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
        stream.push_line(line)?;
    }
    if !stream.started || !stream.terminal || stream.successful || stream.failed {
        return Err(stream_rejected());
    }
    stream.expected_session.ok_or_else(stream_rejected)
}

pub fn completed_session_from_cli_output(
    tool: shared_types::account_registry::AccountToolKind,
    model: &ModelField,
    bytes: &[u8],
) -> Result<CliSessionId> {
    let driver: Box<dyn AgentCliDriver> = match tool {
        shared_types::account_registry::AccountToolKind::ClaudeCode => {
            Box::new(ClaudeCodeDriver::new(model.clone()))
        }
        shared_types::account_registry::AccountToolKind::Codex => {
            Box::new(CodexDriver::new(model.clone(), None))
        }
    };
    let mut stream = AgentCliStream::new(driver.as_ref(), None);
    for line in bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
        stream.push_line(line)?;
    }
    stream.finish()?;
    stream.expected_session.ok_or_else(stream_rejected)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliRecordRetention {
    Required,
    FinalMessage,
    Discardable,
}

fn claude_reply_text(value: &Value) -> Result<Option<&str>> {
    let content = value
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .ok_or_else(stream_rejected)?;
    let mut reply = None;
    for block in content {
        if field(block, "type")? == CLAUDE_TEXT_BLOCK {
            reply = Some(field(block, "text")?);
        }
    }
    Ok(reply)
}

pub fn cli_record_retention(bytes: &[u8]) -> Result<CliRecordRetention> {
    let value = event_value(bytes)?;
    let unused_model = ModelField::new(CODEX_SOURCE.to_owned())?;
    match field(&value, "type")? {
        phase @ ("item.started" | "item.updated" | "item.completed") => {
            codex_record(&unused_model, bytes)?;
            let item = value.get("item").ok_or_else(stream_rejected)?;
            Ok(match (phase, field(item, "type")?) {
                ("item.completed", CODEX_AGENT_MESSAGE) => CliRecordRetention::FinalMessage,
                ("item.completed", "error") => CliRecordRetention::Required,
                _ => CliRecordRetention::Discardable,
            })
        }
        "assistant" => {
            claude_record(&unused_model, bytes)?;
            Ok(match claude_reply_text(&value)? {
                Some(_) => CliRecordRetention::FinalMessage,
                None => CliRecordRetention::Discardable,
            })
        }
        "user" => {
            claude_record(&unused_model, bytes)?;
            Ok(CliRecordRetention::Discardable)
        }
        "thread.started" | "turn.started" | "turn.completed" | "turn.failed" | "error" => {
            codex_record(&unused_model, bytes)?;
            Ok(CliRecordRetention::Required)
        }
        "system" => {
            let model = if value.get("subtype").and_then(Value::as_str) == Some("init") {
                ModelField::new(field(&value, "model")?.to_owned())?
            } else {
                unused_model
            };
            claude_record(&model, bytes)?;
            Ok(CliRecordRetention::Required)
        }
        "result" => {
            claude_record(&unused_model, bytes)?;
            Ok(CliRecordRetention::Required)
        }
        _ => Err(unknown_event(bytes)),
    }
}

#[derive(Default)]
pub struct CliRecordSequence {
    started: bool,
    terminal: bool,
    record_count: usize,
    byte_count: usize,
}

impl CliRecordSequence {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<CliRecordRetention> {
        if self.terminal {
            return Err(stream_rejected());
        }
        let record_count = self.record_count.checked_add(1).ok_or_else(stream_rejected)?;
        let byte_count = self.byte_count.checked_add(bytes.len()).ok_or_else(stream_rejected)?;
        if record_count > MAX_CLI_STREAM_RECORDS || byte_count > MAX_CLI_STREAM_BYTES {
            return Err(rejected(AgentToolingRejection::LimitExceeded));
        }
        let value = event_value(bytes)?;
        let kind = field(&value, "type")?;
        let retention = cli_record_retention(bytes)?;
        let start = kind == "thread.started"
            || (kind == "system" && value.get("subtype").and_then(Value::as_str) == Some("init"));
        if self.started == start {
            return Err(stream_rejected());
        }
        self.started = true;
        self.terminal = matches!(kind, "turn.completed" | "turn.failed" | "error" | "result")
            || (kind == "item.completed"
                && value.get("item").and_then(|item| item.get("type")).and_then(Value::as_str)
                    == Some("error"));
        self.record_count = record_count;
        self.byte_count = byte_count;
        Ok(retention)
    }
}

fn cli_start_record(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|value| {
        value
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| CLI_START_RECORDS.contains(&kind))
    })
}

pub fn final_agent_reply(output: &str) -> Result<String> {
    let mut lines = output.lines().map(str::trim).filter(|line| !line.is_empty()).peekable();
    if !lines.peek().is_some_and(|line| cli_start_record(line)) {
        return Ok(output.to_owned());
    }
    let mut reply = None;
    let mut completed = false;
    for line in lines.filter(|line| line.starts_with(JSON_OBJECT_START)) {
        let value = event_value(line.as_bytes())?;
        match field(&value, "type")? {
            "item.completed" => {
                let item = value.get("item").ok_or_else(stream_rejected)?;
                if field(item, "type")? == CODEX_AGENT_MESSAGE {
                    reply = Some(field(item, "text")?.to_owned());
                }
            }
            "assistant" => {
                if let Some(text) = claude_reply_text(&value)? {
                    reply = Some(text.to_owned());
                }
            }
            "turn.completed" => {
                completed = true;
                break;
            }
            "turn.failed" | "error" => break,
            "result" => {
                completed = value.get("is_error").and_then(Value::as_bool) == Some(false);
                break;
            }
            _ => {}
        }
    }
    if !completed {
        return Err(stream_rejected());
    }
    reply.ok_or_else(stream_rejected)
}

fn claude_result(value: &Value, bytes: &[u8]) -> Result<(bool, CliSessionId)> {
    let is_error = value.get("is_error").and_then(Value::as_bool).ok_or_else(stream_rejected)?;
    let session = CliSessionId::new(field(value, "session_id")?.to_owned())?;
    let success = match field(value, "subtype")? {
        "success" => !is_error,
        "error_during_execution"
        | "error_max_turns"
        | "error_max_budget_usd"
        | "error_max_structured_output_retries"
            if is_error =>
        {
            false
        }
        "error_during_execution"
        | "error_max_turns"
        | "error_max_budget_usd"
        | "error_max_structured_output_retries" => return Err(stream_rejected()),
        _ => return Err(unknown_event(bytes)),
    };
    Ok((success, session))
}

fn started(model_id: &ModelField, version: &str, session_id: &str) -> Result<AgentStreamEvent> {
    Ok(AgentStreamEvent::Started {
        model_id: model_id.clone(),
        cli_version: ModelField::new(version.to_owned())?,
        session_id: CliSessionId::new(session_id.to_owned())?,
    })
}

fn tool_use(server: &str, tool: &str) -> Result<AgentStreamEvent> {
    Ok(AgentStreamEvent::ToolUse {
        server: ToolIdentifier::new(server.to_owned())?,
        tool: ToolIdentifier::new(tool.to_owned())?,
    })
}

fn claude_tool(name: &str) -> Result<AgentStreamEvent> {
    if let Some(rest) = name.strip_prefix("mcp__") {
        let (server, tool) = rest.split_once("__").ok_or_else(stream_rejected)?;
        tool_use(server, tool)
    } else {
        tool_use(CLAUDE_BUILTIN_SERVER, name)
    }
}

fn claude_record(
    model_id: &ModelField,
    bytes: &[u8],
) -> Result<(Vec<AgentStreamEvent>, Option<CliSessionId>)> {
    let value = event_value(bytes)?;
    let mut terminal_session = None;
    let events = match field(&value, "type")? {
        "system" => match field(&value, "subtype")? {
            "init" => {
                if field(&value, "model")? != model_id.as_str() {
                    return Err(rejected(AgentToolingRejection::ModelUnavailable));
                }
                if field(&value, "claude_code_version")? != CLAUDE_CODE_CLI_VERSION {
                    return Err(rejected(AgentToolingRejection::ProtocolRejected));
                }
                Ok(vec![started(model_id, CLAUDE_CODE_CLI_VERSION, field(&value, "session_id")?)?])
            }
            "api_retry" => {
                let status = value
                    .get("error_status")
                    .and_then(Value::as_u64)
                    .ok_or_else(stream_rejected)?;
                Ok(claude_api_retry_signal(status)?
                    .map(AgentStreamEvent::Limit)
                    .into_iter()
                    .collect())
            }
            _ => Err(unknown_event(bytes)),
        },
        "assistant" => {
            let content = value
                .get("message")
                .and_then(|message| message.get("content"))
                .and_then(Value::as_array)
                .ok_or_else(stream_rejected)?;
            let mut tools = Vec::new();
            for block in content {
                match field(block, "type")? {
                    "text" | "thinking" => {}
                    "tool_use" => {
                        tools.push(claude_tool(field(block, "name")?)?);
                    }
                    _ => return Err(unknown_event(bytes)),
                }
            }
            Ok(tools)
        }
        "user" => {
            let content = value
                .get("message")
                .and_then(|message| message.get("content"))
                .and_then(Value::as_array)
                .ok_or_else(stream_rejected)?;
            for block in content {
                match field(block, "type")? {
                    "text" | "tool_result" => {}
                    _ => return Err(unknown_event(bytes)),
                }
            }
            Ok(Vec::new())
        }
        "result" => {
            let (success, session) = claude_result(&value, bytes)?;
            terminal_session = Some(session);
            Ok(vec![AgentStreamEvent::Completed { success }])
        }
        _ => Err(unknown_event(bytes)),
    }?;
    Ok((events, terminal_session))
}

fn codex_record(model_id: &ModelField, bytes: &[u8]) -> Result<Option<AgentStreamEvent>> {
    let value = event_value(bytes)?;
    match field(&value, "type")? {
        "thread.started" => {
            Ok(Some(started(model_id, CODEX_CLI_VERSION, field(&value, "thread_id")?)?))
        }
        "turn.started" => Ok(None),
        "turn.completed" => Ok(Some(AgentStreamEvent::Completed { success: true })),
        "turn.failed" | "error" => Ok(Some(AgentStreamEvent::Completed { success: false })),
        phase @ ("item.started" | "item.updated" | "item.completed") => {
            let item = value.get("item").ok_or_else(stream_rejected)?;
            let kind = field(item, "type")?;
            match kind {
                "mcp_tool_call" if phase == "item.started" => {
                    Ok(Some(tool_use(field(item, "server")?, field(item, "tool")?)?))
                }
                "command_execution" | "web_search" if phase == "item.started" => {
                    Ok(Some(tool_use(CODEX_BUILTIN_SERVER, kind)?))
                }
                "collab_tool_call" if phase == "item.started" => {
                    Ok(Some(tool_use(CODEX_BUILTIN_SERVER, field(item, "tool")?)?))
                }
                "file_change" if phase == "item.completed" => {
                    Ok(Some(tool_use(CODEX_BUILTIN_SERVER, kind)?))
                }
                "error" if phase == "item.completed" => {
                    Ok(Some(AgentStreamEvent::Completed { success: false }))
                }
                "mcp_tool_call" | "command_execution" | "file_change" | "agent_message"
                | "reasoning" | "collab_tool_call" | "web_search" | "todo_list" | "error" => {
                    Ok(None)
                }
                _ => Err(unknown_event(bytes)),
            }
        }
        _ => Err(unknown_event(bytes)),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentLaunchRequest {
    input: AgentRunInput,
    available_models: Vec<ModelField>,
    environment: Vec<(String, String)>,
}

impl AgentLaunchRequest {
    pub fn new(
        input: AgentRunInput,
        available_models: Vec<ModelField>,
        environment: Vec<(String, String)>,
    ) -> Result<Self> {
        input.validate()?;
        if available_models.is_empty()
            || available_models.len() > MAX_AVAILABLE_MODELS
            || environment.len() > MAX_GUEST_ENVIRONMENT_ENTRIES
            || environment.iter().enumerate().any(|(index, (key, value))| {
                !GUEST_ENVIRONMENT_KEYS.contains(&key.as_str())
                    || value.is_empty()
                    || value.len() > MAX_GUEST_ENVIRONMENT_VALUE_BYTES
                    || value.bytes().any(|byte| byte == 0)
                    || environment[..index].iter().any(|(seen, _)| seen == key)
            })
        {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        Ok(Self { input, available_models, environment })
    }

    pub fn input(&self) -> &AgentRunInput {
        &self.input
    }

    pub fn with_environment(&self, environment: Vec<(String, String)>) -> Result<Self> {
        Self::new(self.input.clone(), self.available_models.clone(), environment)
    }

    pub fn supports_model(&self, model: &ModelField) -> bool {
        self.available_models.contains(model)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentResumeRequest {
    launch: AgentLaunchRequest,
}

impl AgentResumeRequest {
    pub fn new(launch: AgentLaunchRequest) -> Self {
        Self { launch }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestStdinMode {
    ClosedAfterPayload,
    Interactive,
}

#[derive(Clone, PartialEq, Eq)]
pub struct GuestCommandSpec {
    pub program: &'static str,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
    pub stdin: Vec<u8>,
    pub stdin_mode: GuestStdinMode,
    pub input: AgentRunInput,
    pub resume_session: Option<CliSessionId>,
}

pub enum PoolSwitchOutcome {
    Continue(Vec<AgentStreamEvent>),
    Resume { events: Vec<AgentStreamEvent>, account_id: AccountId, command: Box<GuestCommandSpec> },
    Waiting(Vec<AgentStreamEvent>),
}

fn credential_unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::AccountCredentialUnavailable }
}

async fn resume_for_account(
    driver: &dyn AgentCliDriver,
    session_id: &CliSessionId,
    account_id: &AccountId,
    request_for_account: impl FnOnce(&AccountId) -> Result<AgentResumeRequest>,
) -> Result<GuestCommandSpec> {
    let request = request_for_account(account_id).map_err(|_| credential_unavailable())?;
    driver.resume_session(session_id, &request).await
}

pub trait AgentCliDriver: Send + Sync {
    fn guest_launch(&self, request: &AgentLaunchRequest) -> Result<GuestCommandSpec>;
    fn parse_event(&self, bytes: &[u8]) -> Result<AgentStreamEvent>;
    fn parse_record(&self, bytes: &[u8]) -> Result<(Vec<AgentStreamEvent>, Option<CliSessionId>)> {
        self.parse_event(bytes).map(|event| (vec![event], None))
    }
    fn resume_session(
        &self,
        session_id: &CliSessionId,
        request: &AgentResumeRequest,
    ) -> AgentRunFuture<GuestCommandSpec>;
}

fn checked_model(model_id: &ModelField, request: &AgentLaunchRequest) -> Result<()> {
    if !request.supports_model(model_id) {
        return Err(rejected(AgentToolingRejection::ModelUnavailable));
    }
    Ok(())
}

fn checked_environment(
    request: &AgentLaunchRequest,
    allowed_key: &str,
) -> Result<Option<AccountId>> {
    let config_key = match allowed_key {
        CLAUDE_ENV_KEY => CLAUDE_CONFIG_DIR_KEY,
        CODEX_ENV_KEY => CODEX_HOME_KEY,
        _ => return Err(rejected(AgentToolingRejection::ProtocolRejected)),
    };
    if request
        .environment
        .iter()
        .any(|(key, _)| key != allowed_key && key != config_key && key != GUEST_EGRESS_ACCOUNT_KEY)
    {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    request
        .environment
        .iter()
        .find(|(key, _)| key == GUEST_EGRESS_ACCOUNT_KEY)
        .map(|(_, value)| {
            AccountId::try_from(value.clone())
                .map_err(|_| rejected(AgentToolingRejection::ProtocolRejected))
        })
        .transpose()
}

#[derive(Debug, Clone)]
pub struct ClaudeCodeDriver {
    model_id: ModelField,
}

impl ClaudeCodeDriver {
    pub fn new(model_id: ModelField) -> Self {
        Self { model_id }
    }

    fn command(
        &self,
        request: &AgentLaunchRequest,
        session_id: Option<&CliSessionId>,
    ) -> Result<GuestCommandSpec> {
        checked_model(&self.model_id, request)?;
        let egress_account = checked_environment(request, CLAUDE_ENV_KEY)?;
        let arguments = vec![
            "-p".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--verbose".to_owned(),
            "--model".to_owned(),
            self.model_id.as_str().to_owned(),
            "--fallback-model".to_owned(),
            self.model_id.as_str().to_owned(),
            "--mcp-config".to_owned(),
            serde_json::json!({
                "mcpServers": {
                    "gitvane": {
                        "command": GUEST_MCP_RELAY,
                        "args": [],
                    }
                }
            })
            .to_string(),
            "--strict-mcp-config".to_owned(),
            "--setting-sources".to_owned(),
            "user".to_owned(),
            "--allowedTools".to_owned(),
            "mcp__gitvane__*".to_owned(),
            "--tools".to_owned(),
            String::new(),
            "--permission-mode".to_owned(),
            "dontAsk".to_owned(),
            "--permission-prompts".to_owned(),
            "none".to_owned(),
        ];
        let mut environment = request.environment.clone();
        if let Some(account) = egress_account {
            environment.push((
                ANTHROPIC_BASE_URL_KEY.to_owned(),
                format!("{GUEST_EGRESS_BASE_URL}/anthropic/{}", account.as_str()),
            ));
        }
        Ok(GuestCommandSpec {
            program: CLAUDE_PROGRAM,
            arguments,
            environment,
            stdin: guest_stdin(&request.input)?,
            stdin_mode: GuestStdinMode::ClosedAfterPayload,
            input: request.input.clone(),
            resume_session: session_id.cloned(),
        })
    }
}

impl AgentCliDriver for ClaudeCodeDriver {
    fn guest_launch(&self, request: &AgentLaunchRequest) -> Result<GuestCommandSpec> {
        self.command(request, None)
    }

    fn parse_event(&self, bytes: &[u8]) -> Result<AgentStreamEvent> {
        let (mut events, _) = claude_record(&self.model_id, bytes)?;
        if events.len() != 1 {
            return Err(stream_rejected());
        }
        events.pop().ok_or_else(stream_rejected)
    }

    fn parse_record(&self, bytes: &[u8]) -> Result<(Vec<AgentStreamEvent>, Option<CliSessionId>)> {
        claude_record(&self.model_id, bytes)
    }

    fn resume_session(
        &self,
        session_id: &CliSessionId,
        request: &AgentResumeRequest,
    ) -> AgentRunFuture<GuestCommandSpec> {
        let result = self.command(&request.launch, Some(session_id));
        Box::pin(async move { result })
    }
}

#[derive(Debug, Clone)]
pub struct CodexDriver {
    model_id: ModelField,
    local_provider: Option<CodexLocalProvider>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexLocalProvider {
    Ollama,
    LmStudio,
}

impl CodexLocalProvider {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::LmStudio => "lmstudio",
        }
    }
}

impl CodexDriver {
    pub fn new(model_id: ModelField, local_provider: Option<CodexLocalProvider>) -> Self {
        Self { model_id, local_provider }
    }

    fn command(
        &self,
        request: &AgentLaunchRequest,
        session_id: Option<&CliSessionId>,
    ) -> Result<GuestCommandSpec> {
        checked_model(&self.model_id, request)?;
        let egress_account = checked_environment(request, CODEX_ENV_KEY)?;
        let mut arguments = vec![
            "-c".to_owned(),
            "approval_policy=\"never\"".to_owned(),
            "-c".to_owned(),
            CODEX_APPS_DISABLED.to_owned(),
            "-c".to_owned(),
            format!("mcp_servers.gitvane.command=\"{GUEST_MCP_RELAY}\""),
            "-c".to_owned(),
            "mcp_servers.gitvane.args=[]".to_owned(),
            "exec".to_owned(),
            "--json".to_owned(),
            "--model".to_owned(),
            self.model_id.as_str().to_owned(),
            "--sandbox".to_owned(),
            "workspace-write".to_owned(),
        ];
        if let Some(account) = egress_account {
            let backend = format!(
                "{GUEST_EGRESS_TLS_BASE_URL}/{GUEST_CHATGPT_ROUTE}/{}/{CHATGPT_BACKEND_PATH}",
                account.as_str()
            );
            arguments.splice(
                0..0,
                [
                    "-c".to_owned(),
                    format!("openai_base_url=\"{backend}/{CHATGPT_CODEX_PATH}\""),
                    "-c".to_owned(),
                    format!("chatgpt_base_url=\"{backend}\""),
                ],
            );
        }
        if let Some(provider) = self.local_provider {
            arguments.extend([
                "--oss".to_owned(),
                "--local-provider".to_owned(),
                provider.as_str().to_owned(),
            ]);
        }
        arguments.push(CODEX_STDIN_ARGUMENT.to_owned());
        Ok(GuestCommandSpec {
            program: CODEX_PROGRAM,
            arguments,
            environment: request.environment.clone(),
            stdin: guest_stdin(&request.input)?,
            stdin_mode: GuestStdinMode::ClosedAfterPayload,
            input: request.input.clone(),
            resume_session: session_id.cloned(),
        })
    }
}

impl AgentCliDriver for CodexDriver {
    fn guest_launch(&self, request: &AgentLaunchRequest) -> Result<GuestCommandSpec> {
        self.command(request, None)
    }

    fn parse_event(&self, bytes: &[u8]) -> Result<AgentStreamEvent> {
        codex_record(&self.model_id, bytes)?.ok_or_else(stream_rejected)
    }

    fn parse_record(&self, bytes: &[u8]) -> Result<(Vec<AgentStreamEvent>, Option<CliSessionId>)> {
        Ok((codex_record(&self.model_id, bytes)?.into_iter().collect(), None))
    }

    fn resume_session(
        &self,
        session_id: &CliSessionId,
        request: &AgentResumeRequest,
    ) -> AgentRunFuture<GuestCommandSpec> {
        let result = self.command(&request.launch, Some(session_id));
        Box::pin(async move { result })
    }
}

pub struct AgentCliStream<'a> {
    driver: &'a dyn AgentCliDriver,
    expected_session: Option<CliSessionId>,
    started: bool,
    terminal: bool,
    successful: bool,
    cancelled: bool,
    failed: bool,
    waiting_for_account: bool,
    record_count: usize,
    byte_count: usize,
}

impl<'a> AgentCliStream<'a> {
    pub fn new(driver: &'a dyn AgentCliDriver, expected_session: Option<CliSessionId>) -> Self {
        Self {
            driver,
            expected_session,
            started: false,
            terminal: false,
            successful: false,
            cancelled: false,
            failed: false,
            waiting_for_account: false,
            record_count: 0,
            byte_count: 0,
        }
    }

    pub fn push_line(&mut self, bytes: &[u8]) -> Result<Vec<AgentStreamEvent>> {
        if self.cancelled {
            return Err(rejected(AgentToolingRejection::Cancelled));
        }
        if self.terminal || self.failed || self.waiting_for_account {
            return Err(stream_rejected());
        }
        let result = (|| {
            let record_count = self
                .record_count
                .checked_add(1)
                .ok_or_else(|| rejected(AgentToolingRejection::LimitExceeded))?;
            let byte_count = self
                .byte_count
                .checked_add(bytes.len())
                .ok_or_else(|| rejected(AgentToolingRejection::LimitExceeded))?;
            if record_count > MAX_CLI_STREAM_RECORDS || byte_count > MAX_CLI_STREAM_BYTES {
                return Err(rejected(AgentToolingRejection::LimitExceeded));
            }
            self.record_count = record_count;
            self.byte_count = byte_count;
            let (events, terminal_session) = self.driver.parse_record(bytes)?;
            for event in &events {
                match event {
                    AgentStreamEvent::Started { session_id, .. } => {
                        if self.started
                            || self
                                .expected_session
                                .as_ref()
                                .is_some_and(|expected| expected != session_id)
                        {
                            return Err(rejected(AgentToolingRejection::ProtocolRejected));
                        }
                        self.started = true;
                        self.expected_session = Some(session_id.clone());
                    }
                    AgentStreamEvent::Completed { success } => {
                        if !self.started
                            || self.terminal
                            || terminal_session.as_ref().is_some_and(|session| {
                                self.expected_session.as_ref() != Some(session)
                            })
                        {
                            return Err(rejected(AgentToolingRejection::ProtocolRejected));
                        }
                        self.terminal = true;
                        self.successful = *success;
                    }
                    _ if !self.started || self.terminal => return Err(stream_rejected()),
                    _ => {}
                }
            }
            if !self.started {
                return Err(stream_rejected());
            }
            Ok(events)
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub async fn push_line_with_pool(
        &mut self,
        bytes: &[u8],
        lease: &mut AccountLeaseGuard,
        package: &PoolPackage,
        request_for_account: impl FnOnce(&AccountId) -> Result<AgentResumeRequest>,
    ) -> Result<PoolSwitchOutcome> {
        let events = self.push_line(bytes)?;
        let Some(signal) = events.iter().find_map(|event| match event {
            AgentStreamEvent::Limit(signal) => Some(signal),
            _ => None,
        }) else {
            return Ok(PoolSwitchOutcome::Continue(events));
        };
        let session_id = self.expected_session.as_ref().ok_or_else(stream_rejected)?.clone();
        let admission = lease.limited(package, signal)?;
        let PoolAdmission::Leased(next) = admission else {
            self.waiting_for_account = true;
            return Ok(PoolSwitchOutcome::Waiting(events));
        };
        let command = match resume_for_account(
            self.driver,
            &session_id,
            &next.account_id,
            request_for_account,
        )
        .await
        {
            Ok(command) => command,
            Err(error) => {
                lease.release()?;
                self.waiting_for_account = true;
                return Err(error);
            }
        };
        *self = Self::new(self.driver, Some(session_id));
        Ok(PoolSwitchOutcome::Resume {
            events,
            account_id: next.account_id,
            command: Box::new(command),
        })
    }

    pub async fn resume_after_cooldown(
        &mut self,
        lease: &mut AccountLeaseGuard,
        package: &PoolPackage,
        request_for_account: impl FnOnce(&AccountId) -> Result<AgentResumeRequest>,
    ) -> Result<PoolSwitchOutcome> {
        if !self.waiting_for_account {
            return Err(stream_rejected());
        }
        let PoolAdmission::Leased(next) = lease.resume(package)? else {
            return Ok(PoolSwitchOutcome::Waiting(Vec::new()));
        };
        let session_id = self.expected_session.as_ref().ok_or_else(stream_rejected)?.clone();
        let command = match resume_for_account(
            self.driver,
            &session_id,
            &next.account_id,
            request_for_account,
        )
        .await
        {
            Ok(command) => command,
            Err(error) => {
                lease.release()?;
                return Err(error);
            }
        };
        *self = Self::new(self.driver, Some(session_id));
        Ok(PoolSwitchOutcome::Resume {
            events: Vec::new(),
            account_id: next.account_id,
            command: Box::new(command),
        })
    }

    pub fn cancel(&mut self) {
        if !self.terminal {
            self.cancelled = true;
        }
    }

    pub fn finish(&self) -> Result<()> {
        if self.cancelled {
            return Err(rejected(AgentToolingRejection::Cancelled));
        }
        if self.failed || !self.started || !self.terminal || !self.successful {
            return Err(stream_rejected());
        }
        Ok(())
    }
}
