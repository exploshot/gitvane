use crate::reply::{Failure, Output};
use crate::views;
use clap::{Subcommand, ValueEnum};
use serde::de::DeserializeOwned;
use shared_errors::{AgentBusRejection, Error};
use shared_types::agent_bus::{
    BusConversationPage, BusDelivery, BusDeliveryId, BusMessage, BusPageRequest, BusReceipt,
    BusReviewBridge, MailboxMode, SendBusMessageRequest,
};
use std::path::Path;
use std::sync::Arc;
use workspace_runtime::agent_bus::{BUS_MAX_PAGE, BUS_RECENT_PAGE_CURSOR, BusService};

const INBOX_ABOUT: &str = "List recent bus conversations or continue from a sequence";
const READ_ABOUT: &str = "Read a bus delivery addressed to the human principal";
const SEND_ABOUT: &str = "Send a bus message from a JSON request";
const ACK_ABOUT: &str = "Acknowledge a claimed bus delivery";
const MODE_ABOUT: &str = "Show or set the human mailbox mode";
const RELEASE_ABOUT: &str = "Release a held bus delivery";
const BRIDGE_ABOUT: &str = "Bridge a review comment to the bus";
const AFTER_SEQ_HELP: &str = "Continue after this message sequence";
const LIMIT_HELP: &str = "Maximum conversation entries in the page";
const DELIVERY_HELP: &str = "Bus delivery identifier";
const REQUEST_HELP: &str = "Typed bus send request as JSON";
const GENERATION_HELP: &str = "Claim generation required for acknowledgment";
const MODE_HELP: &str = "Set the human mailbox mode";
const REVIEW_REF_HELP: &str = "Review reference to bridge";
const COMMENT_ID_HELP: &str = "Stable review comment identifier";
const BODY_HELP: &str = "Review comment body";
const JSON_VALUE: &str = "JSON";
const REQUEST_INVALID: &str = "bus send request is invalid";
const INPUT_TOO_LARGE: &str = "bus JSON input exceeds the size limit";
const MAX_ESCAPED_BYTES_PER_BODY_BYTE: usize = 6;
const MAX_JSON_METADATA_BYTES: usize = 64 * 1024;
const MAX_JSON_INPUT_BYTES: usize =
    store::BUS_MESSAGE_MAX_BODY_BYTES * MAX_ESCAPED_BYTES_PER_BODY_BYTE + MAX_JSON_METADATA_BYTES;
const MAX_HUMAN_FIELD_CHARS: usize = 160;
const INBOX_COMMAND: &str = "agent.bus.inbox";
const READ_COMMAND: &str = "agent.bus.read";
const SEND_COMMAND: &str = "agent.bus.send";
const ACK_COMMAND: &str = "agent.bus.ack";
const MODE_COMMAND: &str = "agent.bus.mode";
const RELEASE_COMMAND: &str = "agent.bus.release";
const BRIDGE_COMMAND: &str = "agent.bus.bridge";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BusMode {
    Accept,
    Hold,
    Refuse,
}

