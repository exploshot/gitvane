use crate::copy;
use crate::reply::{Failure, Output};
use crate::target::Local;
use crate::views;
use clap::Subcommand;
use serde::de::DeserializeOwned;
use shared_errors::{AgentBusRejection, AgentRunError, Error};
use shared_types::agent_bus::{
    BusConversationPage, BusDelivery, BusDeliveryId, BusMailbox, BusMessage, BusPage,
    BusPageRequest, BusPrincipalId, BusReceipt, BusReviewBridge, MailboxMode,
    SendBusMessageRequest,
};
use shared_types::agent_runtime::AgentRunId;
use std::path::Path;
use std::sync::Arc;
use workspace_runtime::agent_bus::{BUS_MAX_PAGE, BUS_RECENT_PAGE_CURSOR, BusService};
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::local_review_bridge::{
    bridge_local_review, read_local_review_message, receiving_run,
};

const INBOX_ABOUT: &str = "List recent bus conversations or continue from a sequence";
const READ_ABOUT: &str = "Read a bus delivery addressed to the human principal";
const SEND_ABOUT: &str = "Send a bus message from a JSON request";
const ACK_ABOUT: &str = "Acknowledge a claimed bus delivery";
const MODE_ABOUT: &str = "Show or set the human mailbox mode";
const RELEASE_ABOUT: &str = "Release a held bus delivery";
const BRIDGE_ABOUT: &str =
    "Save text in your messages and send it to the agent as your own comment";
const MAILBOXES_ABOUT: &str = "List mailboxes for an admitted agent run";
const MAILBOX_MODE_ABOUT: &str = "Set a run principal's mailbox mode";
const CONVERSATION_ABOUT: &str = "Show the message threads that involve an agent run";
const HELD_ABOUT: &str = "List held deliveries for a run principal";
const RELEASE_RUN_ABOUT: &str = "Release a held delivery for a run principal";
const RUN_ID_HELP: &str = "Agent run identifier";
const PRINCIPAL_ID_HELP: &str = "Run mailbox principal identifier";
const RECIPIENT_HELP: &str = "Run mailbox recipient identifier";
const RUN_MODE_HELP: &str = "Set the run principal mailbox mode";
const AFTER_SEQ_HELP: &str = "Continue after this message sequence";
const BEFORE_SEQ_HELP: &str = "Show the messages before this message sequence";
const LIMIT_HELP: &str = "Maximum conversation entries in the page";
const DELIVERY_HELP: &str = "Bus delivery identifier";
const REQUEST_HELP: &str = "Typed bus send request as JSON";
const GENERATION_HELP: &str = "Claim generation required for acknowledgment";
const MODE_HELP: &str = "Set the human mailbox mode";
const BRIDGE_LOCAL_ABOUT: &str =
    "Show your open comments on a local review and send them to its agent run";
const REVIEW_REF_HELP: &str = "Review reference to bridge";
const COMMENT_ID_HELP: &str = "Stable review comment identifier";
const REPOSITORY_HELP: &str = "Provider repository as JSON, as in gv review provider show";
const NUMBER_HELP: &str = "Pull request or issue number";
const INVALID_REPOSITORY: &str = "provider review repository is invalid";
const NUMBER_REQUIRED: &str = "A provider pull request lookup requires --number";
const REPOSITORY_REQUIRED: &str = "bridge-local needs a repository";
const LOCAL_ID_HELP: &str = "Local pull request id";
const SEND_NOW_HELP: &str = "Send the printed message; without it nothing is sent";
const NO_OPEN_COMMENTS: &str = "no open comments of yours on this local review";
const BRIDGE_LOCAL_COMMAND: &str = "agent.bus.bridge-local";
const BODY_HELP: &str = "Review comment body";
const JSON_VALUE: &str = "JSON";
const REQUEST_INVALID: &str = "bus send request is invalid";
const INPUT_TOO_LARGE: &str = "bus JSON input exceeds the size limit";
const MAX_ESCAPED_BYTES_PER_BODY_BYTE: usize = 6;
const MAX_JSON_METADATA_BYTES: usize = 64 * 1024;
const MAX_JSON_INPUT_BYTES: usize =
    store::BUS_MESSAGE_MAX_BODY_BYTES * MAX_ESCAPED_BYTES_PER_BODY_BYTE + MAX_JSON_METADATA_BYTES;
