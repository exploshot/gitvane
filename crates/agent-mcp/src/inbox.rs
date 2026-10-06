use crate::broker::{ToolBroker, ToolReadSource};
use serde_json::{Value, json};
use shared_errors::{AgentBusRejection, AgentToolingRejection, Error, Result};
use shared_types::agent_bus::{
    BusDelivery, BusDeliveryId, BusMcpTool, BusMessage, BusPageRequest, BusPrincipalId, BusReceipt,
    DeliveryState, McpInboxAckRequest, McpInboxListRequest, McpInboxReadRequest,
    McpMessageSendRequest, McpMessageSendResponse, SendBusMessageRequest,
};
use shared_types::agent_tooling::RunToolGrant;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use store::StoredBusRunPrincipal;
use tokio::sync::watch;
use workspace_runtime::agent_bus::BusService;

pub const MCP_INBOX_MAX_PAGE: u32 = 16;
pub const MCP_INBOX_MIN_PAGE: u32 = 1;
pub const MCP_MESSAGE_MAX_BODY_BYTES: usize = 24_576;
pub const INBOX_DOORBELL_NOTICE: &str = "GitVane inbox changed. Call inbox_list to inspect.";
const INBOX_START_SEQUENCE: i64 = 0;
const JSON_RPC_VERSION: &str = "2.0";
const DOORBELL_METHOD: &str = "notifications/message";
const DOORBELL_LEVEL: &str = "info";

pub fn doorbell_message(revision: u64) -> Value {
    json!({
        "jsonrpc": JSON_RPC_VERSION,
        "method": DOORBELL_METHOD,
        "params": {
            "level": DOORBELL_LEVEL,
            "data": INBOX_DOORBELL_NOTICE,
            "_meta": { "revision": revision },
        },
    })
}

fn invalid() -> Error {
    Error::AgentBus { reason: AgentBusRejection::InvalidReference }
}

fn denied() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::Denied }
}

fn now_ms() -> Result<i64> {
    let duration = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| invalid())?;
    i64::try_from(duration.as_millis()).map_err(|_| invalid())
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| invalid())
}

fn encode<T: serde::Serialize>(value: T) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| invalid())
}

pub struct BusInbox<S> {
    broker: Arc<ToolBroker<S>>,
    bus: BusService,
    binding: StoredBusRunPrincipal,
}

pub struct BusDoorbell {
    bus: BusService,
    subscription_id: u64,
    changes: watch::Receiver<u64>,
    stopped: watch::Receiver<bool>,
}

impl BusDoorbell {
    pub async fn changed(&mut self) -> Result<Option<u64>> {
        tokio::select! {
            changed = self.changes.changed() => {
                changed.map_err(|_| Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })?;
                Ok(Some(*self.changes.borrow_and_update()))
            }
            stopped = self.stopped.changed() => {
                stopped.map_err(|_| Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })?;
                if *self.stopped.borrow_and_update() { Ok(None) } else { Err(invalid()) }
            }
        }
    }
}

impl Drop for BusDoorbell {
    fn drop(&mut self) {
        if let Err(error) = self.bus.finish_subscription(self.subscription_id) {
            eprintln!("agent inbox subscription cleanup failed: {error}");
        }
    }
}

impl<S: ToolReadSource> BusInbox<S> {
    pub fn new(
        broker: Arc<ToolBroker<S>>,
        bus: BusService,
        binding: StoredBusRunPrincipal,
    ) -> Self {
        Self { broker, bus, binding }
    }

    pub async fn authorize(&self, grant: &RunToolGrant) -> Result<bool> {
        Ok(self.binding.principal_id == grant.run_id().to_hex()
            && !self.binding.owner_instance.is_empty()
            && self.broker.authorize_bus(grant).await?)
    }

