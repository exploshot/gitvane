use crate::random_hex::random_hex;
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusConversationEntry, BusConversationPage, BusConversationReceipt, BusDelivery, BusDeliveryId,
    BusDeliverySummary, BusMailbox, BusMessage, BusMessageKind, BusPage, BusPageRequest,
    BusPrincipalId, BusPrincipalKind, BusProvenance, BusReceipt, BusReviewBridge, BusSubscription,
    BusThreadId, DeliveryState, MailboxMode, PHONE_PRINCIPAL_PREFIX, SendBusMessageRequest,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use text_sources::copy;

use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{
    BUS_MESSAGE_MAX_BODY_BYTES, BusClock, GuiBusStore, StoredBusAck, StoredBusClaim,
    StoredBusConversationRow, StoredBusDelivery, StoredBusMailboxRevision, StoredBusPageRow,
    StoredBusReceiptState, StoredBusRecipient, StoredBusRunPrincipal, StoredBusSend,
    StoredBusSendContext, StoredBusSendDecision, StoredBusSendOutcome, StoredBusSendRequest,
    SystemBusClock,
};
use tokio::sync::watch;

pub const BUS_MAX_RECIPIENTS: usize = 16;
pub const BUS_MAX_SIGNAL_RECIPIENTS: usize = 1_024;
pub const BUS_MAX_LIVE_SUBSCRIPTIONS: usize = 2_048;
pub const BUS_DEFAULT_PENDING_CAP: u32 = 50;
pub const BUS_MAX_HOPS_PER_THREAD: u32 = 16;
pub const BUS_MAX_SENDS_PER_WINDOW: u32 = 30;
pub const BUS_SEND_WINDOW_MS: i64 = 60_000;
pub const BUS_LEASE_MS: u64 = 60_000;
pub const BUS_MAX_PAGE: u32 = 100;
pub const BUS_RECENT_PAGE_CURSOR: i64 = -1;
pub const BUS_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
pub const BUS_RETENTION_SWEEP_INTERVAL: Duration = Duration::from_secs(3_600);
pub const BUS_MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
pub const BUS_MAX_ID_BYTES: usize = 256;
pub const BUS_RECONCILE_RETRY_INITIAL_BACKOFF: Duration = Duration::from_millis(250);
pub const BUS_RECONCILE_RETRY_MAX_BACKOFF: Duration = Duration::from_secs(8);
const BUS_RECONCILE_RETRY_GROWTH: u32 = 2;
const BUS_ID_BYTES: usize = 16;
const STEER_THREAD_PREFIX: &str = "steer-";
const MAILBOX_REFUSAL_REASON: &str = "mailbox_refused";
const INITIAL_REVISION: u64 = 0;
const INITIAL_SUBSCRIPTION_ID: u64 = 0;
const BUS_PAGE_PROBE: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewBridgeOutcome {
    Sent,
    Held,
    AlreadySent,
    AlreadyHeld,
    AlreadySaved,
    SavedOnly,
}

const REVIEW_BRIDGE_SENT: &str = "Sent to the agent and saved in your messages";
const REVIEW_BRIDGE_SAVED: &str = "Saved in your messages; no agent can receive it";
const REVIEW_BRIDGE_HELD: &str =
    "Saved in your messages; the agent message waits until you release it";
const REVIEW_BRIDGE_ALREADY_HELD: &str =
    "Already saved; the agent message waits until you release it";
const REVIEW_BRIDGE_ALREADY_SENT: &str = "Already sent to the agent and saved in your messages";
const REVIEW_BRIDGE_ALREADY_SAVED: &str =
    "Previously saved in your messages only; no new message was sent";

impl ReviewBridgeOutcome {
    pub fn text(self) -> &'static str {
        match self {
            Self::Sent => REVIEW_BRIDGE_SENT,
            Self::Held => REVIEW_BRIDGE_HELD,
            Self::AlreadySent => REVIEW_BRIDGE_ALREADY_SENT,
            Self::AlreadyHeld => REVIEW_BRIDGE_ALREADY_HELD,
            Self::AlreadySaved => REVIEW_BRIDGE_ALREADY_SAVED,
            Self::SavedOnly => REVIEW_BRIDGE_SAVED,
        }
    }

    pub fn from_bridge(bridge: &BusReviewBridge) -> Self {
        match (bridge.duplicate, bridge.receiving_run, bridge.held) {
            (true, Some(_), true) => Self::AlreadyHeld,
            (true, Some(_), false) => Self::AlreadySent,
            (true, None, _) => Self::AlreadySaved,
            (false, Some(_), true) => Self::Held,
            (false, Some(_), false) => Self::Sent,
            (false, None, _) => Self::SavedOnly,
        }
    }
}

pub struct ReviewedPullRequest {
    pub connection_id: String,
    pub repository_remote_id: String,
    pub provider_kind: Option<shared_types::provider::ProviderKind>,
    pub number: u64,
}

pub async fn lookup_review_comment_runs(
    store: &store::SqlStore,
    repository: String,
    accounts: &[shared_types::provider::ProviderAccountView],
    review: ReviewedPullRequest,
    author: Option<(&str, bool)>,
) -> Result<Option<Vec<AgentRunId>>> {
    let Some(account) = accounts.iter().find(|account| {
        account.connection_id == review.connection_id && Some(account.kind) == review.provider_kind
    }) else {
        return Ok(None);
    };
    if author.is_some_and(|(author, edited)| {
        edited || account.login.is_empty() || account.login != author
    }) {
        return Ok(None);
    }
    let selection = crate::pull_request_offline::OfflineSelection {
        provider_account_id: account.provider_account_id.clone(),
        repository_remote_id: review.repository_remote_id,
        pull_request: crate::pull_request_offline::OfflinePullRequestRef::Number(review.number),
    };
    review_comment_runs(store, repository, selection).await.map(Some)
}