const MAX_HUMAN_FIELD_CHARS: usize = 160;
const HELD_START_CURSOR: i64 = 0;
const INBOX_COMMAND: &str = "agent.bus.inbox";
const READ_COMMAND: &str = "agent.bus.read";
const SEND_COMMAND: &str = "agent.bus.send";
const ACK_COMMAND: &str = "agent.bus.ack";
const MODE_COMMAND: &str = "agent.bus.mode";
const RELEASE_COMMAND: &str = "agent.bus.release";
const BRIDGE_COMMAND: &str = "agent.bus.bridge";
const MAILBOXES_COMMAND: &str = "agent.bus.mailboxes";
const MAILBOX_MODE_COMMAND: &str = "agent.bus.mailbox-mode";
const CONVERSATION_COMMAND: &str = "agent.bus.conversation";
const HELD_COMMAND: &str = "agent.bus.held";
const RELEASE_RUN_COMMAND: &str = "agent.bus.release-run";
const PENDING_STATE_LABEL: &str = "Pending";

crate::value_enum! {
    pub enum BusMode => MailboxMode {
        Accept,
        Hold,
        Refuse,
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
        #[arg(long, value_name = JSON_VALUE, requires = "number", value_parser = crate::parse_text, help = REPOSITORY_HELP)]
        repository: Option<String>,
        #[arg(long, requires = "repository", help = NUMBER_HELP)]
        number: Option<u64>,
        #[arg(value_parser = crate::parse_text, help = REVIEW_REF_HELP)]
        review_ref: String,
        #[arg(value_parser = crate::parse_text, help = COMMENT_ID_HELP)]
        comment_id: String,
        #[arg(long, value_parser = crate::parse_text, help = BODY_HELP)]
        body: String,
    },
    #[command(about = BRIDGE_LOCAL_ABOUT)]
    BridgeLocal {
        #[arg(value_parser = crate::parse_text, help = LOCAL_ID_HELP)]
        id: String,
        #[arg(long, help = SEND_NOW_HELP)]
        send: bool,
    },
    #[command(about = MAILBOXES_ABOUT)]
    Mailboxes {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
    },
    #[command(about = MAILBOX_MODE_ABOUT)]
    MailboxMode {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
        #[arg(value_parser = crate::parse_text, help = PRINCIPAL_ID_HELP)]
        principal_id: String,
        #[arg(long, value_enum, help = RUN_MODE_HELP)]
        set: BusMode,
    },
    #[command(about = CONVERSATION_ABOUT)]
    Conversation {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
        #[arg(long, help = BEFORE_SEQ_HELP)]
        before_seq: Option<i64>,
    },
    #[command(about = HELD_ABOUT)]
    Held {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
        #[arg(long, value_parser = crate::parse_text, help = RECIPIENT_HELP)]
        recipient: String,
        #[arg(long, default_value_t = HELD_START_CURSOR, help = AFTER_SEQ_HELP)]
        after_seq: i64,
        #[arg(long, default_value_t = BUS_MAX_PAGE, help = LIMIT_HELP)]
        limit: u32,
    },
    #[command(about = RELEASE_RUN_ABOUT)]
    ReleaseRun {
        #[arg(value_parser = crate::parse_text, help = RUN_ID_HELP)]
        run_id: String,
        #[arg(value_parser = crate::parse_text, help = PRINCIPAL_ID_HELP)]
        principal_id: String,
        #[arg(value_parser = crate::parse_text, help = DELIVERY_HELP)]
        delivery_id: String,
    },
}

impl BusCommand {
    pub fn requires_repository(&self) -> bool {
        matches!(
            self,
            Self::Bridge { repository: Some(_), .. }
                | Self::BridgeLocal { .. }
                | Self::Mailboxes { .. }
                | Self::MailboxMode { .. }
                | Self::Conversation { .. }
                | Self::Held { .. }
                | Self::ReleaseRun { .. }
        )
    }
}

pub async fn run(command: BusCommand, root: &Path) -> Result<Output, Failure> {
    let store = Arc::new(store::open_cli_bus_sql_store(root)?);
    let service = BusService::new(store.bus()?);
    service.register_gui_human().await?;
    run_with_service(command, &service).await
}