impl From<BusMode> for MailboxMode {
    fn from(value: BusMode) -> Self {
        match value {
            BusMode::Accept => Self::Accept,
            BusMode::Hold => Self::Hold,
            BusMode::Refuse => Self::Refuse,
        }
    }
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum BusCommand {
    #[command(about = INBOX_ABOUT)]
    Inbox {
        #[arg(long, default_value_t = BUS_RECENT_PAGE_CURSOR, help = AFTER_SEQ_HELP)]
        after_seq: i64,
        #[arg(long, default_value_t = BUS_MAX_PAGE, help = LIMIT_HELP)]
        limit: u32,
    },
    #[command(about = READ_ABOUT)]
    Read {
        #[arg(value_parser = crate::parse_text, help = DELIVERY_HELP)]
        delivery_id: String,
    },
    #[command(about = SEND_ABOUT)]
    Send {
        #[arg(long, value_name = JSON_VALUE, value_parser = crate::parse_text, help = REQUEST_HELP)]
        request: String,
    },
    #[command(about = ACK_ABOUT)]
    Ack {
        #[arg(value_parser = crate::parse_text, help = DELIVERY_HELP)]
        delivery_id: String,
        #[arg(long, help = GENERATION_HELP)]
        claim_generation: u64,
    },
    #[command(about = MODE_ABOUT)]
    Mode {
        #[arg(long, value_enum, help = MODE_HELP)]
        set: Option<BusMode>,
    },
    #[command(about = RELEASE_ABOUT)]
    Release {
        #[arg(value_parser = crate::parse_text, help = DELIVERY_HELP)]
        delivery_id: String,
    },
    #[command(about = BRIDGE_ABOUT)]
    Bridge {
        #[arg(value_parser = crate::parse_text, help = REVIEW_REF_HELP)]
        review_ref: String,
        #[arg(value_parser = crate::parse_text, help = COMMENT_ID_HELP)]
        comment_id: String,
        #[arg(long, value_parser = crate::parse_text, help = BODY_HELP)]
        body: String,
    },
}

pub async fn run(command: BusCommand, root: &Path) -> Result<Output, Failure> {
    let store = Arc::new(store::open_cli_bus_sql_store(root)?);
    let service = BusService::new(store.bus()?);
    service.register_gui_human().await?;
    run_with_service(command, &service).await
}

pub async fn run_with_service(
    command: BusCommand,
    service: &BusService,
) -> Result<Output, Failure> {
    match command {
        BusCommand::Inbox { after_seq, limit } => {
            let page = service
                .gui_conversation_page(BusPageRequest {
                    recipient: service.gui_human()?,
                    after_seq,
                    limit,
                })
                .await?;
            Output::new(INBOX_COMMAND, &page, inbox_text(&page))
        }
        BusCommand::Read { delivery_id } => {
            let delivery = service.read_gui_delivery(BusDeliveryId(delivery_id)).await?;
            Output::new(READ_COMMAND, &delivery, delivery_text(&delivery))
        }
        BusCommand::Send { request } => {
            let request: SendBusMessageRequest = parse_request(&request)?;
            let message = service.send_gui(request).await?;
            Output::new(SEND_COMMAND, &message, message_text(&message))
        }
        BusCommand::Ack { delivery_id, claim_generation } => {
            let receipt =
                service.ack_gui_delivery(BusDeliveryId(delivery_id), claim_generation).await?;
            Output::new(ACK_COMMAND, &receipt, receipt_text(&receipt))
        }
        BusCommand::Mode { set } => {
            let human = service.gui_human()?;
            if let Some(mode) = set {
                service
                    .set_mailbox_mode_by_human(human.clone(), human.clone(), mode.into())
                    .await?;
            }
            let mode = service.gui_mailbox_mode().await?;
            Output::new(MODE_COMMAND, &mode, format!("{}\t{:?}", field(&human.0), mode))
        }
        BusCommand::Release { delivery_id } => {
            let delivery_id = BusDeliveryId(delivery_id);
            let human = service.gui_human()?;
            let released =
                service.release_held_by_human(human.clone(), delivery_id.clone()).await?;
            if !released {
                return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference }.into());
            }
            Output::new(
                RELEASE_COMMAND,
                &delivery_id,
                format!("{}\t{}\tPending", field(&delivery_id.0), field(&human.0)),
            )
        }
        BusCommand::Bridge { review_ref, comment_id, body } => {
            let bridge = service.bridge_review_comment(review_ref, comment_id, body).await?;
            Output::new(BRIDGE_COMMAND, &bridge, bridge_text(&bridge))
        }
    }
}

fn parse_request<T: DeserializeOwned>(payload: &str) -> Result<T, Failure> {
    if payload.len() > MAX_JSON_INPUT_BYTES {
        return Err(Error::Validation { reason: INPUT_TOO_LARGE.to_owned() }.into());
    }
    let mut deserializer = serde_json::Deserializer::from_str(payload);
    let value = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| Error::Validation { reason: format!("{REQUEST_INVALID}: {error}") })?;
    deserializer
        .end()
        .map_err(|error| Error::Validation { reason: format!("{REQUEST_INVALID}: {error}") })?;
    Ok(value)
}

fn field(value: &str) -> String {
    views::sanitize(&value.chars().take(MAX_HUMAN_FIELD_CHARS).collect::<String>())
}

fn message_text(message: &BusMessage) -> String {
    format!(
        "{}\t{}\t{}\t{:?}",
        field(&message.id.0),
        field(&message.sender.0),
        field(&message.thread_id.0),
        message.kind
    )
}

fn inbox_text(page: &BusConversationPage) -> String {
    page.rows
        .iter()
        .map(|entry| {
            let state = if let Some(delivery) = &entry.delivery {
                format!(
                    "{}:{}={:?}",
                    field(&delivery.id.0),
                    field(&delivery.recipient.0),
                    delivery.state
                )
            } else {
                entry
                    .receipts
                    .iter()
                    .map(|receipt| {
                        format!(
                            "{}:{}={:?}",
                            field(&receipt.id.0),
                            field(&receipt.recipient.0),
                            receipt.state
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            };
            format!("{}\t{}", message_text(&entry.message), state)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn delivery_text(delivery: &BusDelivery) -> String {
    format!(
        "{}\t{}\t{}\t{:?}\tclaim={}",
        field(&delivery.id.0),
        field(&delivery.message.sender.0),
        field(&delivery.recipient.0),
        delivery.state,
        delivery.claim_generation
    )
}

fn receipt_text(receipt: &BusReceipt) -> String {
    format!("{}\t{:?}", field(&receipt.delivery_id.0), receipt.state)
}

fn bridge_text(bridge: &BusReviewBridge) -> String {
    format!(
        "{}\t{}\t{}",
        field(&bridge.principal_id.0),
        field(&bridge.thread_id.0),
        field(&bridge.review_ref)
    )
}