pub async fn review_comment_runs(
    store: &store::SqlStore,
    repository: String,
    selection: crate::pull_request_offline::OfflineSelection,
) -> Result<Vec<AgentRunId>> {
    let common = engine_git::repository_identity(&repository)?;
    if crate::agent_runs::show_repository_choice(store, &common)?
        == Some(shared_types::RepositoryAgentChoice::NotAllowed)
    {
        return Err(Error::AgentRun {
            reason: shared_errors::AgentRunError::RunsNotAllowed { repository_id: repository },
        });
    }
    let key = crate::pull_request_offline::resolve_offline_key(store, &selection).await?;
    let pull_request = store
        .find_pull_request_by_provider_repository_and_number(
            store::RecordId::parse(&key.provider_repository_id)?,
            i32::try_from(key.number).map_err(|_| Error::Validation {
                reason: copy::REVIEW_PULL_REQUEST_UNAVAILABLE_WORKSPACE_RUNTIME.to_owned(),
            })?,
        )
        .await?
        .ok_or_else(|| Error::Validation {
            reason: copy::REVIEW_PULL_REQUEST_UNAVAILABLE_WORKSPACE_RUNTIME.to_owned(),
        })?;
    let repository_id = common
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: common.clone() })?
        .to_owned();
    let mut runs = Vec::new();
    for delivery in store.list_agent_run_deliveries(repository_id.clone()).await? {
        if delivery.pull_request.as_ref().is_some_and(|published| {
            published.provider_repository_id == key.provider_repository_id
                && published.remote_id == pull_request.remote_pull_request_id
                && published.number == pull_request.number
        }) {
            let run = store.get_agent_run(AgentRunId::try_from(delivery.run_id)?).await?.run;
            if run.repository_id != repository_id {
                return Err(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable });
            }
            runs.push(run);
        }
    }
    runs.sort_by_key(|run| (std::cmp::Reverse(run.created_at_ms), run.run_id.to_hex()));
    Ok(runs.into_iter().map(|run| run.run_id).collect())
}

struct BusSignals {
    next_subscription_id: u64,
    recipients: HashMap<String, RecipientSignal>,
    subscriptions: HashMap<u64, SubscriptionSignal>,
}

struct RecipientSignal {
    revision: watch::Sender<u64>,
    subscribers: usize,
}

struct SubscriptionSignal {
    recipient: String,
    stop: watch::Sender<bool>,
}

pub type BusReconcileReport = Arc<dyn Fn(&Error) + Send + Sync>;

pub struct BusReconciler {
    stop: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<Result<()>>>,
}

impl BusReconciler {
    pub async fn stop(&mut self) -> Result<()> {
        self.stop.send_replace(true);
        match self.task.take() {
            Some(task) => task.await.map_err(|_| storage_error())?,
            None => Ok(()),
        }
    }
}

impl Drop for BusReconciler {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

#[derive(Default)]
struct ObservedRecipient {
    pending: Vec<i64>,
    mailboxes: Vec<StoredBusMailboxRevision>,
    receipts: Vec<StoredBusReceiptState>,
}

#[derive(Clone)]
pub struct BusService {
    store: Arc<GuiBusStore>,
    signals: Arc<Mutex<BusSignals>>,
    gui_human: Arc<Mutex<Option<BusPrincipalId>>>,
    gui_receipt_changes: watch::Sender<u64>,
}

impl BusService {
    pub async fn bind_run(&self, run_id: AgentRunId, fence: u64) -> Result<StoredBusRunPrincipal> {
        self.store.bind_run_principal(run_id.to_hex(), fence).await
    }

    pub fn new(store: GuiBusStore) -> Self {
        let gui_receipt_changes = store.receipt_changes();
        Self {
            store: Arc::new(store),
            signals: Arc::new(Mutex::new(BusSignals::new())),
            gui_human: Arc::new(Mutex::new(None)),
            gui_receipt_changes,
        }
    }

    pub async fn register_gui_human(&self) -> Result<BusPrincipalId> {
        let id = BusPrincipalId(self.store.register_gui_human().await?);
        *self.gui_human.lock().map_err(|_| storage_error())? = Some(id.clone());
        Ok(id)
    }

    pub fn gui_human(&self) -> Result<BusPrincipalId> {
        self.gui_human.lock().map_err(|_| storage_error())?.clone().ok_or_else(storage_error)
    }

