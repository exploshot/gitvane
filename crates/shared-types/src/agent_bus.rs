use crate::{AgentRunId, RunGroupId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use specta::Type;

pub const INBOX_LIST_TOOL_NAME: &str = "inbox_list";
pub const INBOX_READ_TOOL_NAME: &str = "inbox_read";
pub const INBOX_ACK_TOOL_NAME: &str = "inbox_ack";
pub const MESSAGE_SEND_TOOL_NAME: &str = "message_send";

macro_rules! bus_id {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
        #[serde(transparent)]
        #[specta(transparent)]
        pub struct $name(pub String);
    };
}

bus_id!(BusPrincipalId);
bus_id!(BusThreadId);
bus_id!(BusMessageId);
bus_id!(BusDeliveryId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BusPrincipalKind {
    AgentRun,
    AgentSession,
    Human,
    ReviewThread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BusThreadKind {
    Handoff,
    Question,
    Review,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BusMessageKind {
    Note,
    Question,
    Answer,
    Handoff,
    ReviewRequest,
    ReviewReply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MailboxMode {
    Accept,
    Hold,
    Refuse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusMailbox {
    pub principal_id: BusPrincipalId,
    pub kind: BusPrincipalKind,
    pub mode: MailboxMode,
    pub revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    Pending,
    Held,
    Leased,
    Acked,
    Dead,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BusProvenance {
    Agent,
    Human,
    ReviewBridge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusAddress {
    pub principal_id: BusPrincipalId,
    pub run_id: Option<AgentRunId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusPrincipal {
    pub id: BusPrincipalId,
    pub kind: BusPrincipalKind,
    pub run_id: Option<AgentRunId>,
    pub run_group_id: Option<RunGroupId>,
    pub repository_id: Option<String>,
    pub created_at_ms: i64,
    pub retired_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusThread {
    pub id: BusThreadId,
    pub kind: BusThreadKind,
    pub repository_id: Option<String>,
    pub review_ref: Option<String>,
    pub created_at_ms: i64,
    pub closed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendBusMessageRequest {
    pub thread_id: BusThreadId,
    pub recipients: Vec<BusPrincipalId>,
    pub kind: BusMessageKind,
    pub body: String,
    pub idempotency_key: String,
    pub parent_message_id: Option<BusMessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusPageRequest {
    pub recipient: BusPrincipalId,
    pub after_seq: i64,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusPage {
    pub rows: Vec<BusDeliverySummary>,
    pub next_seq: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusConversationReceipt {
    pub id: BusDeliveryId,
    pub recipient: BusPrincipalId,
    pub state: DeliveryState,
    pub acked_at_ms: Option<i64>,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusConversationEntry {
    pub message: BusMessage,
    pub delivery: Option<BusConversationReceipt>,
    pub receipts: Vec<BusConversationReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusConversationPage {
    pub rows: Vec<BusConversationEntry>,
    pub next_seq: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusReceipt {
    pub delivery_id: BusDeliveryId,
    pub state: DeliveryState,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusChanged {
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusSubscription {
    pub subscription_id: u64,
    pub initial_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusReviewBridge {
    pub principal_id: BusPrincipalId,
    pub thread_id: BusThreadId,
    pub review_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BusLimits {
    pub max_body_bytes: u32,
    pub max_recipients: u32,
    pub max_page: u32,
    pub max_artifact_chunk_bytes: u32,
    pub max_pending_per_mailbox: u32,
    pub max_hops_per_thread: u32,
    pub max_sends_per_window: u32,
    pub send_window_ms: u64,
    pub lease_ms: u64,
    pub max_attempts: u32,
    pub poll_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpInboxListRequest {
    pub after_seq: i64,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpInboxReadRequest {
    pub delivery_id: BusDeliveryId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct McpInboxAckRequest {
    pub delivery_id: BusDeliveryId,
    pub claim_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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

pub trait BusMcpToolRegistrar {
    fn register<Request: DeserializeOwned + Type, Response: Serialize + Type>(
        &mut self,
        name: &'static str,
    );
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

    pub fn register<R: BusMcpToolRegistrar>(self, registrar: &mut R) {
        match self {
            Self::InboxList => registrar.register::<McpInboxListRequest, BusPage>(self.name()),
            Self::InboxRead => registrar.register::<McpInboxReadRequest, BusDelivery>(self.name()),
            Self::InboxAck => registrar.register::<McpInboxAckRequest, BusReceipt>(self.name()),
            Self::MessageSend => {
                registrar.register::<McpMessageSendRequest, McpMessageSendResponse>(self.name())
            }
        }
    }
}