    pub async fn doorbell(&self, grant: &RunToolGrant) -> Result<BusDoorbell> {
        if !self.authorize(grant).await? {
            return Err(denied());
        }
        let (subscription, changes, stopped) = self
            .bus
            .subscribe(BusPrincipalId(self.binding.principal_id.clone()), INBOX_START_SEQUENCE)?;
        Ok(BusDoorbell {
            bus: self.bus.clone(),
            subscription_id: subscription.subscription_id,
            changes,
            stopped,
        })
    }

    pub async fn execute(
        &self,
        grant: &RunToolGrant,
        tool: BusMcpTool,
        arguments: Value,
    ) -> Result<Value> {
        if !self.authorize(grant).await? {
            return Err(denied());
        }
        let principal = BusPrincipalId(self.binding.principal_id.clone());
        match tool {
            BusMcpTool::InboxList => {
                let request: McpInboxListRequest = decode(arguments)?;
                if request.limit < MCP_INBOX_MIN_PAGE || request.limit > MCP_INBOX_MAX_PAGE {
                    return Err(invalid());
                }
                encode(
                    self.bus
                        .page(
                            principal.clone(),
                            BusPageRequest {
                                recipient: principal,
                                after_seq: request.after_seq,
                                limit: request.limit,
                            },
                        )
                        .await?,
                )
            }
            BusMcpTool::InboxRead => {
                let request: McpInboxReadRequest = decode(arguments)?;
                if self
                    .bus
                    .delivery_body_bytes(principal.clone(), request.delivery_id.clone())
                    .await?
                    > MCP_MESSAGE_MAX_BODY_BYTES
                {
                    return Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge });
                }
                let delivery = self
                    .bus
                    .claim(
                        principal.clone(),
                        self.binding.owner_instance.clone(),
                        grant.fence(),
                        Some(request.delivery_id),
                    )
                    .await?
                    .ok_or_else(invalid)?;
                if delivery.body.len() > MCP_MESSAGE_MAX_BODY_BYTES {
                    return Err(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable });
                }
                encode(BusDelivery {
                    id: BusDeliveryId(delivery.delivery_id),
                    message: BusMessage {
                        seq: delivery.seq,
                        id: delivery.message_id,
                        thread_id: delivery.thread_id,
                        sender: BusPrincipalId(delivery.sender_id),
                        provenance: delivery.provenance,
                        kind: delivery.kind,
                        body: delivery.body,
                        sent_at_ms: delivery.sent_at_ms,
                    },
                    recipient: principal,
                    state: DeliveryState::Leased,
                    attempts: delivery.attempts,
                    claim_generation: delivery.claim_generation,
                    leased_until_ms: delivery.leased_until_ms,
                    refusal_reason: None,
                })
            }
            BusMcpTool::InboxAck => {
                let request: McpInboxAckRequest = decode(arguments)?;
                self.bus
                    .ack(
                        principal,
                        self.binding.owner_instance.clone(),
                        grant.fence(),
                        request.delivery_id.clone(),
                        request.claim_generation,
                    )
                    .await?;
                encode(BusReceipt {
                    delivery_id: request.delivery_id,
                    state: DeliveryState::Acked,
                    at_ms: now_ms()?,
                })
            }
            BusMcpTool::MessageSend => {
                let request: McpMessageSendRequest = decode(arguments)?;
                if request.body.len() > MCP_MESSAGE_MAX_BODY_BYTES {
                    return Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge });
                }
                let outcome = self
                    .bus
                    .send(
                        principal,
                        SendBusMessageRequest {
                            thread_id: request.thread_id,
                            recipients: request.recipients,
                            kind: request.kind,
                            body: request.body,
                            idempotency_key: request.idempotency_key,
                            parent_message_id: request.parent_message_id,
                        },
                    )
                    .await?;
                encode(McpMessageSendResponse {
                    message_id: outcome.message_id,
                    seq: outcome.seq,
                    duplicate: outcome.duplicate,
                    refused_recipients: outcome
                        .refusals
                        .into_iter()
                        .map(|receipt| BusPrincipalId(receipt.recipient))
                        .collect(),
                })
            }
        }
    }
}