    pub async fn bridge_review_comment(
        &self,
        review_ref: String,
        comment_id: String,
        body: String,
        lookup: Result<Vec<AgentRunId>>,
    ) -> Result<(BusReviewBridge, Option<Error>)> {
        let (runs, failure) = match lookup {
            Ok(runs) => (runs, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        if comment_id.is_empty()
            || comment_id.len() > BUS_MAX_IDEMPOTENCY_KEY_BYTES
            || comment_id.chars().any(char::is_control)
        {
            return Err(reject(AgentBusRejection::InvalidReference));
        }
        let human = self.gui_human()?;
        let (principal_id, thread_id) =
            self.store.review_bridge(human.0.clone(), review_ref.clone()).await?;
        let request = SendBusMessageRequest {
            thread_id: BusThreadId(thread_id.clone()),
            recipients: vec![human.clone()],
            kind: BusMessageKind::ReviewRequest,
            body,
            idempotency_key: comment_id,
            parent_message_id: None,
        };
        validate_request(&request)?;
        let now_ms = SystemBusClock.now_ms()?;
        let window_start_ms = now_ms.checked_sub(BUS_SEND_WINDOW_MS).ok_or_else(storage_error)?;
        let sender = BusPrincipalId(principal_id.clone());
        let human_id = human.0.clone();
        let (outcome, receiving_run, delivered_to_human) = self
            .store
            .send_review_validated(
                human.0.clone(),
                StoredBusSendRequest {
                    sender_id: sender.0.clone(),
                    thread_id: request.thread_id.0.clone(),
                    recipient_ids: vec![human.0.clone()],
                    parent_id: None,
                    idempotency_key: request.idempotency_key.clone(),
                    window_start_ms,
                    now_ms,
                },
                runs.into_iter().map(|run| run.to_hex()).collect(),
                move |mut context| {
                    let mut request = request.clone();
                    let existing = context.existing.take();
                    if let Some(existing) = &existing {
                        request.thread_id = BusThreadId(existing.thread_id.clone());
                        request.body = existing.body.clone();
                        request.kind = existing.kind;
                        request.parent_message_id =
                            existing.parent_message_id.clone().map(shared_types::BusMessageId);
                        request.recipients =
                            existing.recipient_ids.iter().cloned().map(BusPrincipalId).collect();
                        if request.recipients.iter().any(|id| id.0 != human_id) {
                            return Ok(StoredBusSendDecision::Existing(existing.outcome.clone()));
                        }
                    }
                    let mut recipient = None;
                    for candidate in &context.recipients {
                        if candidate.principal_id == human_id {
                            continue;
                        }
                        let mode = mailbox_mode(
                            candidate.mailbox_mode.as_deref().ok_or_else(storage_error)?,
                        )?;
                        let cap = candidate.pending_cap.ok_or_else(storage_error)?;
                        if recipient.is_none()
                            && mode != MailboxMode::Refuse
                            && candidate.queued < cap
                        {
                            recipient = Some(candidate.principal_id.clone());
                        }
                    }
                    if recipient.is_none()
                        && let Some(existing) = &existing
                    {
                        return Ok(StoredBusSendDecision::Existing(existing.outcome.clone()));
                    }
                    request.recipients.extend(recipient.map(BusPrincipalId));
                    context.recipients.retain(|recipient| {
                        (existing.is_none() || recipient.principal_id != human_id)
                            && request.recipients.iter().any(|id| id.0 == recipient.principal_id)
                    });
                    prepare_send(context, sender.clone(), request, now_ms)
                },
            )
            .await?;
        let (receiving_run, held) = match receiving_run {
            Some((run, held)) => (Some(AgentRunId::try_from(run)?), held),
            None => (None, false),
        };
        if delivered_to_human {
            self.notify(&human.0)?;
        }
        if !outcome.duplicate
            && let Some(run) = receiving_run
        {
            for mailbox in self.run_mailboxes(run).await? {
                self.notify_with_run(&mailbox.principal_id.0).await?;
            }
        }
        Ok((
            BusReviewBridge {
                duplicate: outcome.duplicate,
                held,
                receiving_run,
                principal_id: BusPrincipalId(principal_id),
                thread_id: BusThreadId(thread_id),
                review_ref,
            },
            failure,
        ))
    }

    pub async fn gui_mailbox_mode(&self) -> Result<MailboxMode> {
        mailbox_mode(&self.store.mailbox_mode(self.gui_human()?.0).await?)
    }

    pub async fn run_mailboxes(&self, run_id: AgentRunId) -> Result<Vec<BusMailbox>> {
        self.store
            .run_mailboxes(self.gui_human()?.0, run_id.to_hex())
            .await?
            .into_iter()
            .map(|row| {
                let kind = match row.kind.as_str() {
                    "agent_run" => BusPrincipalKind::AgentRun,
                    "agent_session" => BusPrincipalKind::AgentSession,
                    _ => return Err(storage_error()),
                };
                Ok(BusMailbox {
                    principal_id: BusPrincipalId(row.principal_id),
                    kind,
                    mode: mailbox_mode(&row.mode)?,
                    revision: row.revision,
                })
            })
            .collect()
    }

    pub async fn set_run_mailbox_mode(
        &self,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
    ) -> Result<()> {
        if !self
            .run_mailboxes(run_id)
            .await?
            .iter()
            .any(|mailbox| mailbox.principal_id == principal)
        {
            return Err(reject(AgentBusRejection::GrantDenied));
        }
        self.store
            .set_run_mailbox_mode(
                self.gui_human()?.0,
                run_id.to_hex(),
                principal.0.clone(),
                mode_name(mode).to_owned(),
                SystemBusClock.now_ms()?,
            )
            .await?;
        self.notify_with_run(&principal.0).await
    }

    pub async fn read_gui_delivery(&self, delivery_id: BusDeliveryId) -> Result<BusDelivery> {
        if delivery_id.0.is_empty() || delivery_id.0.len() > BUS_MAX_ID_BYTES {
            return Err(reject(AgentBusRejection::InvalidReference));
        }
        let (row, refusal_reason) =
            self.store.read_bus_delivery(self.gui_human()?.0, delivery_id.0).await?;
        Ok(BusDelivery {
            id: BusDeliveryId(row.delivery_id),
            message: BusMessage {
                seq: row.seq,
                id: row.message_id,
                thread_id: row.thread_id,
                sender: BusPrincipalId(row.sender_id),
                provenance: row.provenance,
                kind: row.kind,
                body: row.body,
                sent_at_ms: row.sent_at_ms,
            },
            recipient: BusPrincipalId(row.recipient_id),
            state: delivery_state(&row.state)?,
            attempts: row.attempts,
            claim_generation: row.claim_generation,
            leased_until_ms: row.leased_until_ms,
            refusal_reason,
        })
    }

    pub async fn ack_gui_delivery(
        &self,
        delivery_id: BusDeliveryId,
        claim_generation: u64,
    ) -> Result<BusReceipt> {
        if delivery_id.0.is_empty() || delivery_id.0.len() > BUS_MAX_ID_BYTES {
            return Err(reject(AgentBusRejection::InvalidReference));
        }
        let human = self.gui_human()?;
        let at_ms = SystemBusClock.now_ms()?;
        self.store
            .ack_gui_delivery(human.0.clone(), delivery_id.0.clone(), claim_generation, at_ms)
            .await?;
        self.notify(&human.0)?;
        Ok(BusReceipt { delivery_id, state: DeliveryState::Acked, at_ms })
    }

    pub async fn send_gui(&self, request: SendBusMessageRequest) -> Result<BusMessage> {
        let human = self.gui_human()?;
        let outcome = self.send(human.clone(), request).await?;
        let message = self.store.sent_bus_message(human.0.clone(), outcome.message_id.0).await?;
        self.notify(&human.0)?;
        Ok(message)
    }

    pub async fn steer_run(
        &self,
        run_id: AgentRunId,
        phone: Option<&str>,
        recipients: Vec<BusPrincipalId>,
        body: String,
        idempotency_key: String,
    ) -> Result<()> {
        let human = self.gui_human()?;
        let sender = match phone {
            Some(fingerprint) => {
                let phone = format!("{PHONE_PRINCIPAL_PREFIX}{fingerprint}");
                BusPrincipalId(self.store.register_human(phone).await?)
            }
            None => human.clone(),
        };
        let thread_id = steer_thread(run_id);
        self.store.open_note_thread(thread_id.0.clone()).await?;
        let request = SendBusMessageRequest {
            thread_id,
            recipients,
            kind: BusMessageKind::Note,
            body,
            idempotency_key,
            parent_message_id: None,
        };
        self.send(sender, request).await?;
        self.notify(&human.0)
    }

    pub async fn send(
        &self,
        authenticated_sender: BusPrincipalId,
        request: SendBusMessageRequest,
    ) -> Result<StoredBusSendOutcome> {
        validate_request(&request)?;
        let now_ms = SystemBusClock.now_ms()?;
        let window_start_ms = now_ms.checked_sub(BUS_SEND_WINDOW_MS).ok_or_else(storage_error)?;
        let recipient_ids: Vec<String> = request.recipients.iter().map(|id| id.0.clone()).collect();
        let notified = recipient_ids.clone();
        let outcome = self
            .store
            .send_validated(
                StoredBusSendRequest {
                    sender_id: authenticated_sender.0.clone(),
                    thread_id: request.thread_id.0.clone(),
                    recipient_ids,
                    parent_id: request.parent_message_id.as_ref().map(|id| id.0.clone()),
                    idempotency_key: request.idempotency_key.clone(),
                    window_start_ms,
                    now_ms,
                },
                move |context| {
                    prepare_send(context, authenticated_sender.clone(), request.clone(), now_ms)
                },
            )
            .await?;
        if !outcome.duplicate {
            for recipient in notified {
                self.notify_with_run(&recipient).await?;
            }
        }
        Ok(outcome)
    }

    pub async fn claim(
        &self,
        recipient: BusPrincipalId,
        owner_instance: String,
        fence: u64,
        delivery_id: Option<BusDeliveryId>,
    ) -> Result<Option<StoredBusDelivery>> {
        let claimed = self
            .store
            .claim_bus_delivery(StoredBusClaim {
                recipient_id: recipient.0.clone(),
                delivery_id: delivery_id.map(|id| id.0),
                owner_instance,
                fence,
                lease_ms: BUS_LEASE_MS,
            })
            .await?;
        if claimed.is_some() {
            self.notify(&recipient.0)?;
        }
        self.notify_gui_if_registered()?;
        Ok(claimed)
    }

    pub async fn run_inbox_page(
        &self,
        run_id: AgentRunId,
        owner_instance: String,
        fence: u64,
        after_seq: i64,
        limit: u32,
    ) -> Result<BusPage> {
        validate_page(&BusPageRequest {
            recipient: BusPrincipalId(run_id.to_hex()),
            after_seq,
            limit,
        })?;
        let rows = self
            .store
            .run_bus_page(run_id.to_hex(), owner_instance, fence, after_seq, limit + BUS_PAGE_PROBE)
            .await?;
        run_page_from_rows(rows, after_seq, limit)
    }

    pub async fn run_inbox_delivery_recipient(
        &self,
        run_id: AgentRunId,
        owner_instance: String,
        fence: u64,
        delivery_id: &BusDeliveryId,
    ) -> Result<BusPrincipalId> {
        self.store
            .run_inbox_delivery_recipient(
                run_id.to_hex(),
                owner_instance,
                fence,
                delivery_id.0.clone(),
            )
            .await
            .map(BusPrincipalId)
    }

    pub async fn delivery_body_bytes(
        &self,
        recipient: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> Result<usize> {
        self.store.bus_delivery_body_bytes(recipient.0, delivery_id.0).await
    }

    pub async fn ack(
        &self,
        recipient: BusPrincipalId,
        owner_instance: String,
        fence: u64,
        delivery_id: BusDeliveryId,
        claim_generation: u64,
    ) -> Result<()> {
        self.store
            .ack_bus_delivery(StoredBusAck {
                delivery_id: delivery_id.0,
                recipient_id: recipient.0.clone(),
                owner_instance,
                fence,
                claim_generation,
            })
            .await?;
        self.notify(&recipient.0)?;
        self.notify_gui_if_registered()
    }

    pub async fn release_held_by_human(
        &self,
        human: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> Result<bool> {
        let released =
            self.store.release_held_bus_delivery(human.0, delivery_id.0, None, None).await?;
        if let Some(recipient) = &released {
            self.notify_with_run(recipient).await?;
        }
        Ok(released.is_some())
    }

    pub async fn set_mailbox_mode_by_human(
        &self,
        human: BusPrincipalId,
        principal: BusPrincipalId,
        mode: MailboxMode,
    ) -> Result<()> {
        self.store
            .set_bus_mailbox_mode(
                human.0,
                principal.0.clone(),
                mode_name(mode).to_owned(),
                BUS_DEFAULT_PENDING_CAP,
                SystemBusClock.now_ms()?,
            )
            .await?;
        self.notify_with_run(&principal.0).await
    }

    pub async fn page(
        &self,
        authenticated_recipient: BusPrincipalId,
        request: BusPageRequest,
    ) -> Result<BusPage> {
        if authenticated_recipient != request.recipient {
            return Err(reject(AgentBusRejection::GrantDenied));
        }
        validate_page(&request)?;
        let rows =
            self.store.bus_page(request.recipient.0, request.after_seq, request.limit + 1).await?;
        page_from_rows(rows, request.after_seq, request.limit)
    }

    pub async fn gui_conversation_page(
        &self,
        request: BusPageRequest,
    ) -> Result<BusConversationPage> {
        if request.after_seq == BUS_RECENT_PAGE_CURSOR {
            return self.gui_recent_conversation_page(request.recipient, request.limit).await;
        }
        let human = self.gui_human()?;
        if request.recipient != human {
            return Err(reject(AgentBusRejection::GrantDenied));
        }
        validate_page(&request)?;
        let rows =
            self.store.gui_conversation_page(human.0, request.after_seq, request.limit + 1).await?;
        conversation_page_from_rows(rows, request.after_seq, request.limit, &request.recipient)
    }

    async fn gui_recent_conversation_page(
        &self,
        recipient: BusPrincipalId,
        limit: u32,
    ) -> Result<BusConversationPage> {
        let human = self.gui_human()?;
        if recipient != human {
            return Err(reject(AgentBusRejection::GrantDenied));
        }
        if limit == 0 || limit > BUS_MAX_PAGE {
            return Err(reject(AgentBusRejection::InvalidReference));
        }
        let rows = self.store.gui_recent_conversation_page(human.0, limit + BUS_PAGE_PROBE).await?;
        recent_page(rows, limit, &recipient)
    }

    pub async fn gui_run_conversation(
        &self,
        run_id: AgentRunId,
        before_seq: Option<i64>,
    ) -> Result<BusConversationPage> {
        let human = self.gui_human()?;
        let rows = self
            .store
            .gui_run_conversation_page(
                human.0.clone(),
                steer_thread(run_id).0,
                run_id.to_hex(),
                before_seq,
                BUS_MAX_PAGE + BUS_PAGE_PROBE,
            )
            .await?;
        recent_page(rows, BUS_MAX_PAGE, &human)
    }

    pub async fn held_run_page(
        &self,
        run_id: AgentRunId,
        request: BusPageRequest,
    ) -> Result<BusPage> {
        validate_page(&request)?;
        let rows = self
            .store
            .held_run_bus_page(
                self.gui_human()?.0,
                run_id.to_hex(),
                request.recipient.0,
                request.after_seq,
                request.limit + BUS_PAGE_PROBE,
            )
            .await?;
        page_from_rows(rows, request.after_seq, request.limit)
    }

    pub async fn release_held_run_delivery(
        &self,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> Result<bool> {
        let released = self
            .store
            .release_held_bus_delivery(
                self.gui_human()?.0,
                delivery_id.0,
                Some(principal.0),
                Some(run_id.to_hex()),
            )
            .await?;
        if let Some(recipient) = &released {
            self.notify_with_run(recipient).await?;
        }
        Ok(released.is_some())
    }

    pub async fn sweep_retention(&self) -> Result<u32> {
        let cutoff_ms =
            SystemBusClock.now_ms()?.checked_sub(BUS_RETENTION_MS).ok_or_else(storage_error)?;
        let swept = self.store.sweep_bus_retention(cutoff_ms).await?;
        for recipient in &swept.recipients {
            self.notify_with_run(recipient).await?;
        }
        Ok(swept.deleted)
    }

    pub async fn run_retention_sweeps(
        &self,
        interval: Duration,
        mut stopped: watch::Receiver<bool>,
        report: &BusReconcileReport,
    ) -> Result<()> {
        if interval.is_zero() {
            return Err(reject(AgentBusRejection::InvalidReference));
        }
        let mut ticks = tokio::time::interval(interval);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if *stopped.borrow() {
                return Ok(());
            }
            tokio::select! {
                _ = ticks.tick() => {
                    if let Err(error) = self.sweep_retention().await {
                        report(&error);
                    }
                }
                changed = stopped.changed() => {
                    changed.map_err(|_| storage_error())?;
                }
            }
        }
    }

    pub async fn run_cross_process_reconciler(
        &self,
        mut stopped: watch::Receiver<bool>,
        report: &BusReconcileReport,
    ) -> Result<()> {
        let mut changes = self.store.profile_changes();
        let mut status = self.store.profile_change_status();
        let mut observed = HashMap::new();
        let mut revive = BUS_RECONCILE_RETRY_INITIAL_BACKOFF;
        changes.mark_changed();
        status.mark_changed();
        loop {
            if *stopped.borrow() {
                return Ok(());
            }
            let watcher_failed = status.borrow().is_err();
            tokio::select! {
                changed = changes.changed() => {
                    changed.map_err(|_| storage_error())?;
                    changes.borrow_and_update();
                    if !self.reconcile_until_settled(&mut observed, &mut stopped, report).await? {
                        return Ok(());
                    }
                }
                changed = status.changed() => {
                    changed.map_err(|_| storage_error())?;
                    let current = status.borrow_and_update().clone();
                    match current {
                        Ok(()) => revive = BUS_RECONCILE_RETRY_INITIAL_BACKOFF,
                        Err(error) => report(&error),
                    }
                }
                () = tokio::time::sleep(revive), if watcher_failed => {
                    self.store.ensure_profile_changes();
                    revive = next_retry_backoff(revive);
                }
                changed = stopped.changed() => {
                    changed.map_err(|_| storage_error())?;
                }
            }
        }
    }

    async fn reconcile_until_settled(
        &self,
        observed: &mut HashMap<String, ObservedRecipient>,
        stopped: &mut watch::Receiver<bool>,
        report: &BusReconcileReport,
    ) -> Result<bool> {
        let mut backoff = BUS_RECONCILE_RETRY_INITIAL_BACKOFF;
        loop {
            let Err(error) = self.reconcile_peer_commits(observed).await else {
                return Ok(true);
            };
            if !self.store.profile_changes_open()? {
                return Err(error);
            }
            report(&error);
            tokio::select! {
                () = tokio::time::sleep(backoff) => {}
                changed = stopped.changed() => {
                    changed.map_err(|_| storage_error())?;
                }
            }
            if *stopped.borrow() {
                return Ok(false);
            }
            backoff = next_retry_backoff(backoff);
        }
    }

    pub fn spawn_cross_process_reconciler(
        &self,
        report: BusReconcileReport,
    ) -> Result<BusReconciler> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| storage_error())?;
        let (stop, stopped) = watch::channel(false);
        let service = self.clone();
        let task = runtime.spawn(async move {
            let finished = service.run_cross_process_reconciler(stopped, &report).await;
            if let Err(error) = &finished {
                report(error);
            }
            finished
        });
        Ok(BusReconciler { stop, task: Some(task) })
    }

    async fn reconcile_peer_commits(
        &self,
        observed: &mut HashMap<String, ObservedRecipient>,
    ) -> Result<()> {
        let recipients: HashSet<String> =
            self.signals.lock().map_err(|_| storage_error())?.recipients.keys().cloned().collect();
        observed.retain(|recipient, _| recipients.contains(recipient));
        let human = self.gui_human.lock().map_err(|_| storage_error())?.clone();
        for recipient in recipients {
            let principal = BusPrincipalId(recipient);
            let state = observed.entry(principal.0.clone()).or_default();
            self.poll_pending_delivery(&principal, &mut state.pending).await?;
            self.poll_run_mailbox_revisions(&principal, &mut state.mailboxes).await?;
            if human.as_ref() == Some(&principal) {
                self.poll_gui_receipts(&principal, &mut state.receipts).await?;
            }
        }
        Ok(())
    }

    async fn poll_gui_receipts(
        &self,
        human: &BusPrincipalId,
        observed: &mut Vec<StoredBusReceiptState>,
    ) -> Result<()> {
        let current = self.store.gui_receipt_states(human.0.clone()).await?;
        if current != *observed {
            *observed = current;
            self.notify(&human.0)?;
        }
        Ok(())
    }

    pub fn subscribe_recipient(
        &self,
        recipient: BusPrincipalId,
        after_seq: i64,
    ) -> Result<(BusSubscription, watch::Receiver<u64>, watch::Receiver<bool>)> {
        if recipient.0.is_empty() || recipient.0.len() > BUS_MAX_ID_BYTES || after_seq < 0 {
            return Err(reject(AgentBusRejection::InvalidReference));
        }
        let is_gui =
            self.gui_human.lock().map_err(|_| storage_error())?.as_ref() == Some(&recipient);
        let mut signals = self.signals.lock().map_err(|_| storage_error())?;
        if signals.subscriptions.len() >= BUS_MAX_LIVE_SUBSCRIPTIONS {
            return Err(reject(AgentBusRejection::SubscriptionCapacity));
        }
        if !signals.recipients.contains_key(&recipient.0)
            && signals.recipients.len() >= BUS_MAX_SIGNAL_RECIPIENTS
        {
            return Err(reject(AgentBusRejection::SubscriptionCapacity));
        }
        signals.next_subscription_id =
            signals.next_subscription_id.checked_add(1).ok_or_else(storage_error)?;
        let subscription_id = signals.next_subscription_id;
        let entry = signals.recipients.entry(recipient.0.clone()).or_insert_with(|| {
            let revision = if is_gui {
                self.gui_receipt_changes.clone()
            } else {
                watch::channel(INITIAL_REVISION).0
            };
            RecipientSignal { revision, subscribers: 0 }
        });
        entry.subscribers = entry.subscribers.checked_add(1).ok_or_else(storage_error)?;
        let changes = entry.revision.subscribe();
        let (stop, stopped) = watch::channel(false);
        let first_subscription = signals.subscriptions.is_empty();
        signals
            .subscriptions
            .insert(subscription_id, SubscriptionSignal { recipient: recipient.0.clone(), stop });
        if first_subscription {
            self.store.activate_profile_changes();
        }
        Ok((BusSubscription { subscription_id, initial_seq: after_seq }, changes, stopped))
    }

    pub(crate) async fn wake_pending_delivery(&self, recipient: BusPrincipalId) -> Result<()> {
        if !self.pending_delivery_sequences(&recipient).await?.is_empty() {
            self.notify(&recipient.0)?;
        }
        Ok(())
    }

    pub async fn pending_delivery_sequences(&self, recipient: &BusPrincipalId) -> Result<Vec<i64>> {
        self.store.pending_bus_delivery_sequences(recipient.0.clone()).await
    }

    pub async fn run_mailbox_revisions(
        &self,
        recipient: &BusPrincipalId,
    ) -> Result<Vec<StoredBusMailboxRevision>> {
        self.store.run_mailbox_revisions(recipient.0.clone()).await
    }

    pub async fn poll_run_mailbox_revisions(
        &self,
        recipient: &BusPrincipalId,
        observed: &mut Vec<StoredBusMailboxRevision>,
    ) -> Result<()> {
        let current = self.run_mailbox_revisions(recipient).await?;
        if current != *observed {
            *observed = current;
            self.notify(&recipient.0)?;
        }
        Ok(())
    }

    pub async fn poll_pending_delivery(
        &self,
        recipient: &BusPrincipalId,
        observed: &mut Vec<i64>,
    ) -> Result<()> {
        let pending = self.pending_delivery_sequences(recipient).await?;
        let added = pending.iter().any(|sequence| observed.binary_search(sequence).is_err());
        *observed = pending;
        if added {
            self.notify(&recipient.0)?;
        }
        Ok(())
    }

    pub fn unsubscribe(&self, subscription_id: u64) -> Result<()> {
        let mut signals = self.signals.lock().map_err(|_| storage_error())?;
        let subscription = signals
            .subscriptions
            .remove(&subscription_id)
            .ok_or_else(|| reject(AgentBusRejection::InvalidReference))?;
        subscription.stop.send_replace(true);
        signals.release_recipient(&subscription.recipient)?;
        self.park_profile_changes_when_idle(&signals);
        Ok(())
    }

    pub fn finish_subscription(&self, subscription_id: u64) -> Result<()> {
        let mut signals = self.signals.lock().map_err(|_| storage_error())?;
        if let Some(subscription) = signals.subscriptions.remove(&subscription_id) {
            signals.release_recipient(&subscription.recipient)?;
            self.park_profile_changes_when_idle(&signals);
        }
        Ok(())
    }

    fn park_profile_changes_when_idle(&self, signals: &BusSignals) {
        if signals.subscriptions.is_empty() {
            self.store.deactivate_profile_changes();
        }
    }

    fn notify(&self, recipient: &str) -> Result<()> {
        let mut signals = self.signals.lock().map_err(|_| storage_error())?;
        if let Some(signal) = signals.recipients.get_mut(recipient)
            && !signal.revision.send_if_modified(|revision| {
                if let Some(next) = revision.checked_add(1) {
                    *revision = next;
                    true
                } else {
                    false
                }
            })
        {
            return Err(storage_error());
        }
        Ok(())
    }

    async fn notify_with_run(&self, recipient: &str) -> Result<()> {
        self.notify(recipient)?;
        if let Some(run_id) = self.store.current_session_run_id(recipient.to_owned()).await? {
            self.notify(&run_id)?;
        }
        Ok(())
    }

    fn notify_gui_if_registered(&self) -> Result<()> {
        let human = self.gui_human.lock().map_err(|_| storage_error())?.clone();
        if let Some(human) = human {
            self.notify(&human.0)?;
        }
        Ok(())
    }
}

fn mailbox_mode(mode: &str) -> Result<MailboxMode> {
    match mode {
        "accept" => Ok(MailboxMode::Accept),
        "hold" => Ok(MailboxMode::Hold),
        "refuse" => Ok(MailboxMode::Refuse),
        _ => Err(storage_error()),
    }
}

fn mode_name(mode: MailboxMode) -> &'static str {
    match mode {
        MailboxMode::Accept => "accept",
        MailboxMode::Hold => "hold",
        MailboxMode::Refuse => "refuse",
    }
}

impl BusSignals {
    fn new() -> Self {
        Self {
            next_subscription_id: INITIAL_SUBSCRIPTION_ID,
            recipients: HashMap::new(),
            subscriptions: HashMap::new(),
        }
    }