pub async fn run_scoped(
    command: BusCommand,
    local: &Local,
    root: &Path,
) -> Result<Output, Failure> {
    let store = Arc::new(store::open_cli_bus_sql_store(root)?);
    let service = BusService::new(store.bus()?);
    service.register_gui_human().await?;
    if let BusCommand::Bridge {
        repository: Some(repository),
        number,
        review_ref,
        comment_id,
        body,
    } = command
    {
        let lookup = async {
            let repository: shared_types::provider::ProviderRepository =
                crate::commands::json_payload::parse(&repository, INVALID_REPOSITORY, None)?;
            let number =
                number.ok_or_else(|| Error::Validation { reason: NUMBER_REQUIRED.to_owned() })?;
            let providers = crate::commands::pr::provider_service(&store)?;
            providers.restore().await?;
            let accounts = providers.accounts().await?;
            let identity = providers
                .connected_account_identity_from_connection(&repository.connection_id)
                .await?;
            workspace_runtime::agent_bus::lookup_review_comment_runs(
                &store,
                local
                    .path()
                    .to_str()
                    .ok_or_else(|| Error::RepositoryPathUnavailable {
                        path: local.path().to_path_buf(),
                    })?
                    .to_owned(),
                &accounts.accounts,
                workspace_runtime::agent_bus::ReviewedPullRequest {
                    connection_id: repository.connection_id,
                    repository_remote_id: repository.remote_id,
                    provider_kind: Some(gitvane_core::stack_convert::stored_provider_kind_to_dto(
                        identity.provider_kind,
                    )),
                    number,
                },
                None,
            )
            .await?
            .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY.to_owned() })
        }
        .await;
        let (bridge, failure) =
            service.bridge_review_comment(review_ref, comment_id, body, lookup).await?;
        let mut text = views::review_bridge(&bridge);
        if !bridge.duplicate
            && let Some(error) = failure
        {
            text = format!(
                "{text}\t{}",
                field(&copy::common_saved_in_your_messages_only_agent(error))
            );
        }
        return Output::new(BRIDGE_COMMAND, &bridge, text);
    }
    if let BusCommand::BridgeLocal { id, send } = &command {
        let repository = local.repository_path()?.to_owned();
        return bridge_local(&service, &store, repository, id, *send).await;
    }
    let leases =
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let launch = RunLaunchConfig::from_store_and_host_environment(store.as_ref())?;
    let runs = RunServices::new_isolated_no_accounts(
        local.scope(),
        store,
        GitScheduler::new(Default::default())?,
        Arc::new(leases),
        DEFAULT_RUN_CAPACITY,
        launch,
    )?;
    run_with_services(command, &service, Some(&runs)).await
}

async fn bridge_local(
    service: &BusService,
    store: &store::SqlStore,
    repository: String,
    id: &str,
    send: bool,
) -> Result<Output, Failure> {
    let local_id = shared_types::LocalPullRequestId::new(id);
    let outbound = read_local_review_message(Path::new(&repository), store, &local_id)?;
    let apart = listed_apart(&outbound.not_included);
    let Some(message) = outbound.message.clone() else {
        if send || apart.is_empty() {
            let reason = format!("{NO_OPEN_COMMENTS}{apart}");
            return Err(Error::Validation { reason }.into());
        }
        return Output::new(BRIDGE_LOCAL_COMMAND, &outbound, apart);
    };
    if !send {
        return Output::new(BRIDGE_LOCAL_COMMAND, &outbound, format!("{message}{apart}"));
    }
    let run = receiving_run(service, store, repository.clone(), id).await?;
    let bridge = bridge_local_review(service, store, repository, id, message, run).await?;
    let text = format!("{}{apart}", views::review_bridge(&bridge));
    let sent = SentReview { bridge, not_included: outbound.not_included };
    Output::new(BRIDGE_LOCAL_COMMAND, &sent, text)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SentReview {
    #[serde(flatten)]
    bridge: BusReviewBridge,
    not_included: Vec<String>,
}

fn listed_apart(notes: &[String]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    format!("\n\n{}\n\n{}", copy::AGENT_NOT_INCLUDED, notes.join("\n\n"))
}

pub async fn run_with_service(
    command: BusCommand,
    service: &BusService,
) -> Result<Output, Failure> {
    run_with_services(command, service, None).await
}

async fn run_with_services(
    command: BusCommand,
    service: &BusService,
    runs: Option<&RunServices>,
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
            Output::new(
                MODE_COMMAND,
                &mode,
                format!("{}\t{}", field(&human.0), texts::words(&mode)),
            )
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
                format!("{}\t{}\t{PENDING_STATE_LABEL}", field(&delivery_id.0), field(&human.0)),
            )
        }
        BusCommand::Bridge { review_ref, comment_id, body, .. } => {
            let (bridge, _) =
                service.bridge_review_comment(review_ref, comment_id, body, Ok(Vec::new())).await?;
            Output::new(BRIDGE_COMMAND, &bridge, views::review_bridge(&bridge))
        }
        BusCommand::BridgeLocal { .. } => {
            Err(Error::Validation { reason: REPOSITORY_REQUIRED.to_owned() }.into())
        }
        BusCommand::Mailboxes { run_id } => {
            let runs = run_services(runs)?;
            let mailboxes =
                runs.get_run_bus_mailboxes(service.clone(), AgentRunId::try_from(run_id)?).await?;
            Output::new(MAILBOXES_COMMAND, &mailboxes, mailboxes_text(&mailboxes))
        }
        BusCommand::MailboxMode { run_id, principal_id, set } => {
            let runs = run_services(runs)?;
            let principal = BusPrincipalId(principal_id);
            let mode = MailboxMode::from(set);
            runs.set_run_bus_mailbox_mode(
                service.clone(),
                AgentRunId::try_from(run_id)?,
                principal.clone(),
                mode,
            )
            .await?;
            Output::new(
                MAILBOX_MODE_COMMAND,
                &mode,
                format!("{}\t{}", field(&principal.0), texts::words(&mode)),
            )
        }
        BusCommand::Conversation { run_id, before_seq } => {
            let run_id = AgentRunId::try_from(run_id)?;
            run_services(runs)?.get_run_bus_mailboxes(service.clone(), run_id).await?;
            let page = service.gui_run_conversation(run_id, before_seq).await?;
            Output::new(CONVERSATION_COMMAND, &page, conversation_text(&page))
        }
        BusCommand::Held { run_id, recipient, after_seq, limit } => {
            let runs = run_services(runs)?;
            let page = runs
                .held_run_bus_page(
                    service,
                    AgentRunId::try_from(run_id)?,
                    BusPageRequest { recipient: BusPrincipalId(recipient), after_seq, limit },
                )
                .await?;
            Output::new(HELD_COMMAND, &page, held_text(&page))
        }
        BusCommand::ReleaseRun { run_id, principal_id, delivery_id } => {
            let runs = run_services(runs)?;
            let principal = BusPrincipalId(principal_id);
            let delivery = BusDeliveryId(delivery_id);
            let released = runs
                .release_held_run_bus_delivery(
                    service.clone(),
                    AgentRunId::try_from(run_id)?,
                    principal.clone(),
                    delivery.clone(),
                )
                .await?;
            if !released {
                return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference }.into());
            }
            Output::new(
                RELEASE_RUN_COMMAND,
                &delivery,
                format!("{}\t{}\t{PENDING_STATE_LABEL}", field(&delivery.0), field(&principal.0)),
            )
        }
    }
}

