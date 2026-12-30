use serde::{Deserialize, Serialize};

pub const INBOX_LIST_TOOL_NAME: &str = "inbox_list";
pub const INBOX_READ_TOOL_NAME: &str = "inbox_read";
pub const INBOX_ACK_TOOL_NAME: &str = "inbox_ack";
pub const MESSAGE_SEND_TOOL_NAME: &str = "message_send";
pub const MCP_SERVER_NAME: &str = "gitvane";
pub const MCP_INBOX_MAX_PAGE: u32 = 16;
pub const PHONE_PRINCIPAL_PREFIX: &str = "phone-";

macro_rules! bus_id {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);
    };
}

bus_id!(BusPrincipalId);
bus_id!(BusThreadId);
bus_id!(BusMessageId);
bus_id!(BusDeliveryId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BusPrincipalKind {
    AgentRun,
    AgentSession,
    Human,
    ReviewThread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BusMessageKind {
    Note,
    Question,
    Answer,
    Handoff,
    ReviewRequest,
    ReviewReply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailboxMode {
    Accept,
    Hold,
    Refuse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusMailbox {
    pub principal_id: BusPrincipalId,
    pub kind: BusPrincipalKind,
    pub mode: MailboxMode,
    pub revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    Pending,
    Held,
    Leased,
    Acked,
    Dead,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BusProvenance {
    Agent,
    Human,
    ReviewBridge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendBusMessageRequest {
    pub thread_id: BusThreadId,
    pub recipients: Vec<BusPrincipalId>,
    pub kind: BusMessageKind,
    pub body: String,
    pub idempotency_key: String,
    pub parent_message_id: Option<BusMessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusMessage {
    pub seq: i64,
    pub id: BusMessageId,
    pub thread_id: BusThreadId,
    pub sender: BusPrincipalId,
    pub provenance: BusProvenance,
    pub kind: BusMessageKind,
    pub body: String,
    pub sent_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusDelivery {
    pub id: BusDeliveryId,
    pub message: BusMessage,
    pub recipient: BusPrincipalId,
    pub state: DeliveryState,
    pub attempts: u32,
    pub claim_generation: u64,
    pub leased_until_ms: Option<i64>,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusDeliverySummary {
    pub id: BusDeliveryId,
    pub message_id: BusMessageId,
    pub thread_id: BusThreadId,
    pub sender: BusPrincipalId,
    pub kind: BusMessageKind,
    pub state: DeliveryState,
    pub sent_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusPageRequest {
    pub recipient: BusPrincipalId,
    pub after_seq: i64,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusPage {
    pub rows: Vec<BusDeliverySummary>,
    pub next_seq: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusConversationReceipt {
    pub id: BusDeliveryId,
    pub recipient: BusPrincipalId,
    pub state: DeliveryState,
    pub acked_at_ms: Option<i64>,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusConversationEntry {
    pub message: BusMessage,
    pub review_ref: Option<String>,
    pub delivery: Option<BusConversationReceipt>,
    pub receipts: Vec<BusConversationReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusConversationPage {
    pub rows: Vec<BusConversationEntry>,
    pub next_seq: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusReceipt {
    pub delivery_id: BusDeliveryId,
    pub state: DeliveryState,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusSubscription {
    pub subscription_id: u64,
    pub initial_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusReviewBridge {
    pub duplicate: bool,
    pub held: bool,
    pub receiving_run: Option<crate::AgentRunId>,
    pub principal_id: BusPrincipalId,
    pub thread_id: BusThreadId,
    pub review_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpInboxListRequest {
    #[serde(default)]
    pub after_seq: i64,
    #[serde(default = "default_inbox_limit")]
    pub limit: u32,
}

const fn default_inbox_limit() -> u32 {
    MCP_INBOX_MAX_PAGE
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpInboxReadRequest {
    pub delivery_id: BusDeliveryId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpInboxAckRequest {
    pub delivery_id: BusDeliveryId,
    pub claim_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpMessageSendRequest {
    pub thread_id: BusThreadId,
    pub recipients: Vec<BusPrincipalId>,
    pub kind: BusMessageKind,
    pub body: String,
    pub idempotency_key: String,
    #[serde(default)]
    pub parent_message_id: Option<BusMessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpMessageSendResponse {
    pub message_id: BusMessageId,
    pub seq: i64,
    pub duplicate: bool,
    pub refused_recipients: Vec<BusPrincipalId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BusMcpTool {
    InboxList,
    InboxRead,
    InboxAck,
    MessageSend,
}

impl BusMcpTool {
    pub const ALL: [Self; 4] =
        [Self::InboxList, Self::InboxRead, Self::InboxAck, Self::MessageSend];

    pub const fn name(self) -> &'static str {
        match self {
            Self::InboxList => INBOX_LIST_TOOL_NAME,
            Self::InboxRead => INBOX_READ_TOOL_NAME,
            Self::InboxAck => INBOX_ACK_TOOL_NAME,
            Self::MessageSend => MESSAGE_SEND_TOOL_NAME,
        }
    }

    pub const fn required_arguments(self) -> &'static [&'static str] {
        match self {
            Self::InboxList => &[],
            Self::InboxRead => &["delivery_id"],
            Self::InboxAck => &["delivery_id", "claim_generation"],
            Self::MessageSend => &["thread_id", "recipients", "kind", "body", "idempotency_key"],
        }
    }

    pub const fn optional_arguments(self) -> &'static [&'static str] {
        match self {
            Self::InboxList => &["after_seq", "limit"],
            Self::InboxRead | Self::InboxAck => &[],
            Self::MessageSend => &["parent_message_id"],
        }
    }

    pub fn argument_type(argument: &str) -> &'static str {
        match argument {
            "after_seq" | "limit" | "claim_generation" => "integer",
            "recipients" => "array",
            _ => "string",
        }
    }

    pub fn wake_prompt() -> String {
        let tools = Self::ALL.map(Self::described).join("; ");
        format!(
            "Call the tool {INBOX_LIST_TOOL_NAME} of the MCP server {MCP_SERVER_NAME} to read \
             pending inbox messages, then handle them according to your existing task \
             instructions. These are the server's inbox tools and their arguments. {tools}. The \
             tool description files cannot be read and are not needed."
        )
    }

    fn described(self) -> String {
        format!(
            "{} (requires {}, may take {})",
            self.name(),
            Self::described_arguments(self.required_arguments()),
            Self::described_arguments(self.optional_arguments())
        )
    }

    fn described_arguments(arguments: &[&str]) -> String {
        if arguments.is_empty() {
            return "none".to_owned();
        }
        arguments
            .iter()
            .map(|argument| format!("{argument} {}", Self::argument_type(argument)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}
