use std::fmt;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum AgentToolingRejection {
    #[error("agent tool call was denied")]
    Denied,
    #[error("retrieval tools cannot be granted with the team document edge tool")]
    RetrievalWithDocumentEdge,
    #[error("agent tool grant is stale")]
    StaleGrant,
    #[error("agent tool call timed out")]
    TimedOut,
    #[error("agent tool call was cancelled")]
    Cancelled,
    #[error("agent tool result was rejected")]
    RejectedResult,
    #[error("agent tool path was rejected")]
    PathRejected,
    #[error("agent tool object id was rejected")]
    OidRejected,
    #[error("agent tool line range was rejected")]
    RangeRejected,
    #[error("agent tool model was rejected")]
    ModelRejected,
    #[error("agent tool model is unavailable")]
    ModelUnavailable,
    #[error("agent tool limit was exceeded")]
    LimitExceeded,
    #[error("agent tool protocol was rejected")]
    ProtocolRejected,
    #[error("a signed-in host CLI profile is required")]
    HostProfileRequired,
    #[error("the host key run requires a nonempty key value and base URL")]
    HostKeyCredentialInvalid,
    #[error("this host CLI program does not support key runs")]
    HostKeyProgramUnsupported,
    #[error("the host key run requires its own empty private configuration directory")]
    HostKeyConfigurationRejected,
    #[error("agent tool stream was rejected: {cause}")]
    StreamRejected { cause: AgentStreamRejection },
    #[error("agent tool server activation was rejected")]
    ServerActivationRejected,
    #[error("agent tool server launch was rejected")]
    ServerLaunchRejected,
    #[error("the tool call no longer waits for an answer, or it is not the call that was shown")]
    CallNotWaiting,
    #[error(
        "the only account for this model is paid by API key and agents may not use it on their own"
    )]
    KeyAccountAnswerRequired,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AgentStreamRejection {
    #[error("a record is empty or exceeds the record size limit")]
    RecordSize,
    #[error("a record is not JSON")]
    RecordNotJson,
    #[error("the stream exceeds its record or byte limit")]
    StreamLimit,
    #[error("{record} record field {field} is missing or invalid")]
    Field { record: AgentStreamRecord, field: AgentStreamField },
    #[error("{record} record field {field} is out of range")]
    OutOfRange { record: AgentStreamRecord, field: AgentStreamField },
    #[error("{record} record arrived {transition}")]
    Transition { record: AgentStreamRecord, transition: AgentStreamTransition },
    #[error("{record} record does not map to exactly one event")]
    EventCount { record: AgentStreamRecord },
    #[error("stream ended {ending}")]
    Ending { ending: AgentStreamEnding },
    #[error("stream has no session")]
    SessionMissing,
    #[error("Antigravity used one of its own tools, which GitVane does not allow")]
    BuiltInTool,
    #[error("unknown event sha256:{sha256}")]
    UnknownEvent { sha256: CliEventDigest },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentStreamRecord {
    ThreadStarted,
    TurnStarted,
    TurnCompleted,
    TurnFailed,
    Error,
    ItemStarted,
    ItemUpdated,
    ItemCompleted,
    System,
    Assistant,
    User,
    Result,
    RateLimitEvent,
    ToolProgress,
    ToolUseSummary,
    AuthStatus,
    PromptSuggestion,
    ConversationReset,
    StreamEvent,
    AntigravityInit,
    AntigravityStep,
    AntigravityResult,
    Unclassified,
}

impl AgentStreamRecord {
    pub const ALL: [Self; 23] = [
        Self::ThreadStarted,
        Self::TurnStarted,
        Self::TurnCompleted,
        Self::TurnFailed,
        Self::Error,
        Self::ItemStarted,
        Self::ItemUpdated,
        Self::ItemCompleted,
        Self::System,
        Self::Assistant,
        Self::User,
        Self::Result,
        Self::RateLimitEvent,
        Self::ToolProgress,
        Self::ToolUseSummary,
        Self::AuthStatus,
        Self::PromptSuggestion,
        Self::ConversationReset,
        Self::StreamEvent,
        Self::AntigravityInit,
        Self::AntigravityStep,
        Self::AntigravityResult,
        Self::Unclassified,
    ];

    pub fn classify(kind: &str) -> Self {
        match kind {
            "thread.started" => Self::ThreadStarted,
            "turn.started" => Self::TurnStarted,
            "turn.completed" => Self::TurnCompleted,
            "turn.failed" => Self::TurnFailed,
            "error" => Self::Error,
            "item.started" => Self::ItemStarted,
            "item.updated" => Self::ItemUpdated,
            "item.completed" => Self::ItemCompleted,
            "system" => Self::System,
            "assistant" => Self::Assistant,
            "user" => Self::User,
            "result" => Self::Result,
            "rate_limit_event" => Self::RateLimitEvent,
            "tool_progress" => Self::ToolProgress,
            "tool_use_summary" => Self::ToolUseSummary,
            "auth_status" => Self::AuthStatus,
            "prompt_suggestion" => Self::PromptSuggestion,
            "conversation_reset" => Self::ConversationReset,
            "stream_event" => Self::StreamEvent,
            "antigravity.init" => Self::AntigravityInit,
            "antigravity.step_update" => Self::AntigravityStep,
            "antigravity.result" => Self::AntigravityResult,
            _ => Self::Unclassified,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ThreadStarted => "thread.started",
            Self::TurnStarted => "turn.started",
            Self::TurnCompleted => "turn.completed",
            Self::TurnFailed => "turn.failed",
            Self::Error => "error",
            Self::ItemStarted => "item.started",
            Self::ItemUpdated => "item.updated",
            Self::ItemCompleted => "item.completed",
            Self::System => "system",
            Self::Assistant => "assistant",
            Self::User => "user",
            Self::Result => "result",
            Self::RateLimitEvent => "rate_limit_event",
            Self::ToolProgress => "tool_progress",
            Self::ToolUseSummary => "tool_use_summary",
            Self::AuthStatus => "auth_status",
            Self::PromptSuggestion => "prompt_suggestion",
            Self::ConversationReset => "conversation_reset",
            Self::StreamEvent => "stream_event",
            Self::AntigravityInit => "antigravity.init",
            Self::AntigravityStep => "antigravity.step_update",
            Self::AntigravityResult => "antigravity.result",
            Self::Unclassified => "unclassified",
        }
    }
}

impl fmt::Display for AgentStreamRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentStreamField {
    Type,
    ThreadId,
    Item,
    Server,
    Tool,
    Text,
    Subtype,
    Model,
    ClaudeCodeVersion,
    SessionId,
    IsError,
    ErrorStatus,
    Message,
    Content,
    Name,
    Usage,
    InputTokens,
    OutputTokens,
    CachedInputTokens,
    CacheReadInputTokens,
    CacheCreationInputTokens,
    TotalCostUsd,
    Event,
    Init,
    StepUpdate,
    Result,
    ConversationId,
    StepType,
    State,
    ToolName,
    Status,
    Response,
    CacheReadTokens,
    RateLimitInfo,
    ResetsAt,
}

impl AgentStreamField {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::ThreadId => "thread_id",
            Self::Item => "item",
            Self::Server => "server",
            Self::Tool => "tool",
            Self::Text => "text",
            Self::Subtype => "subtype",
            Self::Model => "model",
            Self::ClaudeCodeVersion => "claude_code_version",
            Self::SessionId => "session_id",
            Self::IsError => "is_error",
            Self::ErrorStatus => "error_status",
            Self::Message => "message",
            Self::Content => "content",
            Self::Name => "name",
            Self::Usage => "usage",
            Self::InputTokens => "input_tokens",
            Self::OutputTokens => "output_tokens",
            Self::CachedInputTokens => "cached_input_tokens",
            Self::CacheReadInputTokens => "cache_read_input_tokens",
            Self::CacheCreationInputTokens => "cache_creation_input_tokens",
            Self::TotalCostUsd => "total_cost_usd",
            Self::Event => "event",
            Self::Init => "init",
            Self::StepUpdate => "step_update",
            Self::Result => "result",
            Self::ConversationId => "conversation_id",
            Self::StepType => "step_type",
            Self::State => "state",
            Self::ToolName => "tool_name",
            Self::Status => "status",
            Self::Response => "response",
            Self::CacheReadTokens => "cache_read_tokens",
            Self::RateLimitInfo => "rate_limit_info",
            Self::ResetsAt => "resetsAt",
        }
    }
}

impl fmt::Display for AgentStreamField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum AgentStreamTransition {
    #[error("before the stream started")]
    BeforeStart,
    #[error("after the stream had started")]
    RepeatedStart,
    #[error("with a different session")]
    SessionMismatch,
    #[error("after the terminal record")]
    AfterTerminal,
    #[error("after a rejected record")]
    AfterRejection,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum AgentStreamEnding {
    #[error("before the stream started")]
    NotStarted,
    #[error("without a terminal record")]
    WithoutTerminal,
    #[error("after a rejected record")]
    AfterRejection,
    #[error("with an unsuccessful terminal record")]
    Unsuccessful,
    #[error("with a successful terminal record where a limit was expected")]
    Successful,
    #[error("without a completed turn")]
    WithoutCompletedTurn,
    #[error("without an agent reply")]
    WithoutReply,
}

pub const CLI_EVENT_DIGEST_BYTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct CliEventDigest([u8; CLI_EVENT_DIGEST_BYTES]);

impl CliEventDigest {
    pub fn new(bytes: [u8; CLI_EVENT_DIGEST_BYTES]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for CliEventDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}