    fn release_recipient(&mut self, recipient: &str) -> Result<()> {
        let signal = self.recipients.get_mut(recipient).ok_or_else(storage_error)?;
        signal.subscribers = signal.subscribers.checked_sub(1).ok_or_else(storage_error)?;
        if signal.subscribers == 0 {
            self.recipients.remove(recipient);
        }
        Ok(())
    }
}

fn prepare_send(
    context: StoredBusSendContext,
    authenticated_sender: BusPrincipalId,
    request: SendBusMessageRequest,
    now_ms: i64,
) -> Result<StoredBusSendDecision> {
    if let Some(existing) = context.existing {
        let requested: BTreeSet<&str> = request.recipients.iter().map(|id| id.0.as_str()).collect();
        let stored: BTreeSet<&str> = existing.recipient_ids.iter().map(String::as_str).collect();
        if existing.thread_id != request.thread_id.0
            || existing.kind != request.kind
            || existing.body != request.body
            || existing.parent_message_id != request.parent_message_id.map(|id| id.0)
            || requested != stored
        {
            return Err(reject(AgentBusRejection::DuplicateKeyConflict));
        }
        return Ok(StoredBusSendDecision::Existing(existing.outcome));
    }
    validate_kind(&context.thread_kind, request.kind)?;
    if context.recent_sends >= BUS_MAX_SENDS_PER_WINDOW {
        return Err(reject(AgentBusRejection::RateLimited));
    }
    let hop_count = match context.parent_hops {
        Some(parent_hops) => {
            parent_hops.checked_add(1).ok_or_else(|| reject(AgentBusRejection::HopLimit))?
        }
        None => 0,
    };
    if hop_count > BUS_MAX_HOPS_PER_THREAD {
        return Err(reject(AgentBusRejection::HopLimit));
    }
    let provenance = match context.sender_kind.as_str() {
        "human" => BusProvenance::Human,
        "review_thread" => BusProvenance::ReviewBridge,
        "agent_run" | "agent_session" => BusProvenance::Agent,
        _ => return Err(reject(AgentBusRejection::StorageUnavailable)),
    };
    let mut recipients = Vec::with_capacity(context.recipients.len());
    for recipient in context.recipients {
        let same_group =
            context.sender_run_group.is_some() && context.sender_run_group == recipient.run_group;
        if !same_group
            && context.sender_kind != "human"
            && recipient.kind != "human"
            && !recipient.granted
        {
            return Err(reject(AgentBusRejection::GrantDenied));
        }
        let mode = match recipient.mailbox_mode.as_deref() {
            Some("accept") => "accept",
            Some("hold") => "hold",
            Some("refuse") => "refuse",
            None if same_group => "accept",
            None => "hold",
            Some(_) => return Err(reject(AgentBusRejection::StorageUnavailable)),
        };
        let pending_cap = match recipient.pending_cap {
            Some(cap) => cap,
            None => BUS_DEFAULT_PENDING_CAP,
        };
        if mode != "refuse" && recipient.queued >= pending_cap {
            return Err(reject(AgentBusRejection::QueueFull));
        }
        recipients.push(StoredBusRecipient {
            principal_id: recipient.principal_id,
            state: match mode {
                "hold" => "held",
                "refuse" => "refused",
                _ => "pending",
            }
            .to_owned(),
            refusal_reason: (mode == "refuse").then(|| MAILBOX_REFUSAL_REASON.to_owned()),
        });
    }
    Ok(StoredBusSendDecision::Send(StoredBusSend {
        id: shared_types::BusMessageId(new_id()?),
        thread_id: request.thread_id,
        sender_id: authenticated_sender.0,
        provenance,
        kind: request.kind,
        body: request.body,
        idempotency_key: request.idempotency_key,
        parent_message_id: request.parent_message_id,
        hop_count,
        sent_at_ms: now_ms,
        recipients,
    }))
}

fn validate_page(request: &BusPageRequest) -> Result<()> {
    if request.after_seq < 0 || request.limit == 0 || request.limit > BUS_MAX_PAGE {
        Err(reject(AgentBusRejection::InvalidReference))
    } else {
        Ok(())
    }
}

fn page_from_rows(rows: Vec<StoredBusPageRow>, after_seq: i64, limit: u32) -> Result<BusPage> {
    let has_more = rows.len() > limit as usize;
    let next_seq = match rows.iter().take(limit as usize).next_back() {
        Some(row) => row.seq,
        None => after_seq,
    };
    let rows: Vec<BusDeliverySummary> = rows
        .into_iter()
        .take(limit as usize)
        .map(|row| {
            Ok(BusDeliverySummary {
                id: BusDeliveryId(row.delivery_id),
                message_id: shared_types::BusMessageId(row.message_id),
                thread_id: BusThreadId(row.thread_id),
                sender: BusPrincipalId(row.sender_id),
                kind: row.kind,
                state: delivery_state(&row.state)?,
                sent_at_ms: row.sent_at_ms,
            })
        })
        .collect::<Result<_>>()?;
    Ok(BusPage { rows, next_seq, has_more })
}

fn run_page_from_rows(rows: Vec<StoredBusPageRow>, after_seq: i64, limit: u32) -> Result<BusPage> {
    let mut page_len = 0;
    let mut sequence_count = 0;
    let mut previous_seq = None;
    for row in &rows {
        if previous_seq != Some(row.seq) {
            if sequence_count == limit {
                break;
            }
            sequence_count += 1;
            previous_seq = Some(row.seq);
        }
        page_len += 1;
    }
    let has_more = page_len < rows.len();
    let page_limit = u32::try_from(page_len).map_err(|_| storage_error())?;
    let mut page = page_from_rows(rows, after_seq, page_limit)?;
    page.has_more = has_more;
    Ok(page)
}

pub fn steer_thread(run_id: AgentRunId) -> BusThreadId {
    BusThreadId(format!("{STEER_THREAD_PREFIX}{}", run_id.to_hex()))
}

fn recent_page(
    mut rows: Vec<StoredBusConversationRow>,
    limit: u32,
    human: &BusPrincipalId,
) -> Result<BusConversationPage> {
    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    rows.reverse();
    let page = conversation_page_from_rows(rows, 0, limit, human)?;
    Ok(BusConversationPage { has_more, ..page })
}

fn conversation_page_from_rows(
    rows: Vec<StoredBusConversationRow>,
    after_seq: i64,
    limit: u32,
    human: &BusPrincipalId,
) -> Result<BusConversationPage> {
    let has_more = rows.len() > limit as usize;
    let next_seq =
        rows.iter().take(limit as usize).next_back().map_or(after_seq, |row| row.message.seq);
    let rows = rows
        .into_iter()
        .take(limit as usize)
        .map(|row| {
            let receipts: Vec<BusConversationReceipt> = row
                .deliveries
                .into_iter()
                .map(|delivery| {
                    Ok(BusConversationReceipt {
                        id: BusDeliveryId(delivery.id),
                        recipient: BusPrincipalId(delivery.recipient_id),
                        state: delivery_state(&delivery.state)?,
                        acked_at_ms: delivery.acked_at_ms,
                        refusal_reason: delivery.refusal_reason,
                    })
                })
                .collect::<Result<_>>()?;
            if row.message.provenance == BusProvenance::Human {
                Ok(BusConversationEntry {
                    message: row.message,
                    review_ref: row.review_ref,
                    delivery: None,
                    receipts,
                })
            } else {
                let delivery = receipts
                    .into_iter()
                    .find(|receipt| receipt.recipient == *human)
                    .ok_or_else(storage_error)?;
                Ok(BusConversationEntry {
                    message: row.message,
                    review_ref: row.review_ref,
                    delivery: Some(delivery),
                    receipts: Vec::new(),
                })
            }
        })
        .collect::<Result<_>>()?;
    Ok(BusConversationPage { rows, next_seq, has_more })
}

fn validate_request(request: &SendBusMessageRequest) -> Result<()> {
    if request.body.len() > BUS_MESSAGE_MAX_BODY_BYTES {
        return Err(reject(AgentBusRejection::BodyTooLarge));
    }
    if request.body.is_empty()
        || request
            .body
            .chars()
            .any(|character| character.is_control() && character != '\n' && character != '\t')
    {
        return Err(reject(AgentBusRejection::InvalidBody));
    }
    let distinct_recipients: BTreeSet<&str> =
        request.recipients.iter().map(|id| id.0.as_str()).collect();
    if request.recipients.is_empty()
        || request.recipients.len() > BUS_MAX_RECIPIENTS
        || distinct_recipients.len() != request.recipients.len()
        || request.recipients.iter().any(|id| id.0.is_empty() || id.0.len() > BUS_MAX_ID_BYTES)
        || request.thread_id.0.is_empty()
        || request.thread_id.0.len() > BUS_MAX_ID_BYTES
        || request.idempotency_key.is_empty()
        || request.idempotency_key.len() > BUS_MAX_IDEMPOTENCY_KEY_BYTES
        || request.idempotency_key.chars().any(char::is_control)
        || request
            .parent_message_id
            .as_ref()
            .is_some_and(|id| id.0.is_empty() || id.0.len() > BUS_MAX_ID_BYTES)
    {
        return Err(reject(AgentBusRejection::InvalidReference));
    }
    Ok(())
}

fn validate_kind(thread_kind: &str, message_kind: BusMessageKind) -> Result<()> {
    let valid = matches!(
        (thread_kind, message_kind),
        ("note", BusMessageKind::Note)
            | ("question", BusMessageKind::Question | BusMessageKind::Answer)
            | ("handoff", BusMessageKind::Handoff | BusMessageKind::Note)
            | (
                "review",
                BusMessageKind::ReviewRequest | BusMessageKind::ReviewReply | BusMessageKind::Note
            )
    );
    if valid { Ok(()) } else { Err(reject(AgentBusRejection::InvalidBody)) }
}

fn delivery_state(state: &str) -> Result<DeliveryState> {
    match state {
        "pending" => Ok(DeliveryState::Pending),
        "held" => Ok(DeliveryState::Held),
        "leased" => Ok(DeliveryState::Leased),
        "acked" => Ok(DeliveryState::Acked),
        "dead" => Ok(DeliveryState::Dead),
        "refused" => Ok(DeliveryState::Refused),
        _ => Err(reject(AgentBusRejection::StorageUnavailable)),
    }
}

fn new_id() -> Result<String> {
    random_hex::<BUS_ID_BYTES>().map_err(|_| storage_error())
}

fn reject(reason: AgentBusRejection) -> Error {
    Error::AgentBus { reason }
}

fn next_retry_backoff(backoff: Duration) -> Duration {
    backoff.saturating_mul(BUS_RECONCILE_RETRY_GROWTH).min(BUS_RECONCILE_RETRY_MAX_BACKOFF)
}

fn storage_error() -> Error {
    reject(AgentBusRejection::StorageUnavailable)
}
