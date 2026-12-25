use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::agent_records::{
    StoredAgentRun, StoredAgentRunInboxWake, StoredBusClockState, StoredBusDeliveryRow,
    StoredBusGrant, StoredBusMailboxRow, StoredBusMessage, StoredBusPrincipal,
    StoredBusRetentionCursor, StoredBusThread,
};
use crate::durable_engine::DurableEngine;
use crate::engine::{
    AGENT_RUN_INBOX_WAKES, AGENT_RUNS, AGENT_RUNS_BY_GROUP, AGENT_RUNS_BY_SESSION, BUS_CLOCK_STATE,
    BUS_DELIVERIES, BUS_DELIVERIES_BY_LEASE_EXPIRY, BUS_DELIVERIES_BY_MESSAGE,
    BUS_DELIVERIES_BY_RECIPIENT_STATE, BUS_GRANTS, BUS_MAILBOXES, BUS_MESSAGES, BUS_MESSAGES_BY_ID,
    BUS_MESSAGES_BY_IDEMPOTENCY, BUS_MESSAGES_BY_PARENT, BUS_MESSAGES_BY_SENT_AT,
    BUS_MESSAGES_BY_THREAD, BUS_PRINCIPALS, BUS_PRINCIPALS_BY_RUN, BUS_RETENTION_CURSOR,
    BUS_THREADS, Keyspace, Record, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::agent_runs::stage_event_clock;
use crate::sql::error::sql_failure;
use crate::sql::subjects::STORE_SUBJECT;

const CLAIM_OPERATION: &str = "store_claim_bus_delivery";
const PAGE_OPERATION: &str = "store_bus_page";
const RETENTION_OPERATION: &str = "store_sweep_bus_retention";
const READ_OPERATION: &str = "store_read_bus_delivery";
pub(crate) const GUI_PRINCIPAL_ID: &str = "gui-human";
const NOTE_THREAD_KIND: &str = "note";
const HUMAN_KIND: &str = "human";
const REVIEW_THREAD_KIND: &str = "review_thread";
const REVIEW_KIND: &str = "review";
const THREAD_SCOPE: &str = "thread";
const ACCEPT_MODE: &str = "accept";
const AGENT_RUN_KIND: &str = "agent_run";
const AGENT_SESSION_KIND: &str = "agent_session";
const RUN_COMPLETED: &str = "completed";
const RUN_FAILED: &str = "failed";
const RUN_CANCELLED: &str = "cancelled";
const RUN_RUNNING: &str = "running";
const REPOSITORY_SCOPE: &str = "repository";
const RUN_GROUP_SCOPE: &str = "run_group";
const STATE_PENDING: &str = "pending";
const STATE_HELD: &str = "held";
const STATE_LEASED: &str = "leased";
const STATE_REFUSED: &str = "refused";
const STATE_ACKED: &str = "acked";
const STATE_DEAD: &str = "dead";
const REVIEW_REFERENCE_MAX_BYTES: usize = 512;
const GUI_MAILBOX_PENDING_CAP: i64 = 50;
const REVIEW_PRINCIPAL_PREFIX: &str = "review-principal-";
const REVIEW_THREAD_PREFIX: &str = "review-thread-";
const SESSION_PRINCIPAL_PREFIX: &str = "agent-session-";
const RETIRED_RECIPIENT_REASON: &str = "recipient_retired";
const MAILBOX_REFUSAL_REASON: &str = "mailbox_refused";
const INVALID_TIMESTAMP: &str = "bus timestamp or lease is invalid";
const INVALID_PAGE_LIMIT: &str = "bus page limit is invalid";
const INVALID_DELIVERY_RECEIPT: &str = "stored bus delivery receipt is invalid";
const INVALID_RETENTION_CURSOR: &str = "stored bus retention cursor is invalid";
const ONE: i64 = 1;
const ABSENT_PARENT_LENGTH: u64 = u64::MAX;
const RETENTION_CURSOR_START_SENT_AT_MS: i64 = i64::MIN;
const RETENTION_CURSOR_START_SEQ: i64 = 0;
const RETENTION_SCAN_PHASE: &str = "scan";
const RETENTION_DELETE_PHASE: &str = "delete";
const RETENTION_ELIGIBLE: i32 = 1;
const RETENTION_INELIGIBLE: i32 = 0;
const RETENTION_RECEIPT_LOOKAHEAD: u32 = 1;
pub const BUS_DELIVERY_MAX_ATTEMPTS: u32 = 5;
pub(crate) const BUS_CLAIM_EXPIRY_BATCH_SIZE: usize = 256;
pub const BUS_MESSAGE_MAX_BODY_BYTES: usize = 1_000_000;
pub const BUS_RETENTION_BATCH_SIZE: u32 = 256;
const DANGLING_INDEX: &str = "bus index entry has no record";

pub trait BusClock: Send + Sync {
    fn now_ms(&self) -> Result<i64>;
}

pub struct SystemBusClock;

impl BusClock for SystemBusClock {
    fn now_ms(&self) -> Result<i64> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| bus_storage_error(&error.to_string()))?;
        i64::try_from(elapsed.as_millis()).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRecipient {
    pub principal_id: String,
    pub state: String,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSend {
    pub id: BusMessageId,
    pub thread_id: BusThreadId,
    pub sender_id: String,
    pub provenance: BusProvenance,
    pub kind: BusMessageKind,
    pub body: String,
    pub idempotency_key: String,
    pub parent_message_id: Option<BusMessageId>,
    pub hop_count: u32,
    pub sent_at_ms: i64,
    pub recipients: Vec<StoredBusRecipient>,
}

pub struct StoredBusSendRequest {
    pub sender_id: String,
    pub thread_id: String,
    pub recipient_ids: Vec<String>,
    pub parent_id: Option<String>,
    pub idempotency_key: String,
    pub window_start_ms: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSendOutcome {
    pub message_id: BusMessageId,
    pub seq: i64,
    pub duplicate: bool,
    pub refusals: Vec<StoredBusRefusalReceipt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredBusRefusalKind {
    MailboxRefused,
    RecipientRetired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRefusalReceipt {
    pub recipient: String,
    pub kind: StoredBusRefusalKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRetentionOutcome {
    pub deleted: u32,
    pub recipients: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusClaim {
    pub recipient_id: String,
    pub delivery_id: Option<String>,
    pub owner_instance: String,
    pub fence: u64,
    pub lease_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusDelivery {
    pub delivery_id: String,
    pub seq: i64,
    pub message_id: BusMessageId,
    pub thread_id: BusThreadId,
    pub sender_id: String,
    pub provenance: BusProvenance,
    pub kind: BusMessageKind,
    pub body: String,
    pub sent_at_ms: i64,
    pub recipient_id: String,
    pub state: String,
    pub attempts: u32,
    pub claim_generation: u64,
    pub leased_until_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusAck {
    pub delivery_id: String,
    pub recipient_id: String,
    pub owner_instance: String,
    pub fence: u64,
    pub claim_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRunPrincipal {
    pub principal_id: String,
    pub owner_instance: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusSendContext {
    pub sender_kind: String,
    pub sender_run_group: Option<String>,
    pub thread_kind: String,
    pub parent_hops: Option<u32>,
    pub recent_sends: u32,
    pub existing: Option<StoredBusExisting>,
    pub recipients: Vec<StoredBusRecipientContext>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusExisting {
    pub outcome: StoredBusSendOutcome,
    pub thread_id: String,
    pub kind: BusMessageKind,
    pub body: String,
    pub parent_message_id: Option<String>,
    pub recipient_ids: Vec<String>,
}

pub enum StoredBusSendDecision {
    Existing(StoredBusSendOutcome),
    Send(StoredBusSend),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusRecipientContext {
    pub principal_id: String,
    pub kind: String,
    pub run_group: Option<String>,
    pub mailbox_mode: Option<String>,
    pub pending_cap: Option<u32>,
    pub queued: u32,
    pub granted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusPageRow {
    pub delivery_id: String,
    pub message_id: String,
    pub thread_id: String,
    pub sender_id: String,
    pub kind: BusMessageKind,
    pub state: String,
    pub sent_at_ms: i64,
    pub seq: i64,
}

fn digest(send: &StoredBusSend) -> String {
    let mut recipients: Vec<&StoredBusRecipient> = send.recipients.iter().collect();
    recipients.sort_unstable_by(|left, right| {
        (&left.principal_id, &left.state, &left.refusal_reason).cmp(&(
            &right.principal_id,
            &right.state,
            &right.refusal_reason,
        ))
    });
    recipients.dedup_by(|left, right| *left == *right);
    let mut hash = Sha256::new();
    update_digest_field(&mut hash, send.body.as_bytes());
    update_digest_field(&mut hash, provenance(&send.provenance).as_bytes());
    update_digest_field(&mut hash, &send.hop_count.to_be_bytes());
    update_digest_field(&mut hash, message_kind(&send.kind).as_bytes());
    update_digest_field(&mut hash, send.thread_id.0.as_bytes());
    hash.update((recipients.len() as u64).to_be_bytes());
    for recipient in recipients {
        update_digest_field(&mut hash, recipient.principal_id.as_bytes());
        update_digest_field(&mut hash, recipient.state.as_bytes());
        match &recipient.refusal_reason {
            Some(reason) => update_digest_field(&mut hash, reason.as_bytes()),
            None => hash.update(ABSENT_PARENT_LENGTH.to_be_bytes()),
        }
    }
    if let Some(parent) = &send.parent_message_id {
        update_digest_field(&mut hash, parent.0.as_bytes());
    } else {
        hash.update(ABSENT_PARENT_LENGTH.to_be_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn update_digest_field(hash: &mut Sha256, value: &[u8]) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value);
}

fn new_id() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| bus_storage_error(&error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn message_kind(kind: &BusMessageKind) -> &'static str {
    match kind {
        BusMessageKind::Note => "note",
        BusMessageKind::Question => "question",
        BusMessageKind::Answer => "answer",
        BusMessageKind::Handoff => "handoff",
        BusMessageKind::ReviewRequest => "review_request",
        BusMessageKind::ReviewReply => "review_reply",
    }
}

fn parse_kind(kind: &str) -> Result<BusMessageKind> {
    match kind {
        "note" => Ok(BusMessageKind::Note),
        "question" => Ok(BusMessageKind::Question),
        "answer" => Ok(BusMessageKind::Answer),
        "handoff" => Ok(BusMessageKind::Handoff),
        "review_request" => Ok(BusMessageKind::ReviewRequest),
        "review_reply" => Ok(BusMessageKind::ReviewReply),
        _ => Err(bus_storage_error("stored bus message kind is invalid")),
    }
}

fn provenance(provenance: &BusProvenance) -> &'static str {
    match provenance {
        BusProvenance::Agent => "agent",
        BusProvenance::Human => "human",
        BusProvenance::ReviewBridge => "review_bridge",
    }
}

fn parse_provenance(provenance: &str) -> Result<BusProvenance> {
    match provenance {
        "agent" => Ok(BusProvenance::Agent),
        "human" => Ok(BusProvenance::Human),
        "review_bridge" => Ok(BusProvenance::ReviewBridge),
        _ => Err(bus_storage_error("stored bus provenance is invalid")),
    }
}

fn validate_delivery_receipt(
    state: &str,
    acked_at_ms: Option<i64>,
    operation: &'static str,
) -> Result<()> {
    match (state, acked_at_ms) {
        (STATE_ACKED, Some(at_ms)) if at_ms >= 0 => Ok(()),
        (STATE_PENDING | STATE_HELD | STATE_LEASED | STATE_DEAD | STATE_REFUSED, None) => Ok(()),
        _ => Err(sql_failure(operation, STORE_SUBJECT, INVALID_DELIVERY_RECEIPT.to_owned())),
    }
}

fn bus_storage_error(detail: &str) -> Error {
    sql_failure(CLAIM_OPERATION, STORE_SUBJECT, detail.to_owned())
}

fn rejection(reason: AgentBusRejection) -> Error {
    Error::AgentBus { reason }
}

fn invalid_reference() -> Error {
    rejection(AgentBusRejection::InvalidReference)
}

fn grant_denied() -> Error {
    rejection(AgentBusRejection::GrantDenied)
}

fn principal_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn delivery_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn message_key(seq: i64) -> RecordKey {
    RecordKey::new().i64(seq)
}

fn run_key(run_id: &str) -> RecordKey {
    RecordKey::new().text(run_id)
}

fn recipient_state_key(row: &StoredBusDeliveryRow) -> RecordKey {
    RecordKey::new().text(&row.recipient_id).text(&row.state).i64(row.message_seq).text(&row.id)
}

fn lease_expiry_key(row: &StoredBusDeliveryRow) -> Option<RecordKey> {
    match (row.state.as_str(), row.leased_until_ms) {
        (STATE_LEASED, Some(leased_until_ms)) => {
            Some(RecordKey::new().i64(leased_until_ms).text(&row.id))
        }
        _ => None,
    }
}

fn message_delivery_key(row: &StoredBusDeliveryRow) -> RecordKey {
    RecordKey::new().text(&row.message_id).text(&row.id)
}

fn is_terminal_run(run: &StoredAgentRun) -> bool {
    matches!(run.state.as_str(), RUN_COMPLETED | RUN_FAILED | RUN_CANCELLED)
}

fn belongs_to_run(principal: &StoredBusPrincipal, run: &StoredAgentRun) -> bool {
    (principal.kind == AGENT_RUN_KIND && principal.id == run.run_id)
        || (principal.kind == AGENT_SESSION_KIND
            && principal.session_id.is_some()
            && principal.session_id == run.resume_session_id)
}

fn owned_by_running_run(principal: &StoredBusPrincipal, run: &StoredAgentRun) -> bool {
    run.state == RUN_RUNNING
        && run.owner_instance_id.is_some()
        && principal.owner_instance == run.owner_instance_id
        && Some(principal.owner_fence) == run.lease_fence
}

fn new_principal(id: &str, kind: &str, created_at_ms: i64) -> StoredBusPrincipal {
    StoredBusPrincipal {
        id: id.to_owned(),
        kind: kind.to_owned(),
        run_id: None,
        session_id: None,
        repository_id: None,
        owner_instance: None,
        owner_fence: 0,
        created_at_ms,
        retired_at_ms: None,
    }
}

fn accepting_mailbox(principal_id: &str, changed_at_ms: i64) -> StoredBusMailboxRow {
    StoredBusMailboxRow {
        principal_id: principal_id.to_owned(),
        mode: ACCEPT_MODE.to_owned(),
        pending_cap: GUI_MAILBOX_PENDING_CAP,
        changed_at_ms,
        revision: 0,
    }
}

fn initial_cursor() -> StoredBusRetentionCursor {
    StoredBusRetentionCursor {
        sent_at_ms: RETENTION_CURSOR_START_SENT_AT_MS,
        seq: RETENTION_CURSOR_START_SEQ,
        high_water_sent_at_ms: None,
        high_water_seq: None,
        receipt_message_id: None,
        receipt_id: None,
        receipt_phase: None,
        receipt_eligible: RETENTION_ELIGIBLE,
    }
}

fn get_principal(snapshot: &Snapshot, id: &str) -> Result<Option<Record<StoredBusPrincipal>>> {
    snapshot.get(&BUS_PRINCIPALS, &principal_key(id))
}

fn live_principal(snapshot: &Snapshot, id: &str) -> Result<Option<Record<StoredBusPrincipal>>> {
    Ok(get_principal(snapshot, id)?.filter(|record| record.value.retired_at_ms.is_none()))
}

fn get_mailbox(snapshot: &Snapshot, id: &str) -> Result<Option<Record<StoredBusMailboxRow>>> {
    snapshot.get(&BUS_MAILBOXES, &principal_key(id))
}

fn get_run(snapshot: &Snapshot, run_id: &str) -> Result<Option<StoredAgentRun>> {
    Ok(snapshot.get(&AGENT_RUNS, &run_key(run_id))?.map(|record| record.value))
}

fn principal_run(
    snapshot: &Snapshot,
    principal: &StoredBusPrincipal,
) -> Result<Option<StoredAgentRun>> {
    match &principal.run_id {
        Some(run_id) => get_run(snapshot, run_id),
        None => Ok(None),
    }
}

fn run_principals(snapshot: &Snapshot, run_id: &str) -> Result<Vec<Record<StoredBusPrincipal>>> {
    let mut principals = Vec::new();
    for (_, index) in
        snapshot.scan_prefix(&BUS_PRINCIPALS_BY_RUN, &RecordKey::new().text(run_id))?
    {
        let principal = get_principal(snapshot, &index.value)?
            .ok_or_else(|| bus_storage_error(DANGLING_INDEX))?;
        principals.push(principal);
    }
    Ok(principals)
}

fn require_human(snapshot: &Snapshot, human_id: &str) -> Result<()> {
    match live_principal(snapshot, human_id)? {
        Some(record) if record.value.kind == HUMAN_KIND => Ok(()),
        Some(_) | None => Err(grant_denied()),
    }
}

fn load_clock(snapshot: &Snapshot) -> Result<(RecordVersion, StoredBusClockState)> {
    match snapshot.get(&BUS_CLOCK_STATE, &RecordKey::new())? {
        Some(record) => Ok((record.version, record.value)),
        None => Ok((RecordVersion::ABSENT, StoredBusClockState { last_seen_ms: 0, last_seq: 0 })),
    }
}

fn load_cursor(snapshot: &Snapshot) -> Result<(RecordVersion, StoredBusRetentionCursor)> {
    match snapshot.get(&BUS_RETENTION_CURSOR, &RecordKey::new())? {
        Some(record) => Ok((record.version, record.value)),
        None => Ok((RecordVersion::ABSENT, initial_cursor())),
    }
}

fn deleting_message(snapshot: &Snapshot) -> Result<Option<String>> {
    let (_, cursor) = load_cursor(snapshot)?;
    Ok(cursor
        .receipt_message_id
        .filter(|_| cursor.receipt_phase.as_deref() == Some(RETENTION_DELETE_PHASE)))
}

fn is_available(deleting: &Option<String>, message_id: &str) -> bool {
    deleting.as_deref() != Some(message_id)
}

fn ensure_bus_message_available(snapshot: &Snapshot, message_id: &str) -> Result<()> {
    if is_available(&deleting_message(snapshot)?, message_id) {
        Ok(())
    } else {
        Err(invalid_reference())
    }
}

fn message_by_seq(snapshot: &Snapshot, seq: i64) -> Result<Option<StoredBusMessage>> {
    Ok(snapshot.get(&BUS_MESSAGES, &message_key(seq))?.map(|record| record.value))
}

fn message_by_id(snapshot: &Snapshot, id: &str) -> Result<Option<StoredBusMessage>> {
    match snapshot.get(&BUS_MESSAGES_BY_ID, &RecordKey::new().text(id))? {
        Some(index) => message_by_seq(snapshot, index.value),
        None => Ok(None),
    }
}

fn message_by_idempotency(
    snapshot: &Snapshot,
    sender_id: &str,
    idempotency_key: &str,
) -> Result<Option<StoredBusMessage>> {
    match snapshot.get(
        &BUS_MESSAGES_BY_IDEMPOTENCY,
        &RecordKey::new().text(sender_id).text(idempotency_key),
    )? {
        Some(index) => message_by_seq(snapshot, index.value),
        None => Ok(None),
    }
}

fn get_delivery(snapshot: &Snapshot, id: &str) -> Result<Option<Record<StoredBusDeliveryRow>>> {
    snapshot.get(&BUS_DELIVERIES, &delivery_key(id))
}

fn deliveries_from_index(
    snapshot: &Snapshot,
    index: Vec<(RecordKey, Record<String>)>,
) -> Result<Vec<Record<StoredBusDeliveryRow>>> {
    index
        .into_iter()
        .map(|(_, entry)| {
            get_delivery(snapshot, &entry.value)?.ok_or_else(|| bus_storage_error(DANGLING_INDEX))
        })
        .collect()
}

fn message_deliveries(
    snapshot: &Snapshot,
    message_id: &str,
) -> Result<Vec<Record<StoredBusDeliveryRow>>> {
    deliveries_from_index(
        snapshot,
        snapshot.scan_prefix(&BUS_DELIVERIES_BY_MESSAGE, &RecordKey::new().text(message_id))?,
    )
}

fn recipient_deliveries(
    snapshot: &Snapshot,
    recipient_id: &str,
) -> Result<Vec<Record<StoredBusDeliveryRow>>> {
    deliveries_from_index(
        snapshot,
        snapshot.scan_prefix(
            &BUS_DELIVERIES_BY_RECIPIENT_STATE,
            &RecordKey::new().text(recipient_id),
        )?,
    )
}

fn deliveries_in_state(
    snapshot: &Snapshot,
    recipient_id: &str,
    state: &str,
) -> Result<Vec<Record<StoredBusDeliveryRow>>> {
    deliveries_from_index(
        snapshot,
        snapshot.scan_prefix(
            &BUS_DELIVERIES_BY_RECIPIENT_STATE,
            &RecordKey::new().text(recipient_id).text(state),
        )?,
    )
}

fn restage_index(
    writes: &mut WriteSet,
    keyspace: &Keyspace<String>,
    old: Option<RecordKey>,
    new: Option<RecordKey>,
    id: &str,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if let Some(key) = old {
        writes.delete(keyspace, &key)?;
    }
    if let Some(key) = new {
        writes.put(keyspace, &key, &id.to_owned())?;
    }
    Ok(())
}

struct DeliveryChange {
    original: Option<Record<StoredBusDeliveryRow>>,
    current: Option<StoredBusDeliveryRow>,
}

struct Tx<'a> {
    snapshot: &'a Snapshot,
    writes: WriteSet,
    deliveries: BTreeMap<String, DeliveryChange>,
    clock: Option<(RecordVersion, StoredBusClockState)>,
}

impl<'a> Tx<'a> {
    fn new(snapshot: &'a Snapshot) -> Self {
        Self { snapshot, writes: WriteSet::new(), deliveries: BTreeMap::new(), clock: None }
    }

    fn clock_only(
        snapshot: &'a Snapshot,
        clock: Option<(RecordVersion, StoredBusClockState)>,
    ) -> Self {
        Self { snapshot, writes: WriteSet::new(), deliveries: BTreeMap::new(), clock }
    }

    fn clock(&mut self) -> Result<&mut StoredBusClockState> {
        if self.clock.is_none() {
            self.clock = Some(load_clock(self.snapshot)?);
        }
        match self.clock.as_mut() {
            Some((_, state)) => Ok(state),
            None => Err(bus_storage_error(DANGLING_INDEX)),
        }
    }

    fn advance_clock(&mut self, now_ms: i64) -> Result<()> {
        let clock = self.clock()?;
        if now_ms < clock.last_seen_ms {
            return Err(rejection(AgentBusRejection::ClockRegression));
        }
        clock.last_seen_ms = now_ms;
        Ok(())
    }

    fn next_seq(&mut self) -> Result<i64> {
        let clock = self.clock()?;
        clock.last_seq =
            clock.last_seq.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        Ok(clock.last_seq)
    }

    fn delivery(&self, id: &str) -> Result<Option<StoredBusDeliveryRow>> {
        match self.deliveries.get(id) {
            Some(change) => Ok(change.current.clone()),
            None => Ok(get_delivery(self.snapshot, id)?.map(|record| record.value)),
        }
    }

    fn put_delivery(&mut self, row: StoredBusDeliveryRow) -> Result<()> {
        match self.deliveries.get_mut(&row.id) {
            Some(change) => change.current = Some(row),
            None => {
                let original = get_delivery(self.snapshot, &row.id)?;
                self.deliveries
                    .insert(row.id.clone(), DeliveryChange { original, current: Some(row) });
            }
        }
        Ok(())
    }

    fn remove_delivery(&mut self, id: &str) -> Result<()> {
        match self.deliveries.get_mut(id) {
            Some(change) => change.current = None,
            None => {
                let original = get_delivery(self.snapshot, id)?;
                self.deliveries.insert(id.to_owned(), DeliveryChange { original, current: None });
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<WriteSet> {
        let Tx { mut writes, deliveries, clock, .. } = self;
        for (id, change) in deliveries {
            let key = delivery_key(&id);
            match (change.original, change.current) {
                (None, None) => {}
                (None, Some(current)) => {
                    writes.put_if(&BUS_DELIVERIES, &key, RecordVersion::ABSENT, &current)?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_MESSAGE,
                        None,
                        Some(message_delivery_key(&current)),
                        &id,
                    )?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_RECIPIENT_STATE,
                        None,
                        Some(recipient_state_key(&current)),
                        &id,
                    )?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_LEASE_EXPIRY,
                        None,
                        lease_expiry_key(&current),
                        &id,
                    )?;
                }
                (Some(original), Some(current)) => {
                    writes.put_if(&BUS_DELIVERIES, &key, original.version, &current)?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_RECIPIENT_STATE,
                        Some(recipient_state_key(&original.value)),
                        Some(recipient_state_key(&current)),
                        &id,
                    )?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_LEASE_EXPIRY,
                        lease_expiry_key(&original.value),
                        lease_expiry_key(&current),
                        &id,
                    )?;
                }
                (Some(original), None) => {
                    writes.delete_if(&BUS_DELIVERIES, &key, original.version)?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_MESSAGE,
                        Some(message_delivery_key(&original.value)),
                        None,
                        &id,
                    )?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_RECIPIENT_STATE,
                        Some(recipient_state_key(&original.value)),
                        None,
                        &id,
                    )?;
                    restage_index(
                        &mut writes,
                        &BUS_DELIVERIES_BY_LEASE_EXPIRY,
                        lease_expiry_key(&original.value),
                        None,
                        &id,
                    )?;
                }
            }
        }
        if let Some((version, state)) = clock {
            writes.put_if(&BUS_CLOCK_STATE, &RecordKey::new(), version, &state)?;
        }
        Ok(writes)
    }
}

fn stage_new_principal(writes: &mut WriteSet, principal: &StoredBusPrincipal) -> Result<()> {
    writes.put_if(
        &BUS_PRINCIPALS,
        &principal_key(&principal.id),
        RecordVersion::ABSENT,
        principal,
    )?;
    if let Some(run_id) = &principal.run_id {
        writes.put(
            &BUS_PRINCIPALS_BY_RUN,
            &RecordKey::new().text(run_id).text(&principal.id),
            &principal.id,
        )?;
    }
    Ok(())
}

fn stage_mailbox_if_absent(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    principal_id: &str,
    changed_at_ms: i64,
) -> Result<()> {
    if get_mailbox(snapshot, principal_id)?.is_none() {
        writes.put_if(
            &BUS_MAILBOXES,
            &principal_key(principal_id),
            RecordVersion::ABSENT,
            &accepting_mailbox(principal_id, changed_at_ms),
        )?;
    }
    Ok(())
}

fn clock_transaction<T>(
    durable: &DurableEngine,
    now_ms: i64,
    mut action: impl FnMut(&mut Tx<'_>) -> Result<T>,
) -> Result<T> {
    durable.commit_optimistic(|snapshot| {
        let mut tx = Tx::new(snapshot);
        tx.advance_clock(now_ms)?;
        let advanced = tx.clock.clone();
        match action(&mut tx) {
            Ok(value) => Ok((tx.finish()?, Ok(value))),
            Err(error) => Ok((Tx::clock_only(snapshot, advanced).finish()?, Err(error))),
        }
    })?
}

pub(crate) fn register_human(durable: &DurableEngine, human_id: &str, now_ms: i64) -> Result<()> {
    durable.update(|snapshot, writes| {
        match get_principal(snapshot, human_id)? {
            Some(record) => {
                if record.value.kind != HUMAN_KIND || record.value.retired_at_ms.is_some() {
                    return Err(grant_denied());
                }
            }
            None => {
                stage_new_principal(writes, &new_principal(human_id, HUMAN_KIND, now_ms))?;
            }
        }
        stage_mailbox_if_absent(snapshot, writes, human_id, now_ms)
    })
}

pub(crate) fn open_note_thread(
    durable: &DurableEngine,
    thread_id: &str,
    now_ms: i64,
) -> Result<()> {
    let key = principal_key(thread_id);
    durable.update(|snapshot, writes| {
        if snapshot.get(&BUS_THREADS, &key)?.is_none() {
            let thread = StoredBusThread {
                id: thread_id.to_owned(),
                kind: NOTE_THREAD_KIND.to_owned(),
                repository_id: None,
                review_ref: None,
                created_at_ms: now_ms,
                closed_at_ms: None,
            };
            writes.put_if(&BUS_THREADS, &key, RecordVersion::ABSENT, &thread)?;
        }
        Ok(())
    })
}

pub(crate) fn review_bridge(
    durable: &DurableEngine,
    human_id: &str,
    review_ref: &str,
    now_ms: i64,
) -> Result<(String, String)> {
    if review_ref.is_empty()
        || review_ref.len() > REVIEW_REFERENCE_MAX_BYTES
        || review_ref.chars().any(char::is_control)
    {
        require_human(&durable.snapshot()?, human_id)?;
        return Err(invalid_reference());
    }
    let digest = format!("{:x}", Sha256::digest(review_ref.as_bytes()));
    let principal_id = format!("{REVIEW_PRINCIPAL_PREFIX}{digest}");
    let thread_id = format!("{REVIEW_THREAD_PREFIX}{digest}");
    durable.update(|snapshot, writes| {
        require_human(snapshot, human_id)?;
        let principal = match get_principal(snapshot, &principal_id)? {
            Some(record) => record.value,
            None => {
                let principal = new_principal(&principal_id, REVIEW_THREAD_KIND, now_ms);
                stage_new_principal(writes, &principal)?;
                principal
            }
        };
        stage_mailbox_if_absent(snapshot, writes, &principal_id, now_ms)?;
        let thread_record = snapshot.get(&BUS_THREADS, &principal_key(&thread_id))?;
        let thread = match thread_record {
            Some(record) => record.value,
            None => {
                let thread = StoredBusThread {
                    id: thread_id.clone(),
                    kind: REVIEW_KIND.to_owned(),
                    repository_id: None,
                    review_ref: Some(review_ref.to_owned()),
                    created_at_ms: now_ms,
                    closed_at_ms: None,
                };
                writes.put_if(
                    &BUS_THREADS,
                    &principal_key(&thread_id),
                    RecordVersion::ABSENT,
                    &thread,
                )?;
                thread
            }
        };
        let grant_key = grant_key(&principal_id, human_id, THREAD_SCOPE, &thread_id);
        if snapshot.get(&BUS_GRANTS, &grant_key)?.is_none() {
            writes.put_if(
                &BUS_GRANTS,
                &grant_key,
                RecordVersion::ABSENT,
                &StoredBusGrant {
                    sender_id: principal_id.clone(),
                    recipient_id: human_id.to_owned(),
                    scope_kind: THREAD_SCOPE.to_owned(),
                    scope_id: thread_id.clone(),
                    expires_at_ms: None,
                },
            )?;
        }
        let principal_valid =
            principal.kind == REVIEW_THREAD_KIND && principal.retired_at_ms.is_none();
        let thread_valid = thread.kind == REVIEW_KIND
            && thread.review_ref.as_deref() == Some(review_ref)
            && thread.closed_at_ms.is_none();
        if !principal_valid || !thread_valid {
            return Err(invalid_reference());
        }
        Ok((principal_id.clone(), thread_id.clone()))
    })
}

fn grant_key(sender_id: &str, recipient_id: &str, scope_kind: &str, scope_id: &str) -> RecordKey {
    RecordKey::new().text(sender_id).text(recipient_id).text(scope_kind).text(scope_id)
}

pub(crate) fn mailbox_mode(durable: &DurableEngine, human_id: &str) -> Result<String> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    get_mailbox(&snapshot, human_id)?
        .map(|record| record.value.mode)
        .ok_or(rejection(AgentBusRejection::StorageUnavailable))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusMailbox {
    pub principal_id: String,
    pub kind: String,
    pub mode: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusMailboxRevision {
    pub principal_id: String,
    pub revision: i64,
}

fn run_mailbox_rows(
    snapshot: &Snapshot,
    run_id: &str,
) -> Result<Vec<(StoredBusPrincipal, StoredBusMailboxRow)>> {
    let Some(run) = get_run(snapshot, run_id)? else { return Ok(Vec::new()) };
    if is_terminal_run(&run) {
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    for record in run_principals(snapshot, run_id)? {
        let principal = record.value;
        if principal.retired_at_ms.is_some() || !belongs_to_run(&principal, &run) {
            continue;
        }
        if let Some(mailbox) = get_mailbox(snapshot, &principal.id)? {
            rows.push((principal, mailbox.value));
        }
    }
    Ok(rows)
}

pub(crate) fn run_mailbox_revisions(
    durable: &DurableEngine,
    run_id: &str,
) -> Result<Vec<StoredBusMailboxRevision>> {
    let mut rows = run_mailbox_rows(&durable.snapshot()?, run_id)?;
    rows.sort_by(|left, right| left.0.id.cmp(&right.0.id));
    Ok(rows
        .into_iter()
        .map(|(principal, mailbox)| StoredBusMailboxRevision {
            principal_id: principal.id,
            revision: mailbox.revision,
        })
        .collect())
}

pub(crate) fn run_mailboxes(
    durable: &DurableEngine,
    human_id: &str,
    run_id: &str,
) -> Result<Vec<StoredBusMailbox>> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    let mut rows = run_mailbox_rows(&snapshot, run_id)?;
    rows.sort_by(|left, right| (&left.0.kind, &left.0.id).cmp(&(&right.0.kind, &right.0.id)));
    Ok(rows
        .into_iter()
        .map(|(principal, mailbox)| StoredBusMailbox {
            principal_id: principal.id,
            kind: principal.kind,
            mode: mailbox.mode,
            revision: mailbox.revision,
        })
        .collect())
}

struct PrincipalEntry {
    version: RecordVersion,
    principal: StoredBusPrincipal,
    dirty: bool,
}

fn refused_delivery(mut row: StoredBusDeliveryRow) -> StoredBusDeliveryRow {
    row.state = STATE_REFUSED.to_owned();
    row.refusal_reason = Some(RETIRED_RECIPIENT_REASON.to_owned());
    row.lease_owner = None;
    row.lease_fence = None;
    row.claimed_at_ms = None;
    row.leased_until_ms = None;
    row
}

pub(crate) fn stage_run(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run: &StoredAgentRun,
) -> Result<()> {
    let key = run_key(&run.run_id);
    let previous = snapshot.get(&AGENT_RUNS, &key)?;
    let previous_session =
        previous.as_ref().and_then(|record| record.value.resume_session_id.clone());
    let version = previous.map_or(RecordVersion::ABSENT, |record| record.version);
    writes.put_if(&AGENT_RUNS, &key, version, run)?;
    writes.put(
        &AGENT_RUNS_BY_GROUP,
        &RecordKey::new().text(&run.run_group_id).text(&run.run_id),
        &(),
    )?;
    if previous_session != run.resume_session_id {
        if let Some(session) = &previous_session {
            writes.delete(
                &AGENT_RUNS_BY_SESSION,
                &RecordKey::new().text(session).text(&run.run_id),
            )?;
        }
        if let Some(session) = &run.resume_session_id {
            writes.put(
                &AGENT_RUNS_BY_SESSION,
                &RecordKey::new().text(session).text(&run.run_id),
                &(),
            )?;
        }
    }
    Ok(())
}

pub(crate) fn sync_agent_run(
    durable: &DurableEngine,
    run: &StoredAgentRun,
    previous_session: Option<&str>,
) -> Result<()> {
    let run_id = run.run_id.as_str();
    let next_session = run.resume_session_id.as_deref();
    let terminal = is_terminal_run(run);
    let now_ms = run.updated_at_ms;
    durable.commit_optimistic(|snapshot| {
        let mut tx = Tx::new(snapshot);
        stage_run(snapshot, &mut tx.writes, run)?;
        let mut entries: BTreeMap<String, PrincipalEntry> = run_principals(snapshot, run_id)?
            .into_iter()
            .map(|record| {
                (
                    record.value.id.clone(),
                    PrincipalEntry {
                        version: record.version,
                        principal: record.value,
                        dirty: false,
                    },
                )
            })
            .collect();
        let mut mailboxes: Vec<StoredBusMailboxRow> = Vec::new();
        if previous_session != next_session || terminal {
            let recipients: Vec<String> = entries
                .values()
                .filter(|entry| {
                    entry.principal.retired_at_ms.is_none()
                        && (entry.principal.kind == AGENT_SESSION_KIND
                            || (entry.principal.kind == AGENT_RUN_KIND && terminal))
                })
                .map(|entry| entry.principal.id.clone())
                .collect();
            for recipient in recipients {
                for state in [STATE_PENDING, STATE_HELD, STATE_LEASED] {
                    for record in deliveries_in_state(snapshot, &recipient, state)? {
                        tx.put_delivery(refused_delivery(record.value))?;
                    }
                }
            }
        }
        if previous_session != next_session {
            retire_run_principals(&mut entries, AGENT_SESSION_KIND, now_ms);
            if let Some(session_id) = next_session {
                let principal_id = format!("{SESSION_PRINCIPAL_PREFIX}{}", new_id()?);
                let mut principal = new_principal(&principal_id, AGENT_SESSION_KIND, now_ms);
                principal.run_id = Some(run_id.to_owned());
                principal.session_id = Some(session_id.to_owned());
                principal.repository_id = Some(run.repository_id.clone());
                mailboxes.push(accepting_mailbox(&principal_id, now_ms));
                entries.insert(
                    principal_id,
                    PrincipalEntry { version: RecordVersion::ABSENT, principal, dirty: true },
                );
            }
        }
        if terminal {
            retire_run_principals(&mut entries, AGENT_RUN_KIND, now_ms);
            retire_run_principals(&mut entries, AGENT_SESSION_KIND, now_ms);
        }
        for entry in entries.into_values().filter(|entry| entry.dirty) {
            if entry.version == RecordVersion::ABSENT {
                stage_new_principal(&mut tx.writes, &entry.principal)?;
            } else {
                tx.writes.put_if(
                    &BUS_PRINCIPALS,
                    &principal_key(&entry.principal.id),
                    entry.version,
                    &entry.principal,
                )?;
            }
        }
        for mailbox in mailboxes {
            tx.writes.put_if(
                &BUS_MAILBOXES,
                &principal_key(&mailbox.principal_id),
                RecordVersion::ABSENT,
                &mailbox,
            )?;
        }
        Ok((tx.finish()?, ()))
    })
}

pub(crate) fn stage_forget_run(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    run_id: &str,
    now_ms: i64,
) -> Result<()> {
    for record in run_principals(snapshot, run_id)? {
        let mut principal = record.value;
        writes
            .delete(&BUS_PRINCIPALS_BY_RUN, &RecordKey::new().text(run_id).text(&principal.id))?;
        principal.run_id = None;
        principal.retired_at_ms = Some(now_ms);
        writes.put_if(
            &BUS_PRINCIPALS,
            &principal_key(&principal.id),
            record.version,
            &principal,
        )?;
    }
    for (key, _) in snapshot.scan_prefix(&AGENT_RUN_INBOX_WAKES, &RecordKey::new().text(run_id))? {
        writes.delete(&AGENT_RUN_INBOX_WAKES, &key)?;
    }
    if let Some(record) = snapshot.get(&AGENT_RUNS, &run_key(run_id))? {
        let run = record.value;
        writes.delete(&AGENT_RUNS, &run_key(run_id))?;
        writes
            .delete(&AGENT_RUNS_BY_GROUP, &RecordKey::new().text(&run.run_group_id).text(run_id))?;
        if let Some(session) = &run.resume_session_id {
            writes.delete(&AGENT_RUNS_BY_SESSION, &RecordKey::new().text(session).text(run_id))?;
        }
        stage_event_clock(snapshot, writes)?;
    }
    Ok(())
}

fn run_inbox_key(run_id: &str, delivery_id: &str) -> RecordKey {
    RecordKey::new().text(run_id).text(delivery_id)
}

pub(crate) fn record_run_inbox_wake(
    durable: &DurableEngine,
    wake: StoredAgentRunInboxWake,
) -> Result<()> {
    durable.put(&AGENT_RUN_INBOX_WAKES, &run_inbox_key(&wake.run_id, &wake.delivery_id), &wake)
}

pub(crate) fn pending_run_inbox_wake(
    durable: &DurableEngine,
    run_id: &str,
    revision: i64,
) -> Result<Option<String>> {
    let snapshot = durable.snapshot()?;
    let Some(run) = get_run(&snapshot, run_id)? else { return Ok(None) };
    let mut pending: Vec<(i64, String)> = Vec::new();
    for record in run_principals(&snapshot, run_id)? {
        let principal = record.value;
        if principal.retired_at_ms.is_some() || !belongs_to_run(&principal, &run) {
            continue;
        }
        for delivery in deliveries_in_state(&snapshot, &principal.id, STATE_PENDING)? {
            pending.push((delivery.value.message_seq, delivery.value.id));
        }
    }
    pending.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, delivery_id) in pending {
        let wake = snapshot
            .get(&AGENT_RUN_INBOX_WAKES, &run_inbox_key(run_id, &delivery_id))?
            .map(|record| record.value.wake_revision);
        if wake.is_none_or(|wake_revision| wake_revision == revision) {
            return Ok(Some(delivery_id));
        }
    }
    Ok(None)
}

fn retire_run_principals(entries: &mut BTreeMap<String, PrincipalEntry>, kind: &str, now_ms: i64) {
    for entry in entries.values_mut() {
        if entry.principal.kind == kind && entry.principal.retired_at_ms.is_none() {
            entry.principal.retired_at_ms = Some(now_ms.max(entry.principal.created_at_ms));
            entry.dirty = true;
        }
    }
}

pub(crate) fn ack_gui_delivery(
    durable: &DurableEngine,
    human_id: &str,
    delivery_id: &str,
    claim_generation: u64,
    now_ms: i64,
) -> Result<()> {
    durable.commit_optimistic(|snapshot| {
        require_human(snapshot, human_id)?;
        let generation = i64::try_from(claim_generation).map_err(|_| invalid_reference())?;
        let mut tx = Tx::new(snapshot);
        let mut row = tx.delivery(delivery_id)?.ok_or_else(invalid_reference)?;
        if row.recipient_id != human_id
            || row.state != STATE_PENDING
            || row.claim_generation != generation
        {
            return Err(invalid_reference());
        }
        row.state = STATE_ACKED.to_owned();
        row.acked_at_ms = Some(now_ms);
        tx.put_delivery(row)?;
        Ok((tx.finish()?, ()))
    })
}

fn delivery_message(snapshot: &Snapshot, row: &StoredBusDeliveryRow) -> Result<StoredBusMessage> {
    message_by_id(snapshot, &row.message_id)?
        .filter(|message| row.message_seq >= message.seq)
        .ok_or_else(|| bus_storage_error(DANGLING_INDEX))
}

fn available_message(
    snapshot: &Snapshot,
    row: &StoredBusDeliveryRow,
    deleting: &Option<String>,
) -> Result<StoredBusMessage> {
    let message = delivery_message(snapshot, row)?;
    if is_available(deleting, &message.id) { Ok(message) } else { Err(invalid_reference()) }
}

fn stored_delivery(
    row: &StoredBusDeliveryRow,
    message: StoredBusMessage,
) -> Result<StoredBusDelivery> {
    Ok(StoredBusDelivery {
        delivery_id: row.id.clone(),
        seq: row.message_seq,
        message_id: BusMessageId(message.id),
        thread_id: BusThreadId(message.thread_id),
        sender_id: message.sender_id,
        provenance: parse_provenance(&message.provenance)?,
        kind: parse_kind(&message.kind)?,
        body: message.body,
        sent_at_ms: message.sent_at_ms,
        recipient_id: row.recipient_id.clone(),
        state: row.state.clone(),
        attempts: u32::try_from(row.attempts).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
        claim_generation: u64::try_from(row.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
        leased_until_ms: row.leased_until_ms,
    })
}

pub(crate) fn read_bus_delivery(
    durable: &DurableEngine,
    recipient_id: &str,
    delivery_id: &str,
) -> Result<(StoredBusDelivery, Option<String>)> {
    let snapshot = durable.snapshot()?;
    let row = get_delivery(&snapshot, delivery_id)?
        .map(|record| record.value)
        .filter(|row| row.recipient_id == recipient_id)
        .ok_or_else(invalid_reference)?;
    let message = available_message(&snapshot, &row, &deleting_message(&snapshot)?)?;
    validate_delivery_receipt(&row.state, row.acked_at_ms, READ_OPERATION)?;
    let refusal = row.refusal_reason.clone();
    Ok((stored_delivery(&row, message)?, refusal))
}

fn bus_message(message: StoredBusMessage) -> Result<shared_types::agent_bus::BusMessage> {
    Ok(shared_types::agent_bus::BusMessage {
        seq: message.seq,
        id: BusMessageId(message.id),
        thread_id: BusThreadId(message.thread_id),
        sender: shared_types::agent_bus::BusPrincipalId(message.sender_id),
        provenance: parse_provenance(&message.provenance)?,
        kind: parse_kind(&message.kind)?,
        body: message.body,
        sent_at_ms: message.sent_at_ms,
    })
}

pub(crate) fn sent_bus_message(
    durable: &DurableEngine,
    sender_id: &str,
    message_id: &str,
) -> Result<shared_types::agent_bus::BusMessage> {
    let snapshot = durable.snapshot()?;
    let deleting = deleting_message(&snapshot)?;
    let message = message_by_id(&snapshot, message_id)?
        .filter(|message| message.sender_id == sender_id && is_available(&deleting, &message.id))
        .ok_or_else(invalid_reference)?;
    bus_message(message)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusConversationReceipt {
    pub id: String,
    pub recipient_id: String,
    pub state: String,
    pub acked_at_ms: Option<i64>,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusConversationRow {
    pub message: shared_types::agent_bus::BusMessage,
    pub review_ref: Option<String>,
    pub deliveries: Vec<StoredBusConversationReceipt>,
}

fn human_message_seqs(snapshot: &Snapshot, human_id: &str) -> Result<BTreeSet<i64>> {
    let mut seqs: BTreeSet<i64> = recipient_deliveries(snapshot, human_id)?
        .into_iter()
        .map(|record| delivery_message(snapshot, &record.value).map(|message| message.seq))
        .collect::<Result<_>>()?;
    seqs.extend(prefix_seqs(snapshot, &BUS_MESSAGES_BY_IDEMPOTENCY, human_id)?);
    Ok(seqs)
}

fn prefix_seqs(
    snapshot: &Snapshot,
    index: &Keyspace<i64>,
    owner: &str,
) -> Result<impl Iterator<Item = i64>> {
    Ok(snapshot
        .scan_prefix(index, &RecordKey::new().text(owner))?
        .into_iter()
        .map(|(_, record)| record.value))
}

enum HiddenRow {
    Skip,
    Fail,
}

fn conversation_page(
    snapshot: &Snapshot,
    human_id: &str,
    seqs: impl Iterator<Item = i64>,
    limit: u32,
    hidden: HiddenRow,
) -> Result<Vec<StoredBusConversationRow>> {
    let limit = usize::try_from(limit).map_err(|_| bus_storage_error(INVALID_PAGE_LIMIT))?;
    let deleting = deleting_message(snapshot)?;
    let mut rows = Vec::new();
    for seq in seqs {
        if rows.len() >= limit {
            break;
        }
        if let Some(message) = message_by_seq(snapshot, seq)?
            && is_available(&deleting, &message.id)
        {
            match conversation_row(snapshot, human_id, message)? {
                Some(row) => rows.push(row),
                None if matches!(hidden, HiddenRow::Fail) => {
                    return Err(bus_storage_error(DANGLING_INDEX));
                }
                None => {}
            }
        }
    }
    Ok(rows)
}

pub(crate) fn gui_conversation_page(
    durable: &DurableEngine,
    human_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    let seqs = human_message_seqs(&snapshot, human_id)?;
    conversation_page(
        &snapshot,
        human_id,
        seqs.into_iter().filter(|seq| *seq > after_seq),
        limit,
        HiddenRow::Fail,
    )
}

pub(crate) fn gui_recent_conversation_page(
    durable: &DurableEngine,
    human_id: &str,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    let seqs = human_message_seqs(&snapshot, human_id)?;
    conversation_page(&snapshot, human_id, seqs.into_iter().rev(), limit, HiddenRow::Fail)
}

pub(crate) fn gui_run_conversation_page(
    durable: &DurableEngine,
    human_id: &str,
    thread_id: &str,
    run_id: &str,
    before_seq: Option<i64>,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    let mut seqs: BTreeSet<i64> =
        prefix_seqs(&snapshot, &BUS_MESSAGES_BY_THREAD, thread_id)?.collect();
    for principal in run_principals(&snapshot, run_id)? {
        let id = &principal.value.id;
        seqs.extend(prefix_seqs(&snapshot, &BUS_MESSAGES_BY_IDEMPOTENCY, id)?);
        seqs.extend(
            recipient_deliveries(&snapshot, id)?
                .into_iter()
                .map(|delivery| {
                    delivery_message(&snapshot, &delivery.value).map(|message| message.seq)
                })
                .collect::<Result<Vec<_>>>()?,
        );
    }
    let older = seqs.into_iter().rev().filter(|seq| before_seq.is_none_or(|before| *seq < before));
    conversation_page(&snapshot, human_id, older, limit, HiddenRow::Skip)
}

fn conversation_row(
    snapshot: &Snapshot,
    human_id: &str,
    message: StoredBusMessage,
) -> Result<Option<StoredBusConversationRow>> {
    let sent_by_human = message.provenance == HUMAN_KIND;
    let mut deliveries: Vec<StoredBusDeliveryRow> = message_deliveries(snapshot, &message.id)?
        .into_iter()
        .map(|record| record.value)
        .filter(|delivery| sent_by_human || delivery.recipient_id == human_id)
        .collect();
    if !sent_by_human && deliveries.is_empty() {
        return Ok(None);
    }
    deliveries.sort_by(|left, right| left.recipient_id.cmp(&right.recipient_id));
    let deliveries = deliveries
        .into_iter()
        .map(|delivery| {
            validate_delivery_receipt(&delivery.state, delivery.acked_at_ms, PAGE_OPERATION)?;
            Ok(StoredBusConversationReceipt {
                id: delivery.id,
                recipient_id: delivery.recipient_id,
                state: delivery.state,
                acked_at_ms: delivery.acked_at_ms,
                refusal_reason: delivery.refusal_reason,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let review_ref = snapshot
        .get(&BUS_THREADS, &principal_key(&message.thread_id))?
        .and_then(|thread| thread.value.review_ref);
    Ok(Some(StoredBusConversationRow { message: bus_message(message)?, review_ref, deliveries }))
}

pub(crate) fn bus_delivery_body_bytes(
    durable: &DurableEngine,
    recipient_id: &str,
    delivery_id: &str,
) -> Result<usize> {
    let snapshot = durable.snapshot()?;
    let row = get_delivery(&snapshot, delivery_id)?
        .map(|record| record.value)
        .filter(|row| row.recipient_id == recipient_id)
        .ok_or_else(invalid_reference)?;
    let message = available_message(&snapshot, &row, &deleting_message(&snapshot)?)?;
    Ok(message.body.len())
}

pub(crate) fn bind_run_principal(
    durable: &DurableEngine,
    run_id: &str,
    fence: u64,
) -> Result<StoredBusRunPrincipal> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    durable.update(|snapshot, writes| {
        let run = get_run(snapshot, run_id)?
            .filter(|run| run.state == RUN_RUNNING && run.lease_fence == Some(fence))
            .ok_or_else(grant_denied)?;
        let owner_instance = run.owner_instance_id.clone().ok_or_else(grant_denied)?;
        let created_at_ms = match get_principal(snapshot, run_id)? {
            None => {
                let mut principal = new_principal(run_id, AGENT_RUN_KIND, run.created_at_ms);
                principal.run_id = Some(run_id.to_owned());
                principal.owner_instance = Some(owner_instance.clone());
                principal.owner_fence = fence;
                stage_new_principal(writes, &principal)?;
                principal.created_at_ms
            }
            Some(record) => {
                if record.value.kind != AGENT_RUN_KIND
                    || record.value.run_id.as_deref() != Some(run_id)
                {
                    return Err(grant_denied());
                }
                let mut principal = record.value;
                principal.owner_instance = Some(owner_instance.clone());
                principal.owner_fence = fence;
                principal.retired_at_ms = None;
                writes.put_if(
                    &BUS_PRINCIPALS,
                    &principal_key(run_id),
                    record.version,
                    &principal,
                )?;
                principal.created_at_ms
            }
        };
        stage_mailbox_if_absent(snapshot, writes, run_id, created_at_ms)?;
        for record in run_principals(snapshot, run_id)? {
            let mut principal = record.value;
            if principal.kind == AGENT_SESSION_KIND
                && principal.retired_at_ms.is_none()
                && principal.session_id.is_some()
                && principal.session_id == run.resume_session_id
            {
                principal.owner_instance = Some(owner_instance.clone());
                principal.owner_fence = fence;
                writes.put_if(
                    &BUS_PRINCIPALS,
                    &principal_key(&principal.id),
                    record.version,
                    &principal,
                )?;
            }
        }
        Ok(StoredBusRunPrincipal { principal_id: run_id.to_owned(), owner_instance })
    })
}

fn message_record(snapshot: &Snapshot, seq: i64) -> Result<Option<Record<StoredBusMessage>>> {
    snapshot.get(&BUS_MESSAGES, &message_key(seq))
}

fn message_record_by_id(snapshot: &Snapshot, id: &str) -> Result<Option<Record<StoredBusMessage>>> {
    match snapshot.get(&BUS_MESSAGES_BY_ID, &RecordKey::new().text(id))? {
        Some(index) => message_record(snapshot, index.value),
        None => Ok(None),
    }
}

fn stage_message(writes: &mut WriteSet, message: &StoredBusMessage) -> Result<()> {
    writes.put_if(&BUS_MESSAGES, &message_key(message.seq), RecordVersion::ABSENT, message)?;
    writes.put(&BUS_MESSAGES_BY_ID, &RecordKey::new().text(&message.id), &message.seq)?;
    writes.put(
        &BUS_MESSAGES_BY_IDEMPOTENCY,
        &RecordKey::new().text(&message.sender_id).text(&message.idempotency_key),
        &message.seq,
    )?;
    writes.put(
        &BUS_MESSAGES_BY_SENT_AT,
        &RecordKey::new().i64(message.sent_at_ms).i64(message.seq),
        &message.seq,
    )?;
    writes.put(
        &BUS_MESSAGES_BY_THREAD,
        &RecordKey::new().text(&message.thread_id).i64(message.seq),
        &message.seq,
    )?;
    if let Some(parent) = &message.parent_message_id {
        writes.put(
            &BUS_MESSAGES_BY_PARENT,
            &RecordKey::new().text(parent).i64(message.seq),
            &(),
        )?;
    }
    Ok(())
}

fn stage_message_delete(writes: &mut WriteSet, record: &Record<StoredBusMessage>) -> Result<()> {
    let message = &record.value;
    writes.delete_if(&BUS_MESSAGES, &message_key(message.seq), record.version)?;
    writes.delete(&BUS_MESSAGES_BY_ID, &RecordKey::new().text(&message.id))?;
    writes.delete(
        &BUS_MESSAGES_BY_IDEMPOTENCY,
        &RecordKey::new().text(&message.sender_id).text(&message.idempotency_key),
    )?;
    writes.delete(
        &BUS_MESSAGES_BY_SENT_AT,
        &RecordKey::new().i64(message.sent_at_ms).i64(message.seq),
    )?;
    writes.delete(
        &BUS_MESSAGES_BY_THREAD,
        &RecordKey::new().text(&message.thread_id).i64(message.seq),
    )?;
    if let Some(parent) = &message.parent_message_id {
        writes.delete(&BUS_MESSAGES_BY_PARENT, &RecordKey::new().text(parent).i64(message.seq))?;
    }
    Ok(())
}

fn receipts_from_rows(mut rows: Vec<StoredBusDeliveryRow>) -> Result<Vec<StoredBusRefusalReceipt>> {
    rows.retain(|row| row.state == STATE_REFUSED);
    rows.sort_by(|left, right| left.recipient_id.cmp(&right.recipient_id));
    rows.into_iter()
        .map(|row| {
            let kind = match row.refusal_reason.as_deref() {
                Some(MAILBOX_REFUSAL_REASON) => StoredBusRefusalKind::MailboxRefused,
                Some(RETIRED_RECIPIENT_REASON) => StoredBusRefusalKind::RecipientRetired,
                _ => return Err(bus_storage_error("unrecognized bus refusal reason")),
            };
            Ok(StoredBusRefusalReceipt { recipient: row.recipient_id, kind })
        })
        .collect()
}

fn refusal_receipts(snapshot: &Snapshot, message_id: &str) -> Result<Vec<StoredBusRefusalReceipt>> {
    receipts_from_rows(
        message_deliveries(snapshot, message_id)?.into_iter().map(|record| record.value).collect(),
    )
}

fn to_u32(value: i64) -> Result<u32> {
    u32::try_from(value).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))
}

fn to_i64(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))
}

pub(crate) fn send_context(
    snapshot: &Snapshot,
    request: &StoredBusSendRequest,
) -> Result<StoredBusSendContext> {
    send_context_loading(snapshot, request, false)
}

fn send_context_loading(
    snapshot: &Snapshot,
    request: &StoredBusSendRequest,
    load_recipients: bool,
) -> Result<StoredBusSendContext> {
    let StoredBusSendRequest {
        sender_id,
        thread_id,
        recipient_ids,
        parent_id,
        idempotency_key,
        window_start_ms,
        now_ms,
    } = request;
    let sender = live_principal(snapshot, sender_id)?
        .ok_or(rejection(AgentBusRejection::UnknownPrincipal))?
        .value;
    let sender_run_group = principal_run(snapshot, &sender)?.map(|run| run.run_group_id);
    let thread = snapshot
        .get(&BUS_THREADS, &principal_key(thread_id))?
        .map(|record| record.value)
        .filter(|thread| thread.closed_at_ms.is_none())
        .ok_or(rejection(AgentBusRejection::UnknownThread))?;
    let deleting = deleting_message(snapshot)?;
    let parent_hops = match parent_id.as_deref() {
        Some(parent_id) => {
            if !is_available(&deleting, parent_id) {
                return Err(invalid_reference());
            }
            let parent = message_by_id(snapshot, parent_id)?
                .filter(|message| message.thread_id == *thread_id)
                .ok_or_else(invalid_reference)?;
            Some(to_u32(parent.hop_count)?)
        }
        None => None,
    };
    let mut recent_sends = 0_u32;
    for seq in prefix_seqs(snapshot, &BUS_MESSAGES_BY_IDEMPOTENCY, sender_id)? {
        let message =
            message_by_seq(snapshot, seq)?.ok_or_else(|| bus_storage_error(DANGLING_INDEX))?;
        if message.sent_at_ms >= *window_start_ms && message.sent_at_ms <= *now_ms {
            recent_sends =
                recent_sends.checked_add(1).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        }
    }
    let existing = match message_by_idempotency(snapshot, sender_id, idempotency_key)? {
        Some(message) => {
            if !is_available(&deleting, &message.id) {
                return Err(invalid_reference());
            }
            let mut recipients: Vec<String> = message_deliveries(snapshot, &message.id)?
                .into_iter()
                .map(|record| record.value.recipient_id)
                .collect();
            recipients.sort();
            Some(StoredBusExisting {
                outcome: StoredBusSendOutcome {
                    refusals: refusal_receipts(snapshot, &message.id)?,
                    message_id: BusMessageId(message.id),
                    seq: message.seq,
                    duplicate: true,
                },
                thread_id: message.thread_id,
                kind: parse_kind(&message.kind)?,
                body: message.body,
                parent_message_id: message.parent_message_id,
                recipient_ids: recipients,
            })
        }
        None => None,
    };
    if existing.is_some() && !load_recipients {
        return Ok(StoredBusSendContext {
            sender_kind: sender.kind,
            sender_run_group,
            thread_kind: thread.kind,
            parent_hops,
            recent_sends,
            existing,
            recipients: Vec::new(),
        });
    }
    let mut recipients = Vec::with_capacity(recipient_ids.len());
    for recipient_id in recipient_ids {
        let recipient = live_principal(snapshot, recipient_id)?
            .ok_or(rejection(AgentBusRejection::UnknownPrincipal))?
            .value;
        let run = principal_run(snapshot, &recipient)?;
        let run_group_id = run.as_ref().map(|run| run.run_group_id.clone());
        let mailbox = get_mailbox(snapshot, recipient_id)?.map(|record| record.value);
        let mut queued = 0_u32;
        for state in [STATE_PENDING, STATE_HELD, STATE_LEASED] {
            let count = u32::try_from(deliveries_in_state(snapshot, recipient_id, state)?.len())
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
            queued =
                queued.checked_add(count).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        }
        let grants = snapshot
            .scan_prefix(&BUS_GRANTS, &RecordKey::new().text(sender_id).text(recipient_id))?;
        let repository_id =
            recipient.repository_id.as_ref().or(run.as_ref().map(|run| &run.repository_id));
        let granted = grants
            .iter()
            .map(|(_, record)| &record.value)
            .filter(|grant| grant.expires_at_ms.is_none_or(|expires| expires > *now_ms))
            .any(|grant| match grant.scope_kind.as_str() {
                HUMAN_KIND => sender.kind == HUMAN_KIND,
                THREAD_SCOPE => grant.scope_id == *thread_id,
                REPOSITORY_SCOPE => {
                    thread.repository_id.as_ref() == Some(&grant.scope_id)
                        && repository_id == Some(&grant.scope_id)
                }
                RUN_GROUP_SCOPE => {
                    sender_run_group.as_ref() == Some(&grant.scope_id)
                        && run_group_id.as_ref() == Some(&grant.scope_id)
                }
                _ => false,
            });
        recipients.push(StoredBusRecipientContext {
            principal_id: recipient_id.clone(),
            kind: recipient.kind,
            run_group: run_group_id,
            mailbox_mode: mailbox.as_ref().map(|mailbox| mailbox.mode.clone()),
            pending_cap: mailbox.map(|mailbox| to_u32(mailbox.pending_cap)).transpose()?,
            queued,
            granted,
        });
    }
    Ok(StoredBusSendContext {
        sender_kind: sender.kind,
        sender_run_group,
        thread_kind: thread.kind,
        parent_hops,
        recent_sends,
        existing,
        recipients,
    })
}

pub(crate) fn send_validated<F>(
    durable: &DurableEngine,
    request: &StoredBusSendRequest,
    mut decide: F,
) -> Result<StoredBusSendOutcome>
where
    F: FnMut(StoredBusSendContext) -> Result<StoredBusSendDecision>,
{
    durable.commit_optimistic(|snapshot| {
        let context = send_context(snapshot, request)?;
        match decide(context)? {
            StoredBusSendDecision::Existing(outcome) => Ok((WriteSet::new(), outcome)),
            StoredBusSendDecision::Send(send) => {
                let mut tx = Tx::new(snapshot);
                let outcome = insert_bus_outbox_in(&mut tx, send)?;
                Ok((tx.finish()?, outcome))
            }
        }
    })
}

type ReceivingRun = (String, bool);

pub(crate) fn send_review_validated<F>(
    durable: &DurableEngine,
    human_id: &str,
    request: &StoredBusSendRequest,
    run_ids: &[String],
    mut decide: F,
) -> Result<(StoredBusSendOutcome, Option<ReceivingRun>, bool)>
where
    F: FnMut(StoredBusSendContext) -> Result<StoredBusSendDecision>,
{
    durable.commit_optimistic(|snapshot| {
        require_human(snapshot, human_id)?;
        let sender = live_principal(snapshot, &request.sender_id)?.ok_or_else(invalid_reference)?;
        let thread = snapshot
            .get(&BUS_THREADS, &principal_key(&request.thread_id))?
            .ok_or_else(invalid_reference)?;
        if sender.value.kind != REVIEW_THREAD_KIND || thread.value.kind != REVIEW_KIND {
            return Err(invalid_reference());
        }
        let mut context = send_context_loading(snapshot, request, true)?;
        let existing = context.existing.clone();
        let has_run = existing
            .as_ref()
            .is_some_and(|existing| existing.recipient_ids.iter().any(|id| id != human_id));
        if !has_run {
            for run_id in run_ids {
                for (principal, _) in run_mailbox_rows(snapshot, run_id)? {
                    let candidate = StoredBusSendRequest {
                        sender_id: request.sender_id.clone(),
                        thread_id: request.thread_id.clone(),
                        recipient_ids: vec![principal.id],
                        parent_id: request.parent_id.clone(),
                        idempotency_key: request.idempotency_key.clone(),
                        window_start_ms: request.window_start_ms,
                        now_ms: request.now_ms,
                    };
                    for mut recipient in
                        send_context_loading(snapshot, &candidate, true)?.recipients
                    {
                        recipient.granted = true;
                        context.recipients.push(recipient);
                    }
                }
            }
        }
        let mut tx = Tx::new(snapshot);
        let (outcome, recipients) = match decide(context)? {
            StoredBusSendDecision::Existing(outcome) => {
                let recipients = message_deliveries(snapshot, &outcome.message_id.0)?
                    .into_iter()
                    .map(|record| (record.value.recipient_id, record.value.state == STATE_HELD))
                    .collect::<Vec<_>>();
                (outcome, recipients)
            }
            StoredBusSendDecision::Send(send) => {
                let recipients = send
                    .recipients
                    .iter()
                    .map(|recipient| {
                        (recipient.principal_id.clone(), recipient.state == STATE_HELD)
                    })
                    .collect::<Vec<_>>();
                for (recipient, _) in &recipients {
                    if recipient == human_id {
                        continue;
                    }
                    tx.writes.put(
                        &BUS_GRANTS,
                        &grant_key(&request.sender_id, recipient, THREAD_SCOPE, &request.thread_id),
                        &StoredBusGrant {
                            sender_id: request.sender_id.clone(),
                            recipient_id: recipient.clone(),
                            scope_kind: THREAD_SCOPE.to_owned(),
                            scope_id: request.thread_id.clone(),
                            expires_at_ms: None,
                        },
                    )?;
                }
                let outcome = match &existing {
                    Some(existing) => extend_review_delivery(&mut tx, existing, send, human_id)?,
                    None => insert_bus_outbox_in(&mut tx, send)?,
                };
                (outcome, recipients)
            }
        };
        let mut receiving_run = None;
        for (recipient, held) in
            recipients.iter().filter(|(recipient, _)| recipient.as_str() != human_id)
        {
            let principal = get_principal(snapshot, recipient)?.ok_or_else(invalid_reference)?;
            receiving_run = Some((principal.value.run_id.ok_or_else(invalid_reference)?, *held));
        }
        let delivered_to_human =
            !outcome.duplicate && recipients.iter().any(|(recipient, _)| recipient == human_id);
        Ok((tx.finish()?, (outcome, receiving_run, delivered_to_human)))
    })
}

fn extend_review_delivery(
    tx: &mut Tx<'_>,
    existing: &StoredBusExisting,
    send: StoredBusSend,
    human_id: &str,
) -> Result<StoredBusSendOutcome> {
    let recipient = send
        .recipients
        .iter()
        .find(|row| row.principal_id != human_id)
        .ok_or_else(invalid_reference)?;
    let record = tx
        .snapshot
        .get(&BUS_MESSAGES, &message_key(existing.outcome.seq))?
        .ok_or_else(invalid_reference)?;
    let message = record.value;
    let seq = tx.next_seq()?;
    tx.put_delivery(StoredBusDeliveryRow {
        id: new_id()?,
        message_id: message.id.clone(),
        message_seq: seq,
        recipient_id: recipient.principal_id.clone(),
        state: recipient.state.clone(),
        attempts: 0,
        claim_generation: 0,
        lease_owner: None,
        lease_fence: None,
        claimed_at_ms: None,
        leased_until_ms: None,
        acked_at_ms: None,
        refusal_reason: recipient.refusal_reason.clone(),
    })?;
    Ok(StoredBusSendOutcome {
        message_id: BusMessageId(message.id),
        seq,
        duplicate: false,
        refusals: existing.outcome.refusals.clone(),
    })
}

pub(crate) fn insert_bus_outbox(
    durable: &DurableEngine,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    durable.commit_optimistic(|snapshot| {
        let mut tx = Tx::new(snapshot);
        let outcome = insert_bus_outbox_in(&mut tx, send.clone())?;
        Ok((tx.finish()?, outcome))
    })
}

fn insert_bus_outbox_in(tx: &mut Tx<'_>, send: StoredBusSend) -> Result<StoredBusSendOutcome> {
    if send.body.len() > BUS_MESSAGE_MAX_BODY_BYTES {
        return Err(rejection(AgentBusRejection::BodyTooLarge));
    }
    let snapshot = tx.snapshot;
    if let Some(parent_message_id) = &send.parent_message_id {
        ensure_bus_message_available(snapshot, &parent_message_id.0)?;
    }
    let body_digest = digest(&send);
    if let Some(message) = message_by_idempotency(snapshot, &send.sender_id, &send.idempotency_key)?
    {
        ensure_bus_message_available(snapshot, &message.id)?;
        if message.thread_id != send.thread_id.0
            || message.kind != message_kind(&send.kind)
            || message.body != send.body
            || message.body_digest != body_digest
            || message.parent_message_id != send.parent_message_id.map(|id| id.0)
        {
            return Err(rejection(AgentBusRejection::DuplicateKeyConflict));
        }
        return Ok(StoredBusSendOutcome {
            refusals: refusal_receipts(snapshot, &message.id)?,
            message_id: BusMessageId(message.id),
            seq: message.seq,
            duplicate: true,
        });
    }
    let seq = tx.next_seq()?;
    stage_message(
        &mut tx.writes,
        &StoredBusMessage {
            seq,
            id: send.id.0.clone(),
            thread_id: send.thread_id.0.clone(),
            sender_id: send.sender_id.clone(),
            provenance: provenance(&send.provenance).to_owned(),
            kind: message_kind(&send.kind).to_owned(),
            body: send.body.clone(),
            body_digest,
            idempotency_key: send.idempotency_key.clone(),
            parent_message_id: send.parent_message_id.as_ref().map(|id| id.0.clone()),
            hop_count: i64::from(send.hop_count),
            sent_at_ms: send.sent_at_ms,
        },
    )?;
    let distinct_recipients: BTreeSet<&str> =
        send.recipients.iter().map(|row| row.principal_id.as_str()).collect();
    let mut rows = Vec::with_capacity(distinct_recipients.len());
    for recipient_id in distinct_recipients {
        if get_principal(snapshot, recipient_id)?.is_none() {
            return Err(rejection(AgentBusRejection::UnknownPrincipal));
        }
        let recipient = send
            .recipients
            .iter()
            .find(|row| row.principal_id == recipient_id)
            .ok_or_else(|| bus_storage_error("recipient disappeared during outbox insert"))?;
        let row = StoredBusDeliveryRow {
            id: new_id()?,
            message_id: send.id.0.clone(),
            message_seq: seq,
            recipient_id: recipient.principal_id.clone(),
            state: recipient.state.clone(),
            attempts: 0,
            claim_generation: 0,
            lease_owner: None,
            lease_fence: None,
            claimed_at_ms: None,
            leased_until_ms: None,
            acked_at_ms: None,
            refusal_reason: recipient.refusal_reason.clone(),
        };
        tx.put_delivery(row.clone())?;
        rows.push(row);
    }
    Ok(StoredBusSendOutcome {
        message_id: send.id,
        seq,
        duplicate: false,
        refusals: receipts_from_rows(rows)?,
    })
}

fn session_bound_to_run(principal: &StoredBusPrincipal, run: &StoredAgentRun) -> bool {
    principal.kind != AGENT_SESSION_KIND
        || (owned_by_running_run(principal, run)
            && principal.session_id.is_some()
            && principal.session_id == run.resume_session_id)
}

fn principal_owns_lease(
    snapshot: &Snapshot,
    recipient_id: &str,
    owner_instance: &str,
    fence: i64,
) -> Result<bool> {
    let Some(record) = live_principal(snapshot, recipient_id)? else { return Ok(false) };
    let principal = record.value;
    if principal.kind == AGENT_SESSION_KIND {
        let bound = match principal_run(snapshot, &principal)? {
            Some(run) => session_bound_to_run(&principal, &run),
            None => false,
        };
        if !bound {
            return Ok(false);
        }
    }
    Ok(principal.owner_instance.as_deref() == Some(owner_instance)
        && principal.owner_fence == fence)
}

fn expiry_candidate(row: &StoredBusDeliveryRow, now_ms: i64) -> bool {
    row.state == STATE_LEASED && row.leased_until_ms.is_some_and(|until| until <= now_ms)
}

pub(crate) fn claim_bus_delivery(
    durable: &DurableEngine,
    claim: StoredBusClaim,
    clock: &dyn BusClock,
) -> Result<Option<StoredBusDelivery>> {
    let now_ms = clock.now_ms()?;
    clock_transaction(durable, now_ms, |tx| {
        if claim.lease_ms == 0 {
            return Err(bus_storage_error(INVALID_TIMESTAMP));
        }
        let lease_ms = to_i64(claim.lease_ms)?;
        let leased_until_ms =
            now_ms.checked_add(lease_ms).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let expected_fence = to_i64(claim.fence)?;
        let snapshot = tx.snapshot;
        if !principal_owns_lease(
            snapshot,
            &claim.recipient_id,
            &claim.owner_instance,
            expected_fence,
        )? {
            return Err(rejection(AgentBusRejection::LeaseLost));
        }
        expire_in_transaction(tx, now_ms)?;
        let deleting = deleting_message(snapshot)?;
        let mut candidate_ids: BTreeSet<String> = BTreeSet::new();
        for state in [STATE_PENDING, STATE_LEASED] {
            for record in deliveries_in_state(snapshot, &claim.recipient_id, state)? {
                candidate_ids.insert(record.value.id);
            }
        }
        for record in recipient_deliveries(snapshot, &claim.recipient_id)? {
            if record.value.state == STATE_PENDING {
                candidate_ids.insert(record.value.id);
            }
        }
        let mut candidates = Vec::new();
        for id in candidate_ids {
            if let Some(row) = tx.delivery(&id)? {
                let claimable = row.state == STATE_PENDING
                    || (expiry_candidate(&row, now_ms)
                        && row.attempts < i64::from(BUS_DELIVERY_MAX_ATTEMPTS));
                let wanted = claim.delivery_id.as_deref().is_none_or(|wanted| wanted == row.id);
                if claimable && wanted {
                    candidates.push(row);
                }
            }
        }
        candidates.sort_by(|left, right| {
            (left.message_seq, &left.id).cmp(&(right.message_seq, &right.id))
        });
        let mut chosen = None;
        for row in candidates {
            let message = delivery_message(snapshot, &row)?;
            if is_available(&deleting, &message.id) {
                chosen = Some((row, message));
                break;
            }
        }
        let Some((mut row, message)) = chosen else { return Ok(None) };
        row.claim_generation = row
            .claim_generation
            .checked_add(ONE)
            .ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        row.attempts =
            row.attempts.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        row.state = STATE_LEASED.to_owned();
        row.lease_owner = Some(claim.owner_instance.clone());
        row.lease_fence = Some(expected_fence);
        row.claimed_at_ms = Some(now_ms);
        row.leased_until_ms = Some(leased_until_ms);
        let delivery = stored_delivery(&row, message)?;
        tx.put_delivery(row)?;
        Ok(Some(delivery))
    })
}

fn leased_delivery(tx: &Tx<'_>, receipt: &StoredBusAck) -> Result<StoredBusDeliveryRow> {
    let fence = to_i64(receipt.fence)?;
    let generation = to_i64(receipt.claim_generation)?;
    let lease_lost = || rejection(AgentBusRejection::LeaseLost);
    let row = tx.delivery(&receipt.delivery_id)?.ok_or_else(lease_lost)?;
    let matches = row.recipient_id == receipt.recipient_id
        && row.state == STATE_LEASED
        && row.lease_owner.as_deref() == Some(receipt.owner_instance.as_str())
        && row.lease_fence == Some(fence)
        && row.claim_generation == generation;
    if !matches
        || !principal_owns_lease(
            tx.snapshot,
            &receipt.recipient_id,
            &receipt.owner_instance,
            fence,
        )?
    {
        return Err(lease_lost());
    }
    Ok(row)
}

fn check_claim_time(stored: &StoredBusDeliveryRow, now_ms: i64) -> Result<()> {
    let (Some(claimed_at_ms), Some(leased_until_ms)) =
        (stored.claimed_at_ms, stored.leased_until_ms)
    else {
        return Err(rejection(AgentBusRejection::ClaimExpired));
    };
    if now_ms < claimed_at_ms || now_ms >= leased_until_ms {
        return Err(rejection(AgentBusRejection::ClaimExpired));
    }
    Ok(())
}

pub(crate) fn ack_bus_delivery(
    durable: &DurableEngine,
    ack: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    clock_transaction(durable, now_ms, |tx| {
        let mut row = leased_delivery(tx, &ack)?;
        check_claim_time(&row, now_ms)?;
        row.state = STATE_ACKED.to_owned();
        row.acked_at_ms = Some(now_ms);
        row.lease_owner = None;
        row.lease_fence = None;
        row.leased_until_ms = None;
        tx.put_delivery(row)
    })
}

pub(crate) fn release_bus_delivery(
    durable: &DurableEngine,
    release: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    clock_transaction(durable, now_ms, |tx| {
        let mut row = leased_delivery(tx, &release)?;
        check_claim_time(&row, now_ms)?;
        row.state = if row.attempts >= i64::from(BUS_DELIVERY_MAX_ATTEMPTS) {
            STATE_DEAD
        } else {
            STATE_PENDING
        }
        .to_owned();
        row.lease_owner = None;
        row.lease_fence = None;
        row.claimed_at_ms = None;
        row.leased_until_ms = None;
        tx.put_delivery(row)
    })
}

fn expire_in_transaction(tx: &mut Tx<'_>, now_ms: i64) -> Result<u32> {
    let bound = RecordKey::new()
        .i64(now_ms.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?);
    let mut dead = Vec::new();
    let mut pending = Vec::new();
    for (key, entry) in
        tx.snapshot.scan_prefix(&BUS_DELIVERIES_BY_LEASE_EXPIRY, &RecordKey::new())?
    {
        if key >= bound {
            break;
        }
        if let Some(row) = tx.delivery(&entry.value)?
            && expiry_candidate(&row, now_ms)
        {
            if row.attempts >= i64::from(BUS_DELIVERY_MAX_ATTEMPTS) {
                dead.push(row);
            } else {
                pending.push(row);
            }
        }
    }
    dead.truncate(BUS_CLAIM_EXPIRY_BATCH_SIZE);
    pending.truncate(BUS_CLAIM_EXPIRY_BATCH_SIZE.saturating_sub(dead.len()));
    let changed = dead.len() + pending.len();
    for (state, rows) in [(STATE_DEAD, dead), (STATE_PENDING, pending)] {
        for mut row in rows {
            row.state = state.to_owned();
            row.lease_owner = None;
            row.lease_fence = None;
            row.leased_until_ms = None;
            tx.put_delivery(row)?;
        }
    }
    u32::try_from(changed).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))
}

fn stored_page_row(
    row: &StoredBusDeliveryRow,
    message: StoredBusMessage,
) -> Result<StoredBusPageRow> {
    validate_delivery_receipt(&row.state, row.acked_at_ms, PAGE_OPERATION)?;
    Ok(StoredBusPageRow {
        delivery_id: row.id.clone(),
        message_id: message.id,
        thread_id: message.thread_id,
        sender_id: message.sender_id,
        kind: parse_kind(&message.kind)?,
        state: row.state.clone(),
        sent_at_ms: message.sent_at_ms,
        seq: row.message_seq,
    })
}

fn page_rows(
    snapshot: &Snapshot,
    mut deliveries: Vec<StoredBusDeliveryRow>,
    after_seq: i64,
    limit: u32,
    distinct_sequences: bool,
) -> Result<Vec<StoredBusPageRow>> {
    let deleting = deleting_message(snapshot)?;
    deliveries.retain(|row| row.message_seq > after_seq);
    deliveries
        .sort_by(|left, right| (left.message_seq, &left.id).cmp(&(right.message_seq, &right.id)));
    let limit = usize::try_from(limit).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let mut rows = Vec::new();
    let mut sequences = BTreeSet::new();
    for delivery in deliveries {
        let message = delivery_message(snapshot, &delivery)?;
        if !is_available(&deleting, &message.id) {
            continue;
        }
        if distinct_sequences {
            sequences.insert(delivery.message_seq);
            if sequences.len() > limit {
                break;
            }
        } else if rows.len() >= limit {
            break;
        }
        rows.push(stored_page_row(&delivery, message)?);
    }
    Ok(rows)
}

fn load_bus_page(
    snapshot: &Snapshot,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
    held_only: bool,
) -> Result<Vec<StoredBusPageRow>> {
    let deliveries = recipient_deliveries(snapshot, recipient_id)?
        .into_iter()
        .map(|record| record.value)
        .filter(|row| {
            if held_only {
                row.state == STATE_HELD
            } else {
                row.state != STATE_HELD || row.recipient_id == GUI_PRINCIPAL_ID
            }
        })
        .collect();
    page_rows(snapshot, deliveries, after_seq, limit, false)
}

pub(crate) fn bus_page(
    durable: &DurableEngine,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    load_bus_page(&durable.snapshot()?, recipient_id, after_seq, limit, false)
}

pub(crate) fn held_bus_page(
    durable: &DurableEngine,
    human_id: &str,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    load_bus_page(&snapshot, recipient_id, after_seq, limit, true)
}

pub(crate) fn held_run_bus_page(
    durable: &DurableEngine,
    human_id: &str,
    run_id: &str,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    let snapshot = durable.snapshot()?;
    require_human(&snapshot, human_id)?;
    require_run_mailbox(&snapshot, run_id, recipient_id)?;
    load_bus_page(&snapshot, recipient_id, after_seq, limit, true)
}

fn require_run_mailbox(snapshot: &Snapshot, run_id: &str, recipient_id: &str) -> Result<()> {
    let principal = live_principal(snapshot, recipient_id)?
        .map(|record| record.value)
        .filter(|principal| principal.run_id.as_deref() == Some(run_id))
        .ok_or_else(grant_denied)?;
    let run = get_run(snapshot, run_id)?
        .filter(|run| !is_terminal_run(run) && belongs_to_run(&principal, run))
        .ok_or_else(grant_denied)?;
    drop(run);
    get_mailbox(snapshot, recipient_id)?.map(|_| ()).ok_or_else(grant_denied)
}

fn run_owned_principals(
    snapshot: &Snapshot,
    run_id: &str,
    owner_instance: &str,
    fence: i64,
) -> Result<Vec<StoredBusPrincipal>> {
    let Some(run) = get_run(snapshot, run_id)? else { return Ok(Vec::new()) };
    if run.state != RUN_RUNNING
        || run.owner_instance_id.as_deref() != Some(owner_instance)
        || run.lease_fence != Some(fence)
    {
        return Ok(Vec::new());
    }
    Ok(run_principals(snapshot, run_id)?
        .into_iter()
        .map(|record| record.value)
        .filter(|principal| {
            principal.retired_at_ms.is_none()
                && belongs_to_run(principal, &run)
                && owned_by_running_run(principal, &run)
        })
        .collect())
}

pub(crate) fn run_bus_page(
    durable: &DurableEngine,
    run_id: &str,
    owner_instance: &str,
    fence: u64,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    let fence = to_i64(fence)?;
    let snapshot = durable.snapshot()?;
    let mut deliveries = Vec::new();
    for principal in run_owned_principals(&snapshot, run_id, owner_instance, fence)? {
        deliveries.extend(
            recipient_deliveries(&snapshot, &principal.id)?
                .into_iter()
                .map(|record| record.value)
                .filter(|row| row.state != STATE_HELD),
        );
    }
    page_rows(&snapshot, deliveries, after_seq, limit, true)
}

pub(crate) fn run_inbox_delivery_recipient(
    durable: &DurableEngine,
    run_id: &str,
    owner_instance: &str,
    fence: u64,
    delivery_id: &str,
) -> Result<String> {
    let fence = to_i64(fence)?;
    let snapshot = durable.snapshot()?;
    let delivery = get_delivery(&snapshot, delivery_id)?
        .map(|record| record.value)
        .ok_or_else(invalid_reference)?;
    let principal = run_owned_principals(&snapshot, run_id, owner_instance, fence)?
        .into_iter()
        .find(|principal| principal.id == delivery.recipient_id)
        .ok_or_else(invalid_reference)?;
    available_message(&snapshot, &delivery, &deleting_message(&snapshot)?)?;
    Ok(principal.id)
}

pub(crate) fn current_session_run_id(
    durable: &DurableEngine,
    recipient_id: &str,
) -> Result<Option<String>> {
    let snapshot = durable.snapshot()?;
    let Some(principal) = live_principal(&snapshot, recipient_id)?.map(|record| record.value)
    else {
        return Ok(None);
    };
    if principal.kind != AGENT_SESSION_KIND || principal.session_id.is_none() {
        return Ok(None);
    }
    Ok(principal_run(&snapshot, &principal)?
        .filter(|run| !is_terminal_run(run) && principal.session_id == run.resume_session_id)
        .map(|run| run.run_id))
}

pub(crate) fn pending_bus_delivery_sequences(
    durable: &DurableEngine,
    recipient_id: &str,
) -> Result<Vec<i64>> {
    let snapshot = durable.snapshot()?;
    let deleting = deleting_message(&snapshot)?;
    let mut recipients = vec![recipient_id.to_owned()];
    if let Some(run) = get_run(&snapshot, recipient_id)? {
        for record in run_principals(&snapshot, recipient_id)? {
            let principal = record.value;
            if principal.kind == AGENT_SESSION_KIND
                && principal.retired_at_ms.is_none()
                && principal.session_id.is_some()
                && principal.session_id == run.resume_session_id
            {
                recipients.push(principal.id);
            }
        }
    }
    let mut sequences = Vec::new();
    for recipient in recipients {
        for record in deliveries_in_state(&snapshot, &recipient, STATE_PENDING)? {
            let message = delivery_message(&snapshot, &record.value)?;
            if is_available(&deleting, &message.id) {
                sequences.push(record.value.message_seq);
            }
        }
    }
    sequences.sort_unstable();
    Ok(sequences)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBusReceiptState {
    pub state: String,
    pub deliveries: i64,
    pub claim_generation: Option<i64>,
    pub claimed_at_ms: Option<i64>,
    pub acked_at_ms: Option<i64>,
}

pub(crate) fn gui_receipt_states(
    durable: &DurableEngine,
    human_id: &str,
) -> Result<Vec<StoredBusReceiptState>> {
    let snapshot = durable.snapshot()?;
    let mut rows: BTreeMap<String, StoredBusDeliveryRow> =
        recipient_deliveries(&snapshot, human_id)?
            .into_iter()
            .map(|record| (record.value.id.clone(), record.value))
            .collect();
    for seq in prefix_seqs(&snapshot, &BUS_MESSAGES_BY_IDEMPOTENCY, human_id)? {
        let message =
            message_by_seq(&snapshot, seq)?.ok_or_else(|| bus_storage_error(DANGLING_INDEX))?;
        for record in message_deliveries(&snapshot, &message.id)? {
            rows.insert(record.value.id.clone(), record.value);
        }
    }
    let mut states: BTreeMap<String, StoredBusReceiptState> = BTreeMap::new();
    for row in rows.into_values() {
        let entry = states.entry(row.state.clone()).or_insert_with(|| StoredBusReceiptState {
            state: row.state.clone(),
            deliveries: 0,
            claim_generation: None,
            claimed_at_ms: None,
            acked_at_ms: None,
        });
        entry.deliveries += ONE;
        entry.claim_generation = entry.claim_generation.max(Some(row.claim_generation));
        entry.claimed_at_ms = entry.claimed_at_ms.max(row.claimed_at_ms);
        entry.acked_at_ms = entry.acked_at_ms.max(row.acked_at_ms);
    }
    Ok(states.into_values().collect())
}

pub(crate) fn release_held_bus_delivery(
    durable: &DurableEngine,
    human_id: &str,
    delivery_id: &str,
    recipient_id: Option<&str>,
    run_id: Option<&str>,
) -> Result<Option<String>> {
    durable.commit_optimistic(|snapshot| {
        require_human(snapshot, human_id)?;
        let recipient_id = match (run_id, recipient_id) {
            (Some(run_id), Some(recipient_id)) => {
                require_run_mailbox(snapshot, run_id, recipient_id)?;
                recipient_id
            }
            (None, None) => human_id,
            _ => return Err(invalid_reference()),
        };
        let mut tx = Tx::new(snapshot);
        let Some(mut row) = tx
            .delivery(delivery_id)?
            .filter(|row| row.state == STATE_HELD && row.recipient_id == recipient_id)
        else {
            return Ok((WriteSet::new(), None));
        };
        row.state = STATE_PENDING.to_owned();
        let recipient = row.recipient_id.clone();
        tx.put_delivery(row)?;
        Ok((tx.finish()?, Some(recipient)))
    })
}

pub(crate) fn set_bus_mailbox_mode(
    durable: &DurableEngine,
    human_id: &str,
    principal_id: &str,
    mode: &str,
    pending_cap: u32,
    changed_at_ms: i64,
) -> Result<()> {
    durable.update(|snapshot, writes| {
        require_human(snapshot, human_id)?;
        live_principal(snapshot, principal_id)?
            .ok_or(rejection(AgentBusRejection::UnknownPrincipal))?;
        let (version, row) = match get_mailbox(snapshot, principal_id)? {
            Some(record) => {
                let mut row = record.value;
                row.revision = row
                    .revision
                    .checked_add(ONE)
                    .ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
                (record.version, row)
            }
            None => (
                RecordVersion::ABSENT,
                StoredBusMailboxRow {
                    principal_id: principal_id.to_owned(),
                    mode: String::new(),
                    pending_cap: 0,
                    changed_at_ms: 0,
                    revision: 0,
                },
            ),
        };
        let row = StoredBusMailboxRow {
            mode: mode.to_owned(),
            pending_cap: i64::from(pending_cap),
            changed_at_ms,
            ..row
        };
        writes.put_if(&BUS_MAILBOXES, &principal_key(principal_id), version, &row)
    })
}

pub(crate) fn set_run_mailbox_mode(
    durable: &DurableEngine,
    human_id: &str,
    run_id: &str,
    principal_id: &str,
    mode: &str,
    changed_at_ms: i64,
) -> Result<()> {
    durable.update(|snapshot, writes| {
        require_human(snapshot, human_id)?;
        require_run_mailbox(snapshot, run_id, principal_id)?;
        let record = get_mailbox(snapshot, principal_id)?.ok_or_else(grant_denied)?;
        let mut row = record.value;
        row.mode = mode.to_owned();
        row.changed_at_ms = changed_at_ms;
        row.revision =
            row.revision.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        writes.put_if(&BUS_MAILBOXES, &principal_key(principal_id), record.version, &row)
    })
}

pub(crate) fn grant_bus_thread(
    durable: &DurableEngine,
    human_id: &str,
    sender_id: &str,
    recipient_id: &str,
    thread_id: &str,
    expires_at_ms: Option<i64>,
) -> Result<()> {
    durable.update(|snapshot, writes| {
        require_human(snapshot, human_id)?;
        if live_principal(snapshot, sender_id)?.is_none()
            || live_principal(snapshot, recipient_id)?.is_none()
        {
            return Err(rejection(AgentBusRejection::UnknownPrincipal));
        }
        snapshot
            .get(&BUS_THREADS, &principal_key(thread_id))?
            .filter(|record| record.value.closed_at_ms.is_none())
            .ok_or(rejection(AgentBusRejection::UnknownThread))?;
        let key = grant_key(sender_id, recipient_id, THREAD_SCOPE, thread_id);
        let version =
            snapshot.get(&BUS_GRANTS, &key)?.map_or(RecordVersion::ABSENT, |record| record.version);
        writes.put_if(
            &BUS_GRANTS,
            &key,
            version,
            &StoredBusGrant {
                sender_id: sender_id.to_owned(),
                recipient_id: recipient_id.to_owned(),
                scope_kind: THREAD_SCOPE.to_owned(),
                scope_id: thread_id.to_owned(),
                expires_at_ms,
            },
        )
    })
}

type Boundary = (i64, i64);

const RETENTION_START: Boundary = (RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ);

struct RetentionCandidate {
    id: String,
    sent_at_ms: i64,
    seq: i64,
}

fn boundary_key(boundary: Boundary) -> RecordKey {
    RecordKey::new().i64(boundary.0).i64(boundary.1)
}

fn retention_cursor_error() -> Error {
    sql_failure(RETENTION_OPERATION, STORE_SUBJECT, INVALID_RETENTION_CURSOR.to_owned())
}

fn cursor_state(
    start: Boundary,
    high_water: Option<Boundary>,
    message_id: Option<&str>,
    receipt_id: Option<&str>,
    phase: Option<&str>,
    eligible: i32,
) -> StoredBusRetentionCursor {
    StoredBusRetentionCursor {
        sent_at_ms: start.0,
        seq: start.1,
        high_water_sent_at_ms: high_water.map(|boundary| boundary.0),
        high_water_seq: high_water.map(|boundary| boundary.1),
        receipt_message_id: message_id.map(str::to_owned),
        receipt_id: receipt_id.map(str::to_owned),
        receipt_phase: phase.map(str::to_owned),
        receipt_eligible: eligible,
    }
}

fn advanced_cursor(end: Boundary, high_water: Boundary) -> StoredBusRetentionCursor {
    if end == high_water {
        cursor_state(RETENTION_START, None, None, None, None, RETENTION_ELIGIBLE)
    } else {
        cursor_state(end, Some(high_water), None, None, None, RETENTION_ELIGIBLE)
    }
}

fn retention_candidates(
    snapshot: &Snapshot,
    cutoff_ms: i64,
    start: Boundary,
    high_water: Boundary,
) -> Result<Vec<RetentionCandidate>> {
    let start_key = boundary_key(start);
    let high_key = boundary_key(high_water);
    let cutoff_key = RecordKey::new().i64(cutoff_ms);
    let limit = usize::try_from(BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD)
        .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let mut candidates = Vec::new();
    for (key, index) in snapshot.scan_prefix(&BUS_MESSAGES_BY_SENT_AT, &RecordKey::new())? {
        if key <= start_key {
            continue;
        }
        if key > high_key || key >= cutoff_key || candidates.len() >= limit {
            break;
        }
        let message = message_by_seq(snapshot, index.value)?
            .ok_or_else(|| bus_storage_error(DANGLING_INDEX))?;
        candidates.push(RetentionCandidate {
            id: message.id,
            sent_at_ms: message.sent_at_ms,
            seq: message.seq,
        });
    }
    Ok(candidates)
}

fn retention_high_water(snapshot: &Snapshot, cutoff_ms: i64) -> Result<Option<Boundary>> {
    let cutoff_key = RecordKey::new().i64(cutoff_ms);
    let last = snapshot
        .scan_prefix(&BUS_MESSAGES_BY_SENT_AT, &RecordKey::new())?
        .into_iter()
        .take_while(|(key, _)| *key < cutoff_key)
        .last();
    match last {
        Some((_, index)) => {
            let message = message_by_seq(snapshot, index.value)?
                .ok_or_else(|| bus_storage_error(DANGLING_INDEX))?;
            Ok(Some((message.sent_at_ms, message.seq)))
        }
        None => Ok(None),
    }
}

fn retention_has_children(snapshot: &Snapshot, message_id: &str) -> Result<bool> {
    Ok(!snapshot
        .scan_prefix(&BUS_MESSAGES_BY_PARENT, &RecordKey::new().text(message_id))?
        .is_empty())
}

fn retention_receipt_eligible(receipt: &StoredBusDeliveryRow, cutoff_ms: i64) -> bool {
    receipt.state == STATE_REFUSED
        || (receipt.state == STATE_ACKED
            && receipt.acked_at_ms.is_some_and(|at_ms| at_ms < cutoff_ms))
}

fn retention_delivery_page(
    snapshot: &Snapshot,
    message_id: &str,
    after_id: Option<&str>,
    limit: u32,
) -> Result<Vec<StoredBusDeliveryRow>> {
    let limit = usize::try_from(limit).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    Ok(message_deliveries(snapshot, message_id)?
        .into_iter()
        .map(|record| record.value)
        .filter(|row| after_id.is_none_or(|after| row.id.as_str() > after))
        .take(limit)
        .collect())
}

fn retention_outcome(deleted: u32, recipients: BTreeSet<String>) -> StoredBusRetentionOutcome {
    StoredBusRetentionOutcome { deleted, recipients: recipients.into_iter().collect() }
}

pub(crate) fn sweep_bus_retention(
    durable: &DurableEngine,
    cutoff_ms: i64,
) -> Result<StoredBusRetentionOutcome> {
    durable.commit_optimistic(|snapshot| {
        let (version, cursor) = load_cursor(snapshot)?;
        let mut tx = Tx::new(snapshot);
        let (next, outcome) = sweep_cursor(&mut tx, cutoff_ms, &cursor)?;
        let mut writes = tx.finish()?;
        if next != cursor {
            writes.put_if(&BUS_RETENTION_CURSOR, &RecordKey::new(), version, &next)?;
        }
        Ok((writes, outcome))
    })
}

fn sweep_cursor(
    tx: &mut Tx<'_>,
    cutoff_ms: i64,
    cursor: &StoredBusRetentionCursor,
) -> Result<(StoredBusRetentionCursor, StoredBusRetentionOutcome)> {
    let snapshot = tx.snapshot;
    if cursor.receipt_phase.is_some() {
        return sweep_large_retention_message(tx, cutoff_ms, cursor);
    }
    if cursor.receipt_message_id.is_some()
        || cursor.receipt_id.is_some()
        || cursor.receipt_eligible != RETENTION_ELIGIBLE
    {
        return Err(retention_cursor_error());
    }
    let unchanged = || Ok((cursor.clone(), retention_outcome(0, BTreeSet::new())));
    let mut start = (cursor.sent_at_ms, cursor.seq);
    let mut high_water = match (cursor.high_water_sent_at_ms, cursor.high_water_seq) {
        (Some(sent_at_ms), Some(seq)) => (sent_at_ms, seq),
        (None, None) => {
            start = RETENTION_START;
            match retention_high_water(snapshot, cutoff_ms)? {
                Some(high_water) => high_water,
                None => return unchanged(),
            }
        }
        _ => return Err(retention_cursor_error()),
    };
    let mut candidates = retention_candidates(snapshot, cutoff_ms, start, high_water)?;
    if candidates.is_empty() {
        start = RETENTION_START;
        high_water = match retention_high_water(snapshot, cutoff_ms)? {
            Some(high_water) => high_water,
            None => return unchanged(),
        };
        candidates = retention_candidates(snapshot, cutoff_ms, start, high_water)?;
    }
    let Some(last) = candidates.last() else { return unchanged() };
    let lookahead = usize::try_from(BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD)
        .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let mut receipts: Vec<(Boundary, StoredBusDeliveryRow)> = Vec::new();
    'collect: for candidate in &candidates {
        for record in message_deliveries(snapshot, &candidate.id)? {
            if receipts.len() >= lookahead {
                break 'collect;
            }
            receipts.push(((candidate.sent_at_ms, candidate.seq), record.value));
        }
    }
    let end = if let Some((overflow, _)) = receipts.get(BUS_RETENTION_BATCH_SIZE as usize) {
        match candidates
            .iter()
            .take_while(|candidate| (candidate.sent_at_ms, candidate.seq) < *overflow)
            .last()
        {
            Some(candidate) => (candidate.sent_at_ms, candidate.seq),
            None => {
                let first = candidates.first().ok_or_else(retention_cursor_error)?;
                return Ok((
                    cursor_state(
                        start,
                        Some(high_water),
                        Some(&first.id),
                        None,
                        Some(RETENTION_SCAN_PHASE),
                        RETENTION_ELIGIBLE,
                    ),
                    retention_outcome(0, BTreeSet::new()),
                ));
            }
        }
    } else {
        (last.sent_at_ms, last.seq)
    };
    for (_, receipt) in receipts.iter().filter(|(boundary, _)| *boundary <= end) {
        validate_delivery_receipt(&receipt.state, receipt.acked_at_ms, RETENTION_OPERATION)?;
    }
    let mut eligible = Vec::new();
    for candidate in candidates.iter().filter(|c| (c.sent_at_ms, c.seq) <= end) {
        let deliveries = message_deliveries(snapshot, &candidate.id)?;
        let blocked = deliveries.iter().any(|record| {
            matches!(
                record.value.state.as_str(),
                STATE_PENDING | STATE_HELD | STATE_LEASED | STATE_DEAD
            ) || (record.value.state == STATE_ACKED
                && record.value.acked_at_ms.is_some_and(|at_ms| at_ms >= cutoff_ms))
        });
        if !blocked && !deliveries.is_empty() && !retention_has_children(snapshot, &candidate.id)? {
            eligible.push((candidate.seq, deliveries));
        }
    }
    let mut recipients = BTreeSet::new();
    let deleted =
        u32::try_from(eligible.len()).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    for (seq, deliveries) in eligible {
        let message =
            message_record(snapshot, seq)?.ok_or_else(|| bus_storage_error(DANGLING_INDEX))?;
        stage_message_delete(&mut tx.writes, &message)?;
        for record in deliveries {
            validate_delivery_receipt(
                &record.value.state,
                record.value.acked_at_ms,
                RETENTION_OPERATION,
            )?;
            recipients.insert(record.value.recipient_id.clone());
            tx.remove_delivery(&record.value.id)?;
        }
    }
    Ok((advanced_cursor(end, high_water), retention_outcome(deleted, recipients)))
}

fn sweep_large_retention_message(
    tx: &mut Tx<'_>,
    cutoff_ms: i64,
    cursor: &StoredBusRetentionCursor,
) -> Result<(StoredBusRetentionCursor, StoredBusRetentionOutcome)> {
    let snapshot = tx.snapshot;
    let message_id = cursor.receipt_message_id.as_deref().ok_or_else(retention_cursor_error)?;
    let high_water = match (cursor.high_water_sent_at_ms, cursor.high_water_seq) {
        (Some(sent_at_ms), Some(seq)) => (sent_at_ms, seq),
        _ => return Err(retention_cursor_error()),
    };
    if cursor.receipt_eligible != RETENTION_ELIGIBLE
        && cursor.receipt_eligible != RETENTION_INELIGIBLE
    {
        return Err(retention_cursor_error());
    }
    let start = (cursor.sent_at_ms, cursor.seq);
    let empty = || retention_outcome(0, BTreeSet::new());
    let Some(message) = message_record_by_id(snapshot, message_id)? else {
        return Ok((
            cursor_state(start, Some(high_water), None, None, None, RETENTION_ELIGIBLE),
            empty(),
        ));
    };
    let end = (message.value.sent_at_ms, message.value.seq);
    if end <= start || end > high_water || message.value.sent_at_ms >= cutoff_ms {
        return Err(retention_cursor_error());
    }
    match cursor.receipt_phase.as_deref() {
        Some(RETENTION_SCAN_PHASE) => {
            let receipts = retention_delivery_page(
                snapshot,
                message_id,
                cursor.receipt_id.as_deref(),
                BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD,
            )?;
            let batch = &receipts[..receipts.len().min(BUS_RETENTION_BATCH_SIZE as usize)];
            let mut eligible = cursor.receipt_eligible == RETENTION_ELIGIBLE;
            for receipt in batch {
                validate_delivery_receipt(
                    &receipt.state,
                    receipt.acked_at_ms,
                    RETENTION_OPERATION,
                )?;
                eligible &= retention_receipt_eligible(receipt, cutoff_ms);
            }
            let next = if receipts.len() > BUS_RETENTION_BATCH_SIZE as usize {
                let last = batch.last().ok_or_else(retention_cursor_error)?;
                cursor_state(
                    start,
                    Some(high_water),
                    Some(message_id),
                    Some(&last.id),
                    Some(RETENTION_SCAN_PHASE),
                    if eligible { RETENTION_ELIGIBLE } else { RETENTION_INELIGIBLE },
                )
            } else if eligible && !retention_has_children(snapshot, message_id)? {
                cursor_state(
                    start,
                    Some(high_water),
                    Some(message_id),
                    None,
                    Some(RETENTION_DELETE_PHASE),
                    RETENTION_ELIGIBLE,
                )
            } else {
                advanced_cursor(end, high_water)
            };
            Ok((next, empty()))
        }
        Some(RETENTION_DELETE_PHASE)
            if cursor.receipt_id.is_none() && cursor.receipt_eligible == RETENTION_ELIGIBLE =>
        {
            let all = message_deliveries(snapshot, message_id)?;
            let receipts =
                retention_delivery_page(snapshot, message_id, None, BUS_RETENTION_BATCH_SIZE)?;
            for receipt in &receipts {
                validate_delivery_receipt(
                    &receipt.state,
                    receipt.acked_at_ms,
                    RETENTION_OPERATION,
                )?;
            }
            if receipts.iter().any(|receipt| !retention_receipt_eligible(receipt, cutoff_ms))
                || retention_has_children(snapshot, message_id)?
            {
                return Err(retention_cursor_error());
            }
            let mut recipients = BTreeSet::new();
            for receipt in &receipts {
                recipients.insert(receipt.recipient_id.clone());
                tx.remove_delivery(&receipt.id)?;
            }
            if all.len() > receipts.len() {
                return Ok((cursor.clone(), retention_outcome(0, recipients)));
            }
            stage_message_delete(&mut tx.writes, &message)?;
            Ok((advanced_cursor(end, high_water), retention_outcome(1, recipients)))
        }
        _ => Err(retention_cursor_error()),
    }
}