fn run_services(runs: Option<&RunServices>) -> Result<&RunServices, Failure> {
    runs.ok_or_else(|| Error::RepositoryNotInSession { path: None }.into())
}

fn mailboxes_text(mailboxes: &[BusMailbox]) -> String {
    mailboxes
        .iter()
        .map(|mailbox| {
            format!(
                "{}\t{}\t{}",
                field(&mailbox.principal_id.0),
                texts::words(&mailbox.kind),
                texts::words(&mailbox.mode)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn held_text(page: &BusPage) -> String {
    page.rows
        .iter()
        .map(|delivery| {
            format!(
                "{}\t{}\t{}\t{}",
                field(&delivery.id.0),
                field(&delivery.sender.0),
                field(&delivery.thread_id.0),
                texts::words(&delivery.state)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_request<T: DeserializeOwned>(payload: &str) -> Result<T, Failure> {
    crate::commands::json_payload::parse(
        payload,
        REQUEST_INVALID,
        Some((MAX_JSON_INPUT_BYTES, INPUT_TOO_LARGE)),
    )
    .map_err(Failure::from)
}

pub(crate) fn field(value: &str) -> String {
    views::sanitize(&value.chars().take(MAX_HUMAN_FIELD_CHARS).collect::<String>())
}

fn message_text(message: &BusMessage) -> String {
    format!(
        "{}\t{}\t{}\t{}",
        field(&message.id.0),
        field(&message.sender.0),
        field(&message.thread_id.0),
        texts::words(&message.kind)
    )
}

fn conversation_text(page: &BusConversationPage) -> String {
    let older = page
        .rows
        .first()
        .filter(|_| page.has_more)
        .map(|oldest| copy::agent_older_messages(oldest.message.seq));
    older.into_iter().chain([inbox_text(page)]).collect::<Vec<_>>().join("\n")
}

fn inbox_text(page: &BusConversationPage) -> String {
    page.rows
        .iter()
        .map(|entry| {
            let state = if let Some(delivery) = &entry.delivery {
                format!(
                    "{}:{}={}",
                    field(&delivery.id.0),
                    field(&delivery.recipient.0),
                    texts::words(&delivery.state)
                )
            } else {
                entry
                    .receipts
                    .iter()
                    .map(|receipt| {
                        format!(
                            "{}:{}={}",
                            field(&receipt.id.0),
                            field(&receipt.recipient.0),
                            texts::words(&receipt.state)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let line = format!("{}\t{}", message_text(&entry.message), state);
            match &entry.review_ref {
                Some(review) => format!("{line}\treview={}", field(review)),
                None => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn delivery_text(delivery: &BusDelivery) -> String {
    format!(
        "{}\t{}\t{}\t{}\tclaim={}",
        field(&delivery.id.0),
        field(&delivery.message.sender.0),
        field(&delivery.recipient.0),
        texts::words(&delivery.state),
        delivery.claim_generation
    )
}

fn receipt_text(receipt: &BusReceipt) -> String {
    format!("{}\t{}", field(&receipt.delivery_id.0), texts::words(&receipt.state))
}
